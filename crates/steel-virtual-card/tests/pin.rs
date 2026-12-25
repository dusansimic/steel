//! The PIN commands. A wrong byte or a second try uses one of the three
//! attempts of a real card.

mod common;
mod recorded;
mod tamper;

use rsa::pkcs1v15::{Signature, VerifyingKey};
use rsa::pkcs8::DecodePublicKey;
use rsa::signature::Verifier;
use sha2::{Digest, Sha256};
use steel_card::{Card, Certificate, DocumentKind, Error, KeyId, LastAttempt, Pin, Role};
use steel_virtual_card::{PIN, Received, Scenario, VirtualCard};
use x509_parser::prelude::{FromDer, X509Certificate};

use common::bytes;
use recorded::commands;
use tamper::Tamper;

use LastAttempt::{Confirmed, Refuse};

const SELECT: &str = "00 A4 04 00 0C A0 00 00 00 63 50 4B 43 53 2D 31 35";
const STATE: &str = "00 20 00 80";
const VERIFY: &str = "00 20 00 80 08 31 32 33 34 00 00 00 00";
const CHANGE: &str = "00 24 00 80 10 31 32 33 34 00 00 00 00 38 37 36 35 34 33 32 31";
const SIGNATURE_KEY: KeyId = KeyId([0x60, 0x19]);
const DIGEST: [u8; 32] = [0x5A; 32];

fn virtual_card(scenario: Scenario) -> VirtualCard {
    VirtualCard::new(DocumentKind::IdentityCard, scenario)
}

fn pin(text: &str) -> Pin {
    Pin::new(text).unwrap()
}

/// The certificate that the user saw.
fn certificate(card: &VirtualCard) -> Vec<u8> {
    card.signature_certificate()
        .expect("a certificate")
        .to_vec()
}

/// The commands are those of the check of the certificate: they select and read
/// the certificate file of signatures, and no other file.
fn assert_certificate_check(commands: &[Received]) {
    assert!(commands.len() > 2);
    assert_eq!(commands[0].0, bytes("00 A4 00 00 02 71 03"));
    assert!(commands[1..].iter().all(|c| c.0[..2] == [0x00, 0xB0]));
}

fn pin_commands(commands: &[Received]) -> usize {
    commands.iter().filter(|c| c.carries_pin()).count()
}

#[derive(Debug, Clone, Copy)]
enum Action {
    Verify,
    Change,
    Sign,
}

const ACTIONS: [Action; 3] = [Action::Verify, Action::Change, Action::Sign];

fn run(card: &mut Tamper<'_>, action: Action, text: &str, last: LastAttempt) -> Result<(), Error> {
    let certificate = certificate(&card.card);
    let mut card = Card::new(card);
    let pin = pin(text);
    match action {
        Action::Verify => card.verify_pin(&pin, last),
        Action::Change => card.change_pin(&certificate, &pin, &self::pin("87654321"), last),
        Action::Sign => card
            .sign_sha256(&certificate, SIGNATURE_KEY, &DIGEST, &pin, last)
            .map(drop),
    }
}

fn plain(card: VirtualCard) -> Tamper<'static> {
    Tamper::new(card, |_, _| None)
}

#[test]
fn attempts_command() {
    let mut card = virtual_card(Scenario::Normal);
    assert_eq!(Card::new(&mut card).attempts_left().unwrap(), 3);
    assert_eq!(card.received(), commands(&[SELECT, STATE]));
}

#[test]
fn attempts_of_each_state() {
    for (scenario, attempts) in [(Scenario::OneAttemptLeft, 1), (Scenario::Locked, 0)] {
        let mut card = virtual_card(scenario);
        assert_eq!(Card::new(&mut card).attempts_left().unwrap(), attempts);
    }
}

#[test]
fn verify_command() {
    let mut card = virtual_card(Scenario::Normal);
    Card::new(&mut card).verify_pin(&pin(PIN), Refuse).unwrap();
    assert_eq!(card.received(), commands(&[SELECT, STATE, VERIFY]));
    assert_eq!(card.resets(), 1);
    assert!(!card.is_verified());
}

