//! Reading documents, photos and certificates from the virtual card.
//! Some cases follow the golden tests of Chitach,
//! MIT License, Copyright (c) 2026 Vahid Zekic.

mod common;
mod recorded;
mod tamper;

use steel_card::time::OffsetDateTime;
use steel_card::time::macros::date;
use steel_card::{
    Card, CardDate, Channel, DocumentKind, Error, Identity, KeyId, Role, Transport, Validity,
};
use steel_virtual_card::{Scenario, VirtualCard};

use recorded::commands;
use tamper::Tamper;

fn virtual_card(scenario: Scenario) -> VirtualCard {
    VirtualCard::new(DocumentKind::IdentityCard, scenario)
}

fn check_person_and_address(identity: &Identity) {
    let person = &identity.person;
    assert!(person.personal_number == "0101990710006");
    assert!(person.surname == "Петровић");
    assert!(person.given_name == "Милица");
    assert!(person.parent_name == "Никола");
    assert!(person.sex == "Ж");
    assert!(person.birth_place == "Београд");
    assert!(person.birth_municipality == "Савски венац");
    assert!(person.birth_state == "Република Србија");
    assert!(person.birth_place_text() == "Београд, Савски венац, Република Србија");
    assert!(person.birth_date == Some(CardDate::Date(date!(1990 - 01 - 01))));
    assert!(person.birth_state_code == "SRB");

    let address = &identity.address;
    assert!(address.state == "SRB");
    assert!(address.municipality == "Врачар");
    assert!(address.place == "Београд");
    assert!(address.street == "Крунска");
    assert!(address.number == "12");
    assert!(address.letter == "а");
    assert!(address.entrance.is_empty());
    assert!(address.floor.is_empty());
    assert!(address.apartment.is_empty());
    assert!(address.date == Some(CardDate::Date(date!(2021 - 06 - 15))));
    assert!(address.label == "пребивалиште");
    assert!(address.text() == "Крунска 12а, Врачар, Београд");
}

#[test]
fn all_fields_of_the_three_documents() {
    for (kind, type_code, nationality, reason, note) in [
        (DocumentKind::IdentityCard, "ID", "", "", ""),
        (
            DocumentKind::ForeignerIdentityCard,
            "IF",
            "Измишљена држава",
            "запослење",
            "",
        ),
        (
            DocumentKind::ResidencePermit,
            "RP",
            "Измишљена држава",
            "студије",
            "напомена",
        ),
    ] {
        let mut card = VirtualCard::new(kind, Scenario::NoCertificates);
        let identity = Card::new(&mut card).read_identity().unwrap();
        assert_eq!(identity.kind, kind);
        let document = &identity.document;
        assert_eq!(document.number, "012345678");
        assert_eq!(document.type_code, type_code);
        assert_eq!(document.serial_number, "T0000001");
        assert_eq!(document.issued, Some(CardDate::Date(date!(2024 - 04 - 10))));
        assert_eq!(
            document.expires,
            Some(CardDate::Date(date!(2034 - 04 - 10)))
        );
        assert_eq!(document.authority, "ПУ за град Београд");
        assert_eq!(document.chip_serial_number, "0000000000000001");
        assert_eq!(document.name, "ПРОБНА ИСПРАВА");
        assert!(identity.person.nationality == nationality);
        assert!(identity.person.reason_of_stay == reason);
        assert!(identity.person.note == note);
        check_person_and_address(&identity);
    }
}

#[test]
fn text_first_and_photo_later() {
    let mut card = virtual_card(Scenario::NoCertificates);
    Card::new(&mut card).read_identity().unwrap();
    let text_commands = card.received().len();
    assert_eq!(
        card.received()[..3],
        commands(&[
            "00 A4 04 00 0B F3 81 00 00 02 53 45 52 49 44 01",
            "00 A4 08 00 02 0F 02 04",
            "00 B0 00 00 04",
        ])
    );
    let photo_file = commands(&["00 A4 08 00 02 0F 06 04"]).remove(0);
    assert!(!card.received().contains(&photo_file));

    let photo = Card::new(&mut card).read_photo().unwrap();
    assert!(card.received()[text_commands..].contains(&photo_file));
    assert!(photo.starts_with(&[0xFF, 0xD8]) && photo.ends_with(&[0xFF, 0xD9]));
    // Reading needs no PIN and does not ask for its state.
    assert!(
        card.received()
            .iter()
            .all(|c| c.0[1] != 0x20 && c.0[1] != 0x24)
    );
}

#[test]
fn unknown_atr_is_still_read() {
    let mut card = virtual_card(Scenario::UnknownAtr);
    let identity = Card::new(&mut card).read_identity().unwrap();
    check_person_and_address(&identity);
}

