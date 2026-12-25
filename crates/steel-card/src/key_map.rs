//! Finds the private keys of the card.
//!
//! The index file lists object description files. Some of them describe public
//! key files, and each public key file contains the identifier of its private
//! key file. A certificate belongs to the private key whose public key it has.
//!
//! The format is the one that srb-id-pkcs11 (Unlicense) reads.

use crate::apdu::{OK, Session};
use crate::certificate::RsaKey;
use crate::{Error, KeyId};

const INDEX_FILE: [u8; 2] = [0x8F, 0xFF];
const PUBLIC_KEY: u8 = 2;

/// The number of files (2 bytes) and then their identifiers, all little-endian.
fn parse_index(data: &[u8]) -> Option<Vec<[u8; 2]>> {
    let (&count, rest) = data.split_first_chunk::<2>()?;
    let entries = rest.get(..2 * usize::from(u16::from_le_bytes(count)))?;
    Some(
        entries
            .as_chunks::<2>()
            .0
            .iter()
            .map(|&[low, high]| [high, low])
            .collect(),
    )
}

/// An object description starts with the class and the file identifier.
fn parse_public_key_description(data: &[u8]) -> Option<[u8; 2]> {
    match *data {
        [PUBLIC_KEY, high, low, ..] => Some([high, low]),
        _ => None,
    }
}

/// A value after its length of 2 bytes, big-endian, and the bytes after it.
fn split_value(data: &[u8]) -> Option<(&[u8], &[u8])> {
    let (&length, rest) = data.split_first_chunk::<2>()?;
    rest.split_at_checked(u16::from_be_bytes(length).into())
}

/// `00 05`, one more byte, the identifier of the private key file, and then the
/// modulus and the exponent with their lengths.
fn parse_public_key(data: &[u8]) -> Option<(KeyId, RsaKey)> {
    let [0x00, 0x05, _, k0, k1, rest @ ..] = data else {
        return None;
    };
    let (modulus, rest) = split_value(rest)?;
    let (exponent, _) = split_value(rest)?;
    Some((KeyId([*k0, *k1]), RsaKey::new(modulus, exponent)))
}

/// Reads a file whose size is only in the answer to `SELECT`.
fn read_object_file(session: &mut Session<'_>, file: [u8; 2]) -> Result<Vec<u8>, Error> {
    let response = session.select_file(file, Some(0xFF))?;
    if response.status != OK {
        return Err(Error::Status {
            command: "select object file",
            status: response.status,
        });
    }
    let Some(&[_, _, high, low]) = response.data.first_chunk() else {
        return Err(Error::Malformed("file without size"));
    };
    session.read(0, usize::from(u16::from_be_bytes([high, low])))
}

/// Each private key of the card with its public key.
pub(crate) fn private_keys(session: &mut Session<'_>) -> Result<Vec<(KeyId, RsaKey)>, Error> {
    let index = read_object_file(session, INDEX_FILE)?;
    let files = parse_index(&index).ok_or(Error::Malformed("damaged index file"))?;
    let mut public_key_files = Vec::new();
    for file in files {
        let description = read_object_file(session, file)?;
        public_key_files.extend(parse_public_key_description(&description));
    }

    let mut keys = Vec::new();
    for file in public_key_files {
        keys.extend(parse_public_key(&read_object_file(session, file)?));
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn only_a_public_key_description_names_a_public_key_file() {
        assert_eq!(
            parse_public_key_description(&[2, 0x60, 0x04, 0]),
            Some([0x60, 0x04])
        );
        assert_eq!(parse_public_key_description(&[1, 0x71, 0x02, 0]), None);
        assert_eq!(parse_public_key_description(&[2, 0x60]), None);
    }

    #[test]
    fn index_entries_are_little_endian() {
        assert_eq!(parse_index(&[1, 0, 0x34, 0x12]), Some(vec![[0x12, 0x34]]));
        assert_eq!(parse_index(&[2, 0, 0x34, 0x12]), None);
    }

    #[test]
    fn a_public_key_record_must_be_complete() {
        let record = [0, 5, 1, 0x60, 0x05, 0, 2, 0xAB, 0xCD, 0, 1, 3];
        let (id, key) = parse_public_key(&record).unwrap();
        assert_eq!(id, KeyId([0x60, 0x05]));
        assert!(key == RsaKey::new(&[0, 0xAB, 0xCD], &[3]));
        for length in 0..record.len() {
            assert!(parse_public_key(&record[..length]).is_none(), "{length}");
        }
    }

    proptest! {
        #[test]
        fn never_panics(data in proptest::collection::vec(any::<u8>(), 0..100)) {
            let _ = (parse_public_key_description(&data), parse_index(&data));
            let _ = parse_public_key(&data);
        }
    }
}
