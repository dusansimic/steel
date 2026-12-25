//! Finds the private key of a certificate.
//!
//! The index file lists object description files. A certificate and its public
//! key have the same 20 byte identifier, and the public key file contains the
//! identifier of the private key file.
//!
//! The format is the one that srb-id-pkcs11 (Unlicense) reads.

use crate::apdu::{OK, Session};
use crate::{Error, KeyId};

const INDEX_FILE: [u8; 2] = [0x8F, 0xFF];
const CERTIFICATE: u8 = 1;
const PUBLIC_KEY: u8 = 2;

struct Object {
    class: u8,
    file: [u8; 2],
    id: [u8; 20],
}

impl Object {
    /// Class, file identifier, label with its length, identifier with its length.
    fn parse(data: &[u8]) -> Option<Self> {
        let (&[class, f0, f1, label_length], rest) = data.split_first_chunk()?;
        let (&id_length, rest) = rest.get(usize::from(label_length)..)?.split_first()?;
        let id = *rest.first_chunk::<20>()?;
        (id_length == 20).then_some(Self {
            class,
            file: [f0, f1],
            id,
        })
    }
}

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

/// `00 05`, one more byte, then the identifier of the private key file.
fn parse_public_key(data: &[u8]) -> Option<KeyId> {
    match data {
        [0x00, 0x05, _, k0, k1, ..] => Some(KeyId([*k0, *k1])),
        _ => None,
    }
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

/// The key of the certificate in each of `certificate_files`, in the same order.
pub(crate) fn find(
    session: &mut Session<'_>,
    certificate_files: &[[u8; 2]],
) -> Result<Vec<Option<KeyId>>, Error> {
    let index = read_object_file(session, INDEX_FILE)?;
    let files = parse_index(&index).ok_or(Error::Malformed("damaged index file"))?;
    let mut objects = Vec::new();
    for file in files {
        let data = read_object_file(session, file)?;
        objects.extend(Object::parse(&data));
    }

    let mut keys = Vec::new();
    for &certificate_file in certificate_files {
        let public_key = objects
            .iter()
            .find(|o| o.class == CERTIFICATE && o.file == certificate_file)
            .and_then(|certificate| {
                objects
                    .iter()
                    .find(|o| o.class == PUBLIC_KEY && o.id == certificate.id)
            });
        keys.push(match public_key {
            Some(public_key) => parse_public_key(&read_object_file(session, public_key.file)?),
            None => None,
        });
    }
    Ok(keys)
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    #[test]
    fn object_with_a_label() {
        let data = [&[2, 0x60, 0x04, 2, b'a', b'b', 20][..], &[7; 20]].concat();
        let object = Object::parse(&data).unwrap();
        assert_eq!(object.class, PUBLIC_KEY);
        assert_eq!(object.file, [0x60, 0x04]);
        assert_eq!(object.id, [7; 20]);
        assert!(Object::parse(&data[..data.len() - 1]).is_none());
    }

    #[test]
    fn index_entries_are_little_endian() {
        assert_eq!(parse_index(&[1, 0, 0x34, 0x12]), Some(vec![[0x12, 0x34]]));
        assert_eq!(parse_index(&[2, 0, 0x34, 0x12]), None);
    }

    proptest! {
        #[test]
        fn never_panics(data in proptest::collection::vec(any::<u8>(), 0..100)) {
            let _ = (Object::parse(&data), parse_index(&data), parse_public_key(&data));
        }
    }
}