#[test]
fn change_commands() {
    let mut card = virtual_card(Scenario::Normal);
    let certificate = certificate(&card);
    let mut reader = Card::new(&mut card);
    reader
        .change_pin(&certificate, &pin(PIN), &pin("87654321"), Refuse)
        .unwrap();
    let received = card.received();
    let pins = received.len() - 2;
    assert_eq!(received[..2], commands(&[SELECT, STATE]));
    assert_certificate_check(&received[2..pins]);
    assert_eq!(received[pins..], commands(&[VERIFY, CHANGE]));
    assert_eq!(card.resets(), 1);
    assert!(!card.is_verified());

    let mut reader = Card::new(&mut card);
    reader.verify_pin(&pin("87654321"), Refuse).unwrap();
    assert!(matches!(
        reader.verify_pin(&pin(PIN), Refuse),
        Err(Error::WrongPin { attempts_left: 2 })
    ));
}

#[test]
fn sign_commands() {
    let mut card = virtual_card(Scenario::Normal);
    let certificate = certificate(&card);
    Card::new(&mut card)
        .sign_sha256(&certificate, SIGNATURE_KEY, &DIGEST, &pin(PIN), Refuse)
        .unwrap();
    // PKCS#1 v1.5 with SHA-256 for 2048 bits. The first byte goes in P2.
    let mut sign = bytes("00 2A 9E 00 FF 01");
    sign.extend([0xFF; 202]);
    sign.extend(bytes(
        "00 30 31 30 0D 06 09 60 86 48 01 65 03 04 02 01 05 00 04 20",
    ));
    sign.extend(DIGEST);
    sign.push(0x00);
    let mut expected = commands(&[VERIFY, "00 22 41 B6 07 80 01 00 84 02 60 19"]);
    expected.push(Received(sign));
    let received = card.received();
    let pin = received.len() - expected.len();
    assert_eq!(received[..2], commands(&[SELECT, STATE]));
    assert_certificate_check(&received[2..pin]);
    assert_eq!(received[pin..], expected);
}

fn verify_signature(certificate: &Certificate, message: &[u8], signature: &[u8]) {
    let (_, parsed) = X509Certificate::from_der(&certificate.der).unwrap();
    let key = rsa::PublicKey::from_public_key_der(parsed.public_key().raw).unwrap();
    let signature = Signature::try_from(signature).unwrap();
    VerifyingKey::<Sha256>::new(key)
        .verify(message, &signature)
        .unwrap();
}

#[test]
fn signatures_of_both_keys_verify() {
    let message = b"<envelopaEPrijave/>";
    let digest: [u8; 32] = Sha256::digest(message).into();
    for t0 in [false, true] {
        let mut card = virtual_card(Scenario::Normal);
        if t0 {
            card = card.with_t0();
        }
        let mut reader = Card::new(&mut card);
        let certificates = reader.certificates().unwrap().list;
        for certificate in &certificates {
            let signature = reader
                .sign_sha256(
                    &certificate.der,
                    certificate.key.unwrap(),
                    &digest,
                    &pin(PIN),
                    Refuse,
                )
                .unwrap();
            verify_signature(certificate, message, &signature);
        }
        assert_eq!(certificates[1].role, Role::Signature);
        assert_eq!(card.resets(), 2);
        assert!(!card.is_verified());
    }
}

#[test]
fn each_signature_needs_the_pin() {
    let mut card = virtual_card(Scenario::Normal);
    let certificate = certificate(&card);
    let mut reader = Card::new(&mut card);
    for _ in 0..2 {
        reader
            .sign_sha256(&certificate, SIGNATURE_KEY, &DIGEST, &pin(PIN), Refuse)
            .unwrap();
    }
    assert_eq!(pin_commands(card.received()), 2);
    assert_eq!(card.resets(), 2);
}

#[test]
fn wrong_pin() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::Normal));
        assert!(
            matches!(
                run(&mut card, action, "9999", Refuse),
                Err(Error::WrongPin { attempts_left: 2 })
            ),
            "{action:?}"
        );
        assert_eq!(pin_commands(&card.sent), 1, "{action:?}");
        assert_eq!(card.card.attempts_left(), 2);
        assert_eq!(card.card.resets(), 1);
    }
}

#[test]
fn locked_card_gets_no_pin() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::Locked));
        assert!(matches!(
            run(&mut card, action, PIN, Confirmed),
            Err(Error::Locked)
        ));
        assert_eq!(pin_commands(&card.sent), 0, "{action:?}");
    }
}

#[test]
fn last_attempt_needs_a_confirmation() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::OneAttemptLeft));
        assert!(matches!(
            run(&mut card, action, PIN, Refuse),
            Err(Error::LastAttempt)
        ));
        assert_eq!(pin_commands(&card.sent), 0, "{action:?}");

        run(&mut card, action, PIN, Confirmed).unwrap();
        assert_eq!(card.card.attempts_left(), 3, "{action:?}");
    }
}

