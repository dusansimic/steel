//! Keys and certificates that are generated for each card.

use getrandom::SysRng;
use rcgen::{
    BasicConstraints, CertificateParams, DistinguishedName, DnType, DnValue, IsCa, Issuer,
    KeyUsagePurpose, PKCS_RSA_SHA256, PublicKeyData, SerialNumber, SignatureAlgorithm, SigningKey,
};
use rsa::pkcs1::EncodeRsaPublicKey;
use rsa::signature::{SignatureEncoding, Signer};
use rsa::traits::PublicKeyParts;
use rsa::{BoxedUint, PrivateKey, PublicKey, hazmat, pkcs1v15};
use sha2::Sha256;
use time::{Duration, OffsetDateTime};

const BITS: usize = 2048;

pub(crate) struct Key {
    /// The identifier of the private key file.
    pub id: [u8; 2],
    private: PrivateKey,
    pub certificate: Vec<u8>,
}

/// The name of a certificate with these parts after the country.
fn name(parts: &[(DnType, &str)]) -> DistinguishedName {
    let country = "RS".try_into().expect("two letters are printable");
    let mut name = DistinguishedName::new();
    name.push(DnType::CountryName, DnValue::PrintableString(country));
    for (kind, value) in parts {
        name.push(kind.clone(), *value);
    }
    name
}

fn private_key() -> PrivateKey {
    PrivateKey::new(&mut SysRng, BITS).expect("key generation works")
}

/// A test certificate authority, as the police is one for real cards.
pub(crate) struct Authority {
    pub certificate: Vec<u8>,
    issuer: Issuer<'static, Signing>,
}

impl Authority {
    pub fn new() -> Self {
        let mut params = CertificateParams::default();
        // PKCS#11 modules for this card expect a name of more than 127 bytes.
        params.distinguished_name = name(&[
            (DnType::OrganizationName, "Steel test"),
            (
                DnType::OrganizationalUnitName,
                "Certificate authority only for the tests of the Steel virtual card",
            ),
            (DnType::CommonName, "Steel test CA"),
        ]);
        params.is_ca = IsCa::Ca(BasicConstraints::Unconstrained);
        params.key_usages = vec![KeyUsagePurpose::KeyCertSign];
        params.serial_number = Some(SerialNumber::from(1));
        params.not_before = OffsetDateTime::now_utc() - Duration::days(2 * 365);
        params.not_after = OffsetDateTime::now_utc() + Duration::days(10 * 365);
        let signer = Signing::new(&private_key());
        let certificate = params
            .self_signed(&signer)
            .expect("the certificate parameters are correct")
            .der()
            .to_vec();
        Self {
            certificate,
            issuer: Issuer::new(params, signer),
        }
    }
}

impl Key {
    /// Without an authority, the key signs its own certificate.
    fn new(
        id: [u8; 2],
        usages: &[KeyUsagePurpose],
        serial: u64,
        not_after: OffsetDateTime,
        authority: Option<&Authority>,
    ) -> Self {
        let private = private_key();
        let mut params = CertificateParams::default();
        // PKCS#11 modules for this card expect a name of more than 127 bytes
        // with the common name at the end.
        params.distinguished_name = name(&[
            (DnType::OrganizationName, "Steel test"),
            (DnType::OrganizationalUnitName, "Steel virtual card"),
            (DnType::CustomDnType(vec![2, 5, 4, 4]), "Петровић"),
            (DnType::CustomDnType(vec![2, 5, 4, 42]), "Милица"),
            (DnType::CommonName, "Милица Петровић"),
        ]);
        params.key_usages = usages.to_vec();
        params.serial_number = Some(SerialNumber::from(serial));
        params.not_before = OffsetDateTime::now_utc() - Duration::days(365);
        params.not_after = not_after;
        let signer = Signing::new(&private);
        let certificate = match authority {
            Some(authority) => params.signed_by(&signer, &authority.issuer),
            None => params.self_signed(&signer),
        }
        .expect("the certificate parameters are correct")
        .der()
        .to_vec();
        Self {
            id,
            private,
            certificate,
        }
    }

    /// `00 05 01`, private key file, modulus and exponent with their lengths.
    pub fn public_key_file(&self) -> Vec<u8> {
        let mut file = vec![0x00, 0x05, 0x01, self.id[0], self.id[1]];
        for number in [
            self.private.n().to_be_bytes(),
            self.private.e().to_be_bytes(),
        ] {
            let start = number.iter().position(|&b| b != 0).unwrap_or_default();
            let number = &number[start..];
            let length = u16::try_from(number.len()).expect("a key part is short");
            file.extend_from_slice(&length.to_be_bytes());
            file.extend_from_slice(number);
        }
        file
    }

    /// The size of the modulus in bytes.
    pub fn size(&self) -> usize {
        self.private.size()
    }

    /// Adds the PKCS#1 v1.5 signature padding and signs.
    pub fn pkcs1(&self, data: &[u8]) -> Option<Vec<u8>> {
        // At least 8 bytes of padding and 3 fixed bytes.
        let padding = self.size().checked_sub(data.len() + 3)?;
        if padding < 8 {
            return None;
        }
        self.raw_rsa(&[&[0, 1][..], &vec![0xFF; padding], &[0], data].concat())
    }

    /// The RSA private key operation without padding, as the card does it.
    pub fn raw_rsa(&self, block: &[u8]) -> Option<Vec<u8>> {
        if block.len() != BITS / 8 {
            return None;
        }
        let number = BoxedUint::from_be_slice(block, self.private.n().bits_precision()).ok()?;
        let signature =
            hazmat::rsa_decrypt_and_check(&self.private, None::<&mut SysRng>, &number).ok()?;
        Some(signature.to_be_bytes().into_vec())
    }
}

/// The login key and the signature key.
pub(crate) fn generate(signature_expires_soon: bool, authority: Option<&Authority>) -> Vec<Key> {
    let now = OffsetDateTime::now_utc();
    let later = now + Duration::days(5 * 365);
    let signature_end = if signature_expires_soon {
        now + Duration::days(21)
    } else {
        later
    };
    vec![
        Key::new(
            [0x60, 0x05],
            &[
                KeyUsagePurpose::DigitalSignature,
                KeyUsagePurpose::KeyEncipherment,
            ],
            1001,
            later,
            authority,
        ),
        Key::new(
            [0x60, 0x19],
            &[KeyUsagePurpose::ContentCommitment],
            1002,
            signature_end,
            authority,
        ),
    ]
}

struct Signing {
    public_der: Vec<u8>,
    key: pkcs1v15::SigningKey<Sha256>,
}

impl Signing {
    fn new(private: &PrivateKey) -> Self {
        Self {
            public_der: PublicKey::from(private)
                .to_pkcs1_der()
                .expect("a generated key encodes")
                .into_vec(),
            key: pkcs1v15::SigningKey::new(private.clone()),
        }
    }
}

impl PublicKeyData for Signing {
    fn der_bytes(&self) -> &[u8] {
        &self.public_der
    }

    fn algorithm(&self) -> &'static SignatureAlgorithm {
        &PKCS_RSA_SHA256
    }
}

impl SigningKey for Signing {
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
        self.key
            .try_sign(message)
            .map(|signature| signature.to_vec())
            .map_err(|_| rcgen::Error::RemoteKeyError)
    }
}
