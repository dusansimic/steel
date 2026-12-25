use std::fmt;

use zeroize::Zeroizing;

use crate::Error;

/// A PIN with a correct format. Only this type can reach a card.
pub struct Pin(Zeroizing<[u8; 8]>);

impl Pin {
    /// Accepts 4 to 8 ASCII digits.
    pub fn new(text: &str) -> Result<Self, Error> {
        if !(4..=8).contains(&text.len()) || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Err(Error::PinFormat);
        }
        // The card wants zero bytes to a length of 8.
        let mut padded = Zeroizing::new([0; 8]);
        padded[..text.len()].copy_from_slice(text.as_bytes());
        Ok(Self(padded))
    }

    pub(crate) fn padded(&self) -> &[u8; 8] {
        &self.0
    }
}

impl fmt::Debug for Pin {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Pin")
    }
}

/// The last attempt locks the card when the PIN is wrong. Each function that
/// sends a PIN needs this value, so the caller cannot forget the warning.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LastAttempt {
    /// Fail with [`Error::LastAttempt`] when only one attempt is left.
    Refuse,
    /// The user saw the warning and confirmed.
    Confirmed,
}

/// The `DigestInfo` header of SHA-256 (RFC 8017, section 9.2).
const SHA256_DIGEST_INFO: [u8; 19] = [
    0x30, 0x31, 0x30, 0x0D, 0x06, 0x09, 0x60, 0x86, 0x48, 0x01, 0x65, 0x03, 0x04, 0x02, 0x01, 0x05,
    0x00, 0x04, 0x20,
];

/// The PKCS#1 v1.5 block of a SHA-256 digest for a 2048 bit key. The card only
/// does the raw RSA operation.
pub(crate) fn pkcs1_sha256_block(digest: &[u8; 32]) -> [u8; 256] {
    let mut block = [0xFF; 256];
    block[0] = 0x00;
    block[1] = 0x01;
    let digest_info = 256 - digest.len() - SHA256_DIGEST_INFO.len();
    block[digest_info - 1] = 0x00;
    block[digest_info..256 - digest.len()].copy_from_slice(&SHA256_DIGEST_INFO);
    block[256 - digest.len()..].copy_from_slice(digest);
    block
}

#[cfg(test)]
mod tests {
    use super::*;

    // Cases ported from Chitach, MIT License, Copyright (c) 2026 Vahid Zekic.
    #[test]
    fn format() {
        for text in [
            "",
            "1",
            "123",
            "dddd",
            "123a",
            "123456789",
            "１２３４",
            " 1234",
        ] {
            assert!(matches!(Pin::new(text), Err(Error::PinFormat)), "{text:?}");
        }
        assert!(Pin::new("1234").is_ok());
        assert!(Pin::new("12345678").is_ok());
    }

    #[test]
    fn padding_and_debug() {
        let pin = Pin::new("1234").unwrap();
        assert!(pin.padded() == b"1234\0\0\0\0");
        assert_eq!(format!("{pin:?}"), "Pin");
    }

    #[test]
    fn signature_block() {
        let block = pkcs1_sha256_block(&[0xAB; 32]);
        assert_eq!(block[..2], [0x00, 0x01]);
        assert!(block[2..204].iter().all(|&b| b == 0xFF));
        assert_eq!(block[204], 0x00);
        assert_eq!(block[205..224], SHA256_DIGEST_INFO);
        assert_eq!(block[224..], [0xAB; 32]);
    }
}