#[test]
fn the_last_wrong_attempt_locks_the_card() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::OneAttemptLeft));
        assert!(matches!(
            run(&mut card, action, "9999", Confirmed),
            Err(Error::Locked)
        ));
        assert_eq!(pin_commands(&card.sent), 1, "{action:?}");
        assert_eq!(card.card.attempts_left(), 0);
    }
}

#[test]
fn a_bad_pin_format_sends_no_command() {
    let mut card = virtual_card(Scenario::Normal);
    for text in ["", "123", "123456789", "12a4"] {
        let result = Pin::new(text).and_then(|pin| Card::new(&mut card).verify_pin(&pin, Refuse));
        assert!(matches!(result, Err(Error::PinFormat)));
    }
    assert!(card.received().is_empty());
}

#[derive(Debug, Clone, Copy)]
enum Fault {
    /// The card answers with this status.
    Status(u16),
    /// The command does not arrive.
    Removed,
    Reset,
    /// The card does the command, but the answer is lost.
    LostAnswer,
}

/// The answer to the change command tells if the card did something. A lost
/// answer does not.
#[test]
fn an_unclear_change_is_an_error_of_its_own() {
    let change = |answer: Result<u16, Error>| {
        let mut answer = Some(answer);
        let mut card = Tamper::new(virtual_card(Scenario::Normal), move |command, _| {
            (command[1] == 0x24).then(|| {
                let answer = answer.take().expect("one change command");
                answer.map(|status| status.to_be_bytes().to_vec())
            })
        });
        let result = run(&mut card, Action::Change, PIN, Refuse);
        assert_eq!(pin_commands(&card.sent), 2);
        result
    };
    for answer in [
        Err(Error::CardRemoved),
        Err(Error::CardReset),
        Ok(0x6F00),
        Ok(0x6581),
        Ok(0x6300),
        Ok(0x6110),
    ] {
        assert!(matches!(change(answer), Err(Error::ChangeUnknown(_))));
    }
    for status in [0x6400, 0x6700, 0x6982, 0x6A80, 0x6D00] {
        assert!(matches!(
            change(Ok(status)),
            Err(Error::Status { status: found, .. }) if found == status
        ));
    }
    assert!(matches!(
        change(Ok(0x63C2)),
        Err(Error::WrongPin { attempts_left: 2 })
    ));
    assert!(matches!(change(Ok(0x6983)), Err(Error::Locked)));
}

/// A removal before the change command leaves no doubt: the PIN is the same.
#[test]
fn a_removal_before_the_change_command_is_clear() {
    let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        if Received(command.to_vec()).carries_pin() {
            Some(Err(Error::CardRemoved))
        } else {
            None
        }
    });
    assert!(matches!(
        run(&mut card, Action::Change, PIN, Refuse),
        Err(Error::CardRemoved)
    ));
    assert_eq!(pin_commands(&card.sent), 1);
}

#[test]
fn a_command_with_a_pin_is_never_sent_again() {
    let faults = [
        Fault::Status(0x6C10),
        Fault::Status(0x6110),
        Fault::Status(0x6300),
        Fault::Status(0x6F00),
        Fault::Removed,
        Fault::Reset,
        Fault::LostAnswer,
    ];
    // The change sends two commands with a PIN, the others send one.
    let targets = [
        (Action::Verify, 1),
        (Action::Sign, 1),
        (Action::Change, 1),
        (Action::Change, 2),
    ];
    for fault in faults {
        for (action, target) in targets {
            let mut seen = 0;
            let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, card| {
                if !Received(command.to_vec()).carries_pin() {
                    return None;
                }
                seen += 1;
                (seen == target).then(|| match fault {
                    Fault::Status(status) => Ok(status.to_be_bytes().to_vec()),
                    Fault::Removed => Err(Error::CardRemoved),
                    Fault::Reset => Err(Error::CardReset),
                    Fault::LostAnswer => {
                        card.process(command);
                        Err(Error::CardRemoved)
                    }
                })
            });
            let result = run(&mut card, action, PIN, Refuse);
            let context = format!("{fault:?} in {action:?}, command {target}");
            assert!(result.is_err(), "{context}");
            assert_eq!(pin_commands(&card.sent), target, "{context}");
            // Nothing follows the failed command: no GET RESPONSE, no resend.
            assert!(card.sent.last().unwrap().carries_pin(), "{context}");
            assert_eq!(card.card.resets(), 1, "{context}");
        }
    }
}