#[test]
fn unknown_card_is_tried_with_all_three_applications() {
    let mut card = virtual_card(Scenario::UnknownCard);
    let atr = card.atr();
    let error = Card::new(&mut card).read_identity().unwrap_err();
    assert!(matches!(&error, Error::NotRecognised { atr: a } if a == atr));
    assert!(error.to_string().contains("3B80800101"));
    assert_eq!(
        card.received(),
        commands(&[
            "00 A4 04 00 0B F3 81 00 00 02 53 45 52 49 44 01",
            "00 A4 04 00 0B F3 81 00 00 02 53 45 52 49 46 01",
            "00 A4 04 00 0B F3 81 00 00 02 53 45 52 52 50 01",
        ])
    );
    assert!(matches!(
        Card::new(&mut card).read_photo(),
        Err(Error::NotRecognised { .. })
    ));
    assert!(Card::new(&mut card).certificates().unwrap().list.is_empty());
}

#[test]
fn damaged_file_is_an_error() {
    let mut card = virtual_card(Scenario::DamagedFile);
    assert!(matches!(
        Card::new(&mut card).read_identity(),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn photo_that_is_not_a_jpeg_is_an_error() {
    let card = virtual_card(Scenario::NoCertificates);
    // Change the data of each read, so the image start is lost.
    let mut transport = Tamper::new(card, |command, card| {
        (command[1] == 0xB0 && command[4] != 4).then(|| {
            let mut answer = card.process(command).ok_or(Error::CardRemoved)?;
            let data = answer.len() - 2;
            answer[..data].fill(0);
            Ok(answer)
        })
    });
    assert!(matches!(
        Card::new(&mut transport).read_photo(),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn card_removed_after_any_number_of_commands() {
    let mut card = virtual_card(Scenario::Normal);
    let mut reader = Card::new(&mut card);
    reader.read_identity().unwrap();
    reader.read_photo().unwrap();
    reader.certificates().unwrap();
    let total = u32::try_from(card.received().len()).unwrap();

    // The keys do not change the sequence, so reuse one card for each limit.
    for limit in [0, 1, 2, 5, total / 2, total - 1] {
        let mut card = virtual_card(Scenario::RemovedAfter(limit));
        let mut reader = Card::new(&mut card);
        let result = reader
            .read_identity()
            .and_then(|_| reader.read_photo())
            .and_then(|_| reader.certificates());
        assert!(matches!(result, Err(Error::CardRemoved)), "limit {limit}");
        assert_eq!(card.received().len(), usize::try_from(limit).unwrap());
    }
}

#[test]
fn t0_connection_gives_the_same_data() {
    let mut card = virtual_card(Scenario::Normal).with_t0();
    let mut reader = Card::new(&mut card);
    check_person_and_address(&reader.read_identity().unwrap());
    let photo = reader.read_photo().unwrap();
    assert!(photo.starts_with(&[0xFF, 0xD8]) && photo.ends_with(&[0xFF, 0xD9]));
    let certificates = reader.certificates().unwrap().list;
    assert_eq!(certificates.len(), 2);
    assert_eq!(certificates[1].key, Some(KeyId([0x60, 0x19])));
    // GET RESPONSE was necessary.
    assert!(card.received().iter().any(|c| c.0[1] == 0xC0));
}

#[test]
fn document_validity() {
    let today = date!(2026 - 12 - 25);
    for (scenario, expected) in [
        (Scenario::NoCertificates, Validity::Valid),
        (Scenario::ExpiredDocument, Validity::Expired),
    ] {
        let mut card = virtual_card(scenario);
        let identity = Card::new(&mut card).read_identity().unwrap();
        assert_eq!(identity.document.validity(today), Some(expected));
    }
}

#[test]
fn certificates_with_roles_and_keys() {
    let mut card = virtual_card(Scenario::Locked);
    let found = Card::new(&mut card).certificates().unwrap();
    assert!(!found.damaged);
    let certificates = found.list;
    let today = OffsetDateTime::now_utc().date();
    let [login, signature] = &certificates[..] else {
        panic!("expected two certificates");
    };
    assert_eq!(login.role, Role::Authentication);
    assert_eq!(login.key, Some(KeyId([0x60, 0x05])));
    assert_eq!(signature.role, Role::Signature);
    assert_eq!(signature.key, Some(KeyId([0x60, 0x19])));
    assert_eq!(login.serial_number, 1001_u16.to_be_bytes());
    assert_eq!(signature.serial_number, 1002_u16.to_be_bytes());
    for certificate in &certificates {
        assert!(certificate.common_name == "Милица Петровић");
        // The virtual card has self-signed certificates.
        assert!(certificate.issuer == "Милица Петровић");
        assert!(certificate.not_before.date() < today);
        assert_eq!(certificate.validity(today), Validity::Valid);
    }
    assert!(!format!("{certificates:?}").contains("Милица"));
    assert!(card.received().iter().all(|c| !c.carries_pin()));
}

#[test]
fn certificate_that_expires_soon() {
    let mut card = virtual_card(Scenario::CertificateExpiresSoon);
    let certificates = Card::new(&mut card).certificates().unwrap().list;
    let today = OffsetDateTime::now_utc().date();
    assert_eq!(certificates[0].validity(today), Validity::Valid);
    assert!(matches!(
        certificates[1].validity(today),
        Validity::ExpiresSoon { days_left: 20 | 21 }
    ));
}

#[test]
fn card_without_certificates() {
    let mut card = virtual_card(Scenario::NoCertificates);
    let found = Card::new(&mut card).certificates().unwrap();
    assert!(found.list.is_empty() && !found.damaged);
}

#[test]
fn role_and_key_follow_the_certificate_not_its_file() {
    // Swap the two certificate files.
    let mut transport = Tamper::new(virtual_card(Scenario::Normal), |command, card| {
        let [0x00, 0xA4, 0x00, 0x00, 0x02, 0x71, file] = *command else {
            return None;
        };
        let mut swapped = command.to_vec();
        swapped[6] = file ^ 0x01;
        Some(card.transmit(&swapped))
    });
    let certificates = Card::new(&mut transport).certificates().unwrap().list;
    assert_eq!(certificates[0].role, Role::Signature);
    assert_eq!(certificates[0].key, Some(KeyId([0x60, 0x19])));
    assert_eq!(certificates[1].role, Role::Authentication);
    assert_eq!(certificates[1].key, Some(KeyId([0x60, 0x05])));
}

/// The keys of the certificates when the card changes the start of the public
/// key file of the signature key.
fn with_public_key_file(change: fn(&mut Vec<u8>)) -> Vec<Option<KeyId>> {
    let mut selected = false;
    let mut transport = Tamper::new(virtual_card(Scenario::Normal), |command, card| {
        if command[1] == 0xA4 {
            selected = command.get(5..7) == Some(&[0x60, 0x18]);
        }
        (selected && command.starts_with(&[0x00, 0xB0, 0x00, 0x00])).then(|| {
            let mut answer = card.process(command).ok_or(Error::CardRemoved)?;
            change(&mut answer);
            Ok(answer)
        })
    });
    let certificates = Card::new(&mut transport).certificates().unwrap().list;
    certificates.iter().map(|c| c.key).collect()
}

#[test]
fn a_key_needs_the_public_key_of_the_certificate() {
    let login = Some(KeyId([0x60, 0x05]));
    assert_eq!(
        with_public_key_file(|_| {}),
        [login, Some(KeyId([0x60, 0x19]))]
    );
    // One bit of the modulus is different.
    assert_eq!(
        with_public_key_file(|answer| answer[20] ^= 1),
        [login, None]
    );
    // The modulus says that it is longer than the record.
    assert_eq!(
        with_public_key_file(|answer| answer[5] = 0xFF),
        [login, None]
    );
}

#[test]
fn damaged_key_map_keeps_the_certificates() {
    // The index file does not exist.
    let mut transport = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        command
            .starts_with(&[0x00, 0xA4, 0x00, 0x00, 0x02, 0x8F, 0xFF])
            .then(|| Ok(vec![0x6A, 0x82]))
    });
    let certificates = Card::new(&mut transport).certificates().unwrap().list;
    assert_eq!(certificates.len(), 2);
    assert!(certificates.iter().all(|c| c.key.is_none()));
}

/// Damages the compressed stream of the first `count` certificate files.
fn damage_certificates(count: u32) -> (usize, bool, Vec<Option<KeyId>>) {
    let mut reads = 0;
    let mut transport = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        // The first bytes of the compressed stream.
        if command != [0x00, 0xB0, 0x00, 0x02, 0xFF] {
            return None;
        }
        reads += 1;
        (reads <= count).then(|| Ok([vec![0x55; 255], vec![0x90, 0x00]].concat()))
    });
    let found = Card::new(&mut transport).certificates().unwrap();
    let keys = found.list.iter().map(|c| c.key).collect();
    (found.list.len(), found.damaged, keys)
}

#[test]
fn a_damaged_certificate_does_not_hide_the_other() {
    let signature = Some(KeyId([0x60, 0x19]));
    assert_eq!(damage_certificates(1), (1, true, vec![signature]));
    assert_eq!(damage_certificates(2), (0, true, vec![]));
}

#[test]
fn a_file_that_ends_too_early_is_an_error() {
    let mut transport = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        // The header of the first data file claims 65535 bytes.
        (command == [0x00, 0xB0, 0x00, 0x00, 0x04]).then(|| Ok(vec![0, 0, 0xFF, 0xFF, 0x90, 0x00]))
    });
    assert!(matches!(
        Card::new(&mut transport).read_identity(),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn atr_of_a_removed_card() {
    let mut card = virtual_card(Scenario::RemovedAfter(0));
    assert!(Card::new(&mut card).read_identity().is_err());
    assert!(matches!(Transport::atr(&mut card), Err(Error::CardRemoved)));
}
