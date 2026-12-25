use std::fmt;
use std::io::Read;

use flate2::read::ZlibDecoder;
use time::{Date, OffsetDateTime};
use x509_parser::prelude::{FromDer, X509Certificate, X509Name};
use x509_parser::public_key::PublicKey;

use crate::{Error, Validity, tlv};

/// The files of the card application that can hold a certificate.
pub(crate) const FILES: [[u8; 2]; 2] = [[0x71, 0x02], [0x71, 0x03]];

/// A certificate of this card has about 2 KiB.
const MAX_SIZE: u64 = 16 * 1024;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Role {
    /// Login to a web site.
    Authentication,
    /// Qualified signature (key usage "non-repudiation").
    Signature,
}

/// The identifier of a private key on the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct KeyId(pub [u8; 2]);

/// An RSA public key, to find the private key of a certificate.
#[derive(PartialEq, Eq)]
pub(crate) struct RsaKey {
    modulus: Vec<u8>,
    exponent: Vec<u8>,
}

impl RsaKey {
    /// Both numbers are big-endian and can start with zeros.
    pub fn new(modulus: &[u8], exponent: &[u8]) -> Self {
        let number = |bytes: &[u8]| bytes.iter().copied().skip_while(|&b| b == 0).collect();
        Self {
            modulus: number(modulus),
            exponent: number(exponent),
        }
    }
}

/// The certificates of a card.
#[derive(Debug, Clone, Default)]
pub struct Certificates {
    pub list: Vec<Certificate>,
    /// The card has a certificate file that could not be read. It is not in
    /// `list`.
    pub damaged: bool,
}

#[derive(Clone)]
pub struct Certificate {
    pub der: Vec<u8>,
    pub role: Role,
    /// The common name of the subject.
    pub common_name: String,
    /// The common name of the issuer.
    pub issuer: String,
    /// Big-endian, without zeros at the start.
    pub serial_number: Vec<u8>,
    pub not_before: OffsetDateTime,
    pub not_after: OffsetDateTime,
    /// `None` when the card has no private key for this certificate.
    pub key: Option<KeyId>,
}

/// The common name is the name of a person.
impl fmt::Debug for Certificate {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Certificate")
            .field("role", &self.role)
            .field("key", &self.key)
            .finish_non_exhaustive()
    }
}

impl Certificate {
    #[must_use]
    pub fn validity(&self, today: Date) -> Validity {
        Validity::on(today, self.not_after.date())
    }

    /// The result has no [`Certificate::key`] yet. The second value is the
    /// public key, if it is an RSA key.
    pub(crate) fn parse(der: Vec<u8>) -> Result<(Self, Option<RsaKey>), Error> {
        let damaged = Error::Malformed("damaged certificate");
        let Ok((_, parsed)) = X509Certificate::from_der(&der) else {
            return Err(damaged);
        };
        let Ok(usage) = parsed.key_usage() else {
            return Err(damaged);
        };
        let role = if usage.is_some_and(|usage| usage.value.non_repudiation()) {
            Role::Signature
        } else {
            Role::Authentication
        };
        let common_name = first_common_name(parsed.subject());
        let issuer = first_common_name(parsed.issuer());
        let serial_number = parsed
            .raw_serial()
            .iter()
            .copied()
            .skip_while(|&b| b == 0)
            .collect();
        let not_before = parsed.validity().not_before.to_datetime();
        let not_after = parsed.validity().not_after.to_datetime();
        let public_key = match parsed.public_key().parsed() {
            Ok(PublicKey::RSA(key)) => Some(RsaKey::new(key.modulus, key.exponent)),
            _ => None,
        };
        let certificate = Self {
            der,
            role,
            common_name,
            issuer,
            serial_number,
            not_before,
            not_after,
            key: None,
        };
        Ok((certificate, public_key))
    }
}

fn first_common_name(name: &X509Name<'_>) -> String {
    name.iter_common_name()
        .next()
        .and_then(|name| name.as_str().ok())
        .map_or_default(tlv::clean)
}

/// `content` is a certificate file without its 2 byte length: 4 bytes of
/// header and then a zlib stream.
pub(crate) fn decompress(content: &[u8]) -> Result<Vec<u8>, Error> {
    let damaged = Error::Malformed("damaged certificate file");
    let Some(compressed) = content.get(4..) else {
        return Err(damaged);
    };
    let mut der = Vec::new();
    let read = ZlibDecoder::new(compressed)
        .take(MAX_SIZE + 1)
        .read_to_end(&mut der);
    match read {
        Ok(_) if der.len() as u64 <= MAX_SIZE => Ok(der),
        _ => Err(damaged),
    }
}

#[cfg(test)]
mod tests {
    use std::io::Write;

    use flate2::Compression;
    use flate2::write::ZlibEncoder;
    use proptest::prelude::*;
    use rcgen::{
        CertificateParams, DistinguishedName, DnType, PKCS_RSA_SHA256, PublicKeyData, SerialNumber,
        SignatureAlgorithm, SigningKey,
    };

    use super::*;

    fn file(data: &[u8]) -> Vec<u8> {
        let mut encoder = ZlibEncoder::new(vec![1, 0, 0, 0], Compression::default());
        encoder.write_all(data).unwrap();
        encoder.finish().unwrap()
    }

    #[test]
    fn decompressed_size_has_a_limit() {
        let largest = vec![0; usize::try_from(MAX_SIZE).unwrap()];
        assert_eq!(decompress(&file(&largest)).unwrap(), largest);
        let too_large = vec![0; largest.len() + 1];
        assert!(decompress(&file(&too_large)).is_err());
    }

    /// A key without a secret: the reader of certificates checks no signature.
    struct NoKey;

    impl PublicKeyData for NoKey {
        fn der_bytes(&self) -> &[u8] {
            &[]
        }

        fn algorithm(&self) -> &'static SignatureAlgorithm {
            &PKCS_RSA_SHA256
        }
    }

    impl SigningKey for NoKey {
        fn sign(&self, _: &[u8]) -> Result<Vec<u8>, rcgen::Error> {
            Ok(vec![0; 4])
        }
    }

    #[test]
    fn common_name_has_no_control_characters() {
        let mut params = CertificateParams::default();
        params.distinguished_name = DistinguishedName::new();
        params.serial_number = Some(SerialNumber::from(1_u64));
        params
            .distinguished_name
            .push(DnType::CommonName, "\u{202E}Милица\0Петровић\n");
        let der = params.self_signed(&NoKey).unwrap().der().to_vec();
        let (certificate, _) = Certificate::parse(der).unwrap();
        assert_eq!(certificate.common_name, "Милица Петровић");
        // Self-signed, and the serial number has no leading zero.
        assert_eq!(certificate.issuer, "Милица Петровић");
        assert_eq!(certificate.serial_number, [1]);
    }

    #[test]
    fn damaged_certificate_is_an_error() {
        assert!(decompress(&[1, 0, 0]).is_err());
        assert!(decompress(&[1, 0, 0, 0, 0xFF, 0xFF]).is_err());
        assert!(Certificate::parse(vec![0x30, 0x03, 1, 2, 3]).is_err());
    }

    proptest! {
        #[test]
        fn never_panics(data in proptest::collection::vec(any::<u8>(), 0..600)) {
            if let Ok(der) = decompress(&data) {
                let _ = Certificate::parse(der);
            }
            let _ = Certificate::parse(data);
        }
    }
}