#[test]
fn a_reset_before_the_transaction_is_an_error() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::Normal));
        card.begin_error = Some(Error::CardReset);
        assert!(matches!(
            run(&mut card, action, PIN, Refuse),
            Err(Error::CardReset)
        ));
        assert!(card.sent.is_empty(), "{action:?}");
    }
}

#[test]
fn card_removed_in_the_middle() {
    for action in ACTIONS {
        // Each action has at least three commands.
        for limit in 0..3 {
            let mut card = plain(virtual_card(Scenario::RemovedAfter(limit)));
            assert!(matches!(
                run(&mut card, action, PIN, Refuse),
                Err(Error::CardRemoved)
            ));
            assert!(pin_commands(&card.sent) <= 1, "{action:?} after {limit}");
        }
    }
}

#[test]
fn reset_after_a_failed_signature() {
    // The card has no such key, after a correct PIN.
    let mut card = virtual_card(Scenario::Normal);
    let der = certificate(&card);
    let result = Card::new(&mut card).sign_sha256(&der, KeyId([0, 0]), &DIGEST, &pin(PIN), Refuse);
    assert!(matches!(result, Err(Error::Status { status: 0x6A88, .. })));
    assert_eq!(card.resets(), 1);
    assert!(!card.is_verified());

    // The card refuses the signature itself.
    let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        (command[1] == 0x2A).then(|| Ok(vec![0x6F, 0x00]))
    });
    assert!(run(&mut card, Action::Sign, PIN, Refuse).is_err());
    assert_eq!(card.card.resets(), 1);
    assert!(!card.card.is_verified());
}

#[test]
fn short_signature_is_an_error() {
    let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        (command[1] == 0x2A).then(|| Ok(vec![0x01, 0x90, 0x00]))
    });
    assert!(matches!(
        run(&mut card, Action::Sign, PIN, Refuse),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn no_application_selection_between_pin_and_signature() {
    let mut card = virtual_card(Scenario::Normal);
    let certificate = certificate(&card);
    Card::new(&mut card)
        .sign_sha256(&certificate, SIGNATURE_KEY, &DIGEST, &pin(PIN), Refuse)
        .unwrap();
    let after_pin = card.received().iter().skip_while(|c| !c.carries_pin());
    assert!(after_pin.clone().count() > 1);
    assert!(after_pin.into_iter().all(|c| c.0[1] != 0xA4));
}

/// The user saw the certificate of one card and another one is in the reader.
#[test]
fn another_card_gets_no_pin() {
    let seen = certificate(&virtual_card(Scenario::Normal));
    for scenario in [
        Scenario::Normal,
        Scenario::NoCertificates,
        Scenario::OneAttemptLeft,
    ] {
        let mut card = virtual_card(scenario);
        let attempts = card.attempts_left();
        let mut reader = Card::new(&mut card);
        let signed = reader.sign_sha256(&seen, SIGNATURE_KEY, &DIGEST, &pin(PIN), Confirmed);
        assert!(matches!(signed, Err(Error::AnotherCard)), "{scenario:?}");
        let changed = reader.change_pin(&seen, &pin(PIN), &pin("87654321"), Confirmed);
        assert!(matches!(changed, Err(Error::AnotherCard)), "{scenario:?}");
        assert_eq!(pin_commands(card.received()), 0, "{scenario:?}");
        assert_eq!(card.attempts_left(), attempts);
    }
}

/// A login of another program makes the library reset the card, which connects
/// again. A card can change there, so the check of the certificate comes after.
#[test]
fn a_card_that_changed_during_the_reset_gets_no_pin() {
    let mut card = plain(logged_in_elsewhere(Scenario::LoginSurvivesSelection));
    let seen = certificate(&card.card);
    card.after_reset = Some(virtual_card(Scenario::Normal));
    let signed = Card::new(&mut card).sign_sha256(&seen, SIGNATURE_KEY, &DIGEST, &pin(PIN), Refuse);
    assert!(matches!(signed, Err(Error::AnotherCard)));
    assert!(card.after_reset.is_none(), "there was no reset");
    assert_eq!(pin_commands(&card.sent), 0);
}

#[test]
fn debug_output_hides_the_pin() {
    let mut card = virtual_card(Scenario::Normal);
    Card::new(&mut card).verify_pin(&pin(PIN), Refuse).unwrap();
    let text = format!("{:?}", card.received());
    assert!(text.contains("00200080+9"));
    assert!(!text.contains("31323334"));
}

/// A card where another program entered the PIN and the login is still active.
fn logged_in_elsewhere(scenario: Scenario) -> VirtualCard {
    let mut card = virtual_card(scenario);
    for command in [SELECT, VERIFY] {
        let answer = card.process(&bytes(command)).unwrap();
        assert_eq!(answer, [0x90, 0x00]);
    }
    assert!(card.is_verified());
    card
}

#[test]
fn attempts_left_keeps_the_login_of_another_program() {
    let mut card = logged_in_elsewhere(Scenario::LoginSurvivesSelection);
    assert!(matches!(
        Card::new(&mut card).attempts_left(),
        Err(Error::AlreadyVerified)
    ));
    assert!(card.is_verified());
    assert_eq!(card.resets(), 0);
}

#[test]
fn the_pin_is_checked_during_the_login_of_another_program() {
    for action in ACTIONS {
        let mut card = plain(logged_in_elsewhere(Scenario::LoginSurvivesSelection));
        assert!(
            matches!(
                run(&mut card, action, "9999", Refuse),
                Err(Error::WrongPin { attempts_left: 2 })
            ),
            "{action:?}"
        );
        // One reset before the PIN and one at the end.
        assert_eq!(card.card.resets(), 2, "{action:?}");
        assert_eq!(pin_commands(&card.sent), 1, "{action:?}");

        let mut card = plain(logged_in_elsewhere(Scenario::LoginSurvivesSelection));
        run(&mut card, action, PIN, Refuse).unwrap();
        assert!(!card.card.is_verified());
    }
}

#[test]
fn a_card_that_stays_verified_gets_no_pin() {
    for action in ACTIONS {
        let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
            (command == [0x00, 0x20, 0x00, 0x80]).then(|| Ok(vec![0x90, 0x00]))
        });
        assert!(matches!(
            run(&mut card, action, PIN, Confirmed),
            Err(Error::AlreadyVerified)
        ));
        assert_eq!(pin_commands(&card.sent), 0, "{action:?}");
    }
}

