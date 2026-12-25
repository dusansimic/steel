//! Keys and certificates that are generated for each card.

use getrandom::SysRng;
use rcgen::{
    CertificateParams, DnType, DnValue, KeyUsagePurpose, PKCS_RSA_SHA256, PublicKeyData,
    SerialNumber, SignatureAlgorithm, SigningKey,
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

impl Key {
    fn new(
        id: [u8; 2],
        usages: &[KeyUsagePurpose],
        serial: u64,
        not_after: OffsetDateTime,
    ) -> Self {
        let private = PrivateKey::new(&mut SysRng, BITS).expect("key generation works");
        let mut params = CertificateParams::default();
        params.distinguished_name = rcgen::DistinguishedName::new();
        // PKCS#11 modules for this card expect a name of more than 127 bytes
        // with the common name at the end.
        let country = "RS".try_into().expect("two letters are printable");
        let name = &mut params.distinguished_name;
        name.push(DnType::CountryName, DnValue::PrintableString(country));
        name.push(DnType::OrganizationName, "Steel test");
        name.push(DnType::OrganizationalUnitName, "Steel virtual card");
        name.push(DnType::CustomDnType(vec![2, 5, 4, 4]), "Петровић");
        name.push(DnType::CustomDnType(vec![2, 5, 4, 42]), "Милица");
        name.push(DnType::CommonName, "Милица Петровић");
        params.key_usages = usages.to_vec();
        params.serial_number = Some(SerialNumber::from(serial));
        params.not_before = OffsetDateTime::now_utc() - Duration::days(365);
        params.not_after = not_after;
        let public = PublicKey::from(&private);
        let signer = Signing {
            public_der: public
                .to_pkcs1_der()
                .expect("a generated key encodes")
                .into_vec(),
            key: pkcs1v15::SigningKey::new(private.clone()),
        };
        let certificate = params
            .self_signed(&signer)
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
pub(crate) fn generate(signature_expires_soon: bool) -> Vec<Key> {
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
        ),
        Key::new(
            [0x60, 0x19],
            &[KeyUsagePurpose::ContentCommitment],
            1002,
            signature_end,
        ),
    ]
}

struct Signing {
    public_der: Vec<u8>,
    key: pkcs1v15::SigningKey<Sha256>,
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
