//! The files of the card with the data of a fictional person.

use std::collections::HashMap;
use std::io::Write;

use flate2::Compression;
use flate2::write::ZlibEncoder;
use steel_card::DocumentKind;

use crate::Scenario;
use crate::keys::Key;

/// A drawn silhouette, made with `ImageMagick`. It shows no real person.
const PORTRAIT: &[u8] = include_bytes!("../assets/portrait.jpg");

type Files = HashMap<[u8; 2], Vec<u8>>;

fn records(values: &[(u16, &str)]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|&(tag, value)| {
            let length = u16::try_from(value.len()).expect("test data is short");
            [
                &tag.to_le_bytes()[..],
                &length.to_le_bytes(),
                value.as_bytes(),
            ]
            .concat()
        })
        .collect()
}

/// A data file has a 4 byte header with the content length at offset 2.
fn data_file(content: &[u8]) -> Vec<u8> {
    let length = u16::try_from(content.len()).expect("test data is short");
    [&[0, 0][..], &length.to_le_bytes(), content].concat()
}

pub(crate) fn document(kind: DocumentKind, scenario: Scenario) -> Files {
    let (issued, expires) = match scenario {
        Scenario::ExpiredDocument => ("10042012", "10042022"),
        _ => ("10042024", "10042034"),
    };
    let type_code = match kind {
        DocumentKind::IdentityCard => "ID",
        DocumentKind::ForeignerIdentityCard => "IF",
        DocumentKind::ResidencePermit => "RP",
    };
    let document = records(&[
        (1546, "012345678"),
        (1547, type_code),
        (1548, "T0000001"),
        (1549, issued),
        (1550, expires),
        (1551, "ПУ за град Београд"),
        (1681, "0000000000000001"),
        (1682, "ПРОБНА ИСПРАВА"),
    ]);

    let mut person = vec![
        (1558, "0101990710006"),
        (1559, "Петровић"),
        (1560, "Милица"),
        (1561, "Никола"),
        (1562, "Ж"),
        (1563, "Београд"),
        (1564, "Савски венац"),
        (1565, "Република Србија"),
        (1566, "01011990"),
        (1567, "SRB"),
    ];
    match kind {
        DocumentKind::IdentityCard => {}
        DocumentKind::ForeignerIdentityCard => {
            person.extend([(1583, "Измишљена држава"), (1683, "запослење")]);
        }
        // An older tag for the reason of stay.
        DocumentKind::ResidencePermit => person.extend([
            (1583, "Измишљена држава"),
            (1582, "студије"),
            (1684, "напомена"),
        ]),
    }
    let mut person = records(&person);
    if scenario == Scenario::DamagedFile {
        // The last record says that it is longer than the file.
        person.pop();
    }

    let address = records(&[
        (1568, "SRB"),
        (1569, "Врачар"),
        (1570, "Београд"),
        (1571, "Крунска"),
        (1572, "12"),
        (1573, "а"),
        (1580, "15062021"),
        (1581, "пребивалиште"),
    ]);

    let photo = [&[0; 4][..], PORTRAIT].concat();
    HashMap::from([
        ([0x0F, 0x02], data_file(&document)),
        ([0x0F, 0x03], data_file(&person)),
        ([0x0F, 0x04], data_file(&address)),
        ([0x0F, 0x06], data_file(&photo)),
    ])
}

/// The length of the rest, 4 bytes of header and the compressed certificate.
fn certificate_file(der: &[u8]) -> Vec<u8> {
    let length = u16::try_from(der.len()).expect("test data is short");
    let header = [&[1, 0][..], &length.to_le_bytes()].concat();
    let mut encoder = ZlibEncoder::new(header, Compression::default());
    encoder.write_all(der).expect("writing to memory works");
    let content = encoder.finish().expect("writing to memory works");
    let length = u16::try_from(content.len()).expect("test data is short");
    [&length.to_le_bytes()[..], &content].concat()
}

/// The certificate files, the key files and the index that connects them.
pub(crate) fn crypto(keys: &[Key]) -> Files {
    let mut files = Files::new();
    let mut objects = Vec::new();
    for (number, key) in (0_u8..).zip(keys) {
        let certificate_file_id = [0x71, 0x02 + number];
        // The public key file is one below the private key file.
        let public_key_id = [key.id[0], key.id[1] - 1];
        let id = [number + 1; 20];
        for (class, file) in [(1, certificate_file_id), (2, public_key_id), (3, key.id)] {
            objects.push([&[class, file[0], file[1], 0, 20][..], &id].concat());
        }
        files.insert(certificate_file_id, certificate_file(&key.certificate));
        files.insert(public_key_id, key.public_key_file());
        // Only the size of a private key file shows: the card refuses a read.
        files.insert(key.id, vec![0; key.size()]);
    }

    // A card without certificates still has the application and its index.
    let count = u16::try_from(objects.len()).expect("test data is short");
    let mut index = count.to_le_bytes().to_vec();
    for (number, object) in (1_u8..).zip(objects) {
        index.extend_from_slice(&[number, 0xA0]);
        files.insert([0xA0, number], object);
    }
    files.insert([0x8F, 0xFF], index);
    files.insert([0x70, 0xF3], token_info());
    files
}

/// A label of 32 bytes and a serial number of 16 bytes. PKCS#11 modules show
/// them as the name of the token.
fn token_info() -> Vec<u8> {
    format!("{:<32}{:016}", "Steel virtual card", 1).into_bytes()
}