#[test]
fn a_count_above_three_is_an_error() {
    for action in ACTIONS {
        // As the answer to the state query.
        let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
            (command == [0x00, 0x20, 0x00, 0x80]).then(|| Ok(vec![0x63, 0xC4]))
        });
        assert!(matches!(
            run(&mut card, action, PIN, Confirmed),
            Err(Error::Status { status: 0x63C4, .. })
        ));
        assert_eq!(pin_commands(&card.sent), 0, "{action:?}");

        // As the answer to the PIN.
        let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
            Received(command.to_vec())
                .carries_pin()
                .then(|| Ok(vec![0x63, 0xCF]))
        });
        assert!(matches!(
            run(&mut card, action, PIN, Refuse),
            Err(Error::Status { status: 0x63CF, .. })
        ));
    }
}

#[test]
fn a_failed_reset_is_an_error() {
    for action in ACTIONS {
        let mut card = plain(virtual_card(Scenario::Normal));
        card.end_error = Some(Error::ResetFailed(None));
        assert!(matches!(
            run(&mut card, action, PIN, Refuse),
            Err(Error::ResetFailed(None))
        ));
        // The PIN operation ran one time and is not repeated.
        let expected = if matches!(action, Action::Change) {
            2
        } else {
            1
        };
        assert_eq!(pin_commands(&card.sent), expected, "{action:?}");

        // The caller also gets the attempts that are left.
        let mut card = plain(virtual_card(Scenario::Normal));
        card.end_error = Some(Error::ResetFailed(None));
        let Err(Error::ResetFailed(Some(cause))) = run(&mut card, action, "9999", Refuse) else {
            panic!("no failed reset with a cause in {action:?}");
        };
        assert!(matches!(*cause, Error::WrongPin { attempts_left: 2 }));
    }
}

#[test]
fn a_failed_signature_and_a_failed_reset() {
    let mut card = Tamper::new(virtual_card(Scenario::Normal), |command, _| {
        (command[1] == 0x2A).then(|| Ok(vec![0x6F, 0x00]))
    });
    card.end_error = Some(Error::ResetFailed(None));
    let Err(Error::ResetFailed(Some(cause))) = run(&mut card, Action::Sign, PIN, Refuse) else {
        panic!("no failed reset with a cause");
    };
    assert!(matches!(*cause, Error::Status { status: 0x6F00, .. }));
    assert!(card.card.is_verified());
}
