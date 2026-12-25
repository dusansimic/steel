//! The text for the data of a card. No widgets, so that tests check it.

use gettextrs::{gettext, ngettext};
use gtk::glib;
use steel_card::time::{Date, Month};
use steel_card::{CardDate, Certificate, Document, DocumentKind, Identity, Role, Validity};

/// How good a validity is. It selects the colour.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    Good,
    Warning,
    Bad,
    Neutral,
}

impl Level {
    pub fn css_class(self) -> &'static str {
        match self {
            Self::Good => "success",
            Self::Warning => "warning",
            Self::Bad => "error",
            Self::Neutral => "dim-label",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub level: Level,
    pub text: String,
}

/// The values that the user can copy.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Copyable {
    PersonalNumber,
    DocumentNumber,
    Address,
    CertificateSerial,
    CertificateFingerprint,
}

impl Copyable {
    pub fn button_label(self) -> String {
        match self {
            Self::PersonalNumber => gettext("Copy Personal Number"),
            Self::DocumentNumber => gettext("Copy Document Number"),
            Self::Address => gettext("Copy Address"),
            Self::CertificateSerial => gettext("Copy Serial Number"),
            Self::CertificateFingerprint => gettext("Copy Fingerprint"),
        }
    }

    pub fn copied_message(self) -> String {
        match self {
            Self::PersonalNumber => gettext("Personal number copied"),
            Self::DocumentNumber => gettext("Document number copied"),
            Self::Address => gettext("Address copied"),
            Self::CertificateSerial => gettext("Serial number copied"),
            Self::CertificateFingerprint => gettext("Fingerprint copied"),
        }
    }
}

/// One row with a value.
#[derive(Clone, PartialEq, Eq)]
pub struct Field {
    pub label: String,
    pub value: String,
    pub copy: Option<Copyable>,
}

pub fn today() -> Date {
    glib::DateTime::now_local()
        .ok()
        .and_then(|now| {
            let month = Month::try_from(u8::try_from(now.month()).ok()?).ok()?;
            let day = u8::try_from(now.day_of_month()).ok()?;
            Date::from_calendar_date(now.year(), month, day).ok()
        })
        .unwrap_or(Date::MIN)
}

/// The date as Serbian documents write it.
pub fn date(date: Date) -> String {
    format!(
        "{:02}.{:02}.{}.",
        date.day(),
        u8::from(date.month()),
        date.year()
    )
}

fn card_date(value: Option<&CardDate>) -> String {
    match value {
        Some(CardDate::Date(value)) => date(*value),
        Some(CardDate::Text(text)) => text.clone(),
        None => String::new(),
    }
}

fn with_date(message: &str, value: Date) -> String {
    message.replace("{date}", &date(value))
}

fn expires_soon(days_left: i64) -> String {
    if days_left == 0 {
        return gettext("Expires today");
    }
    let days = u32::try_from(days_left).unwrap_or_default();
    ngettext("Expires in {days} day", "Expires in {days} days", days)
        .replace("{days}", &days.to_string())
}

fn validity_text(validity: Validity, expiry: Date) -> Status {
    let (level, text) = match validity {
        Validity::Valid => (
            Level::Good,
            with_date(&gettext("Valid until {date}"), expiry),
        ),
        Validity::ExpiresSoon { days_left } => (Level::Warning, expires_soon(days_left)),
        Validity::Expired => (Level::Bad, with_date(&gettext("Expired on {date}"), expiry)),
        Validity::NoExpiry => (Level::Neutral, gettext("No expiry date")),
    };
    Status { level, text }
}

/// `None` when the expiry date on the card is not a date.
pub fn document_status(document: &Document, today: Date) -> Option<Status> {
    match document.validity(today)? {
        Validity::NoExpiry => Some(Status {
            level: Level::Neutral,
            text: gettext("No expiry date"),
        }),
        validity => match document.expires {
            Some(CardDate::Date(expiry)) => Some(validity_text(validity, expiry)),
            _ => None,
        },
    }
}

/// A row of the certificate list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CertificateRow {
    pub name: String,
    pub detail: String,
    pub state: Status,
}

pub fn certificate_row(certificate: &Certificate, today: Date) -> CertificateRow {
    certificate_row_for(
        certificate.role,
        certificate.validity(today),
        certificate.not_after.date(),
    )
}

fn role_name(role: Role) -> String {
    match role {
        Role::Authentication => gettext("Login"),
        Role::Signature => gettext("Signature"),
    }
}

/// `0A FF`. The spaces are where a long value wraps.
fn hex_pairs(bytes: &[u8]) -> String {
    let pairs: Vec<String> = bytes.iter().map(|byte| format!("{byte:02X}")).collect();
    pairs.join(" ")
}

/// The details of a certificate.
pub fn certificate_fields(certificate: &Certificate) -> Vec<Field> {
    let fingerprint = glib::compute_checksum_for_data(glib::ChecksumType::Sha256, &certificate.der)
        .unwrap_or_default();
    let fingerprint: Vec<&str> = fingerprint
        .as_bytes()
        .chunks(2)
        .filter_map(|pair| std::str::from_utf8(pair).ok())
        .collect();
    fields([
        (gettext("Owner"), certificate.common_name.clone(), None),
        (gettext("Issuer"), certificate.issuer.clone(), None),
        (
            gettext("Serial number"),
            hex_pairs(&certificate.serial_number),
            Some(Copyable::CertificateSerial),
        ),
        (
            gettext("Valid from"),
            date(certificate.not_before.date()),
            None,
        ),
        (
            gettext("Valid until"),
            date(certificate.not_after.date()),
            None,
        ),
        (gettext("Use"), role_name(certificate.role), None),
        (
            gettext("SHA-256 fingerprint"),
            fingerprint.join(" ").to_uppercase(),
            Some(Copyable::CertificateFingerprint),
        ),
    ])
}

/// The warning about a low number of PIN attempts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttemptsWarning {
    pub title: String,
    pub detail: String,
    /// The next wrong PIN locks the card, or it is locked.
    pub severe: bool,
}

/// `None` with all three attempts. A login in a browser gives no warning, so
/// the user must see it here.
pub fn attempts_warning(attempts: u8) -> Option<AttemptsWarning> {
    let (title, detail) = match attempts {
        0 => (
            gettext("The Card Is Locked"),
            gettext("There are no PIN attempts left. Only the police (MUP) can unlock the card."),
        ),
        1 => (
            crate::pin_dialog::attempts_text(attempts),
            gettext(
                "If you type a wrong PIN, also in the browser, the card locks and only the police (MUP) can unlock it. The browser does not warn you.",
            ),
        ),
        2 => (
            crate::pin_dialog::attempts_text(attempts),
            gettext("The browser does not warn you about this. Type your PIN with care."),
        ),
        _ => return None,
    };
    Some(AttemptsWarning {
        title,
        detail,
        severe: attempts < 2,
    })
}

fn certificate_row_for(role: Role, validity: Validity, expiry: Date) -> CertificateRow {
    let detail = validity_text(validity, expiry);
    let state = match validity {
        Validity::Valid | Validity::NoExpiry => gettext("Valid"),
        Validity::ExpiresSoon { .. } => gettext("Expires soon"),
        Validity::Expired => gettext("Expired"),
    };
    CertificateRow {
        name: role_name(role),
        detail: detail.text,
        state: Status {
            level: detail.level,
            text: state,
        },
    }
}

fn fields<const N: usize>(rows: [(String, String, Option<Copyable>); N]) -> Vec<Field> {
    rows.into_iter()
        .filter(|(_, value, _)| !value.trim().is_empty())
        .map(|(label, value, copy)| Field { label, value, copy })
        .collect()
}

pub fn person_fields(identity: &Identity) -> Vec<Field> {
    let person = &identity.person;
    let birth: Vec<String> = [
        card_date(person.birth_date.as_ref()),
        person.birth_place_text(),
    ]
    .into_iter()
    .filter(|part| !part.is_empty())
    .collect();
    fields([
        (
            gettext("Personal number (JMBG)"),
            person.personal_number.clone(),
            Some(Copyable::PersonalNumber),
        ),
        (gettext("Surname"), person.surname.clone(), None),
        (gettext("Given name"), person.given_name.clone(), None),
        (gettext("Parent’s name"), person.parent_name.clone(), None),
        (gettext("Sex"), person.sex.clone(), None),
        (gettext("Date and place of birth"), birth.join(", "), None),
        (gettext("Nationality"), person.nationality.clone(), None),
        (
            gettext("Reason of stay"),
            person.reason_of_stay.clone(),
            None,
        ),
        (gettext("Note"), person.note.clone(), None),
    ])
}

pub fn document_fields(identity: &Identity) -> Vec<Field> {
    let document = &identity.document;
    let kind = match identity.kind {
        DocumentKind::IdentityCard => gettext("Identity card"),
        DocumentKind::ForeignerIdentityCard => gettext("Identity card for foreigners"),
        DocumentKind::ResidencePermit => gettext("Residence permit"),
    };
    fields([
        (gettext("Type"), kind, None),
        (
            gettext("Document number"),
            document.number.clone(),
            Some(Copyable::DocumentNumber),
        ),
        (
            gettext("Date of issue"),
            card_date(document.issued.as_ref()),
            None,
        ),
        (
            gettext("Date of expiry"),
            card_date(document.expires.as_ref()),
            None,
        ),
        (gettext("Issued by"), document.authority.clone(), None),
        (
            gettext("Serial number"),
            document.serial_number.clone(),
            None,
        ),
        (
            gettext("Chip serial number"),
            document.chip_serial_number.clone(),
            None,
        ),
    ])
}

pub fn address_fields(identity: &Identity) -> Vec<Field> {
    let address = &identity.address;
    fields([
        (gettext("Address"), address.text(), Some(Copyable::Address)),
        (gettext("Entrance"), address.entrance.clone(), None),
        (gettext("Country"), address.state.clone(), None),
        (gettext("Kind of address"), address.label.clone(), None),
        (
            gettext("Date of address change"),
            card_date(address.date.as_ref()),
            None,
        ),
    ])
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use steel_card::time::macros::date;
    use steel_card::{Card, Error};
    use steel_virtual_card::{Scenario, VirtualCard};

    use super::*;

    fn identity(kind: DocumentKind) -> Arc<Identity> {
        let card = VirtualCard::new(kind, Scenario::NoCertificates);
        let identity: Result<_, Error> = Card::new(card).read_identity();
        Arc::new(identity.unwrap())
    }

    #[test]
    fn dates_have_two_digits_and_a_final_dot() {
        assert_eq!(date(date!(1990 - 01 - 05)), "05.01.1990.");
        assert_eq!(card_date(Some(&CardDate::Text("?".into()))), "?");
        assert_eq!(card_date(None), "");
    }

    #[test]
    fn validity_texts() {
        let expiry = date!(2034 - 04 - 10);
        for (validity, level, text) in [
            (Validity::Valid, Level::Good, "Valid until 10.04.2034."),
            (
                Validity::ExpiresSoon { days_left: 21 },
                Level::Warning,
                "Expires in 21 days",
            ),
            (
                Validity::ExpiresSoon { days_left: 1 },
                Level::Warning,
                "Expires in 1 day",
            ),
            (
                Validity::ExpiresSoon { days_left: 0 },
                Level::Warning,
                "Expires today",
            ),
            (Validity::Expired, Level::Bad, "Expired on 10.04.2034."),
            (Validity::NoExpiry, Level::Neutral, "No expiry date"),
        ] {
            let status = validity_text(validity, expiry);
            assert_eq!((status.level, status.text.as_str()), (level, text));
        }
    }

    #[test]
    fn document_status_of_the_card() {
        let identity = identity(DocumentKind::IdentityCard);
        let mut document = identity.document.clone();
        let status = |document: &Document, today| document_status(document, today);
        assert_eq!(
            status(&document, date!(2026 - 01 - 01)).map(|s| s.level),
            Some(Level::Good)
        );
        assert_eq!(
            status(&document, date!(2040 - 01 - 01)).map(|s| s.level),
            Some(Level::Bad)
        );
        document.expires = None;
        assert_eq!(
            status(&document, date!(2026 - 01 - 01)).map(|s| s.level),
            Some(Level::Neutral)
        );
        document.expires = Some(CardDate::Text("?".into()));
        assert_eq!(status(&document, date!(2026 - 01 - 01)), None);
    }

    #[test]
    fn certificate_rows() {
        let row = certificate_row_for(
            Role::Signature,
            Validity::ExpiresSoon { days_left: 21 },
            date!(2027 - 01 - 01),
        );
        assert_eq!(
            (
                row.name.as_str(),
                row.detail.as_str(),
                row.state.text.as_str()
            ),
            ("Signature", "Expires in 21 days", "Expires soon")
        );
        let row = certificate_row_for(Role::Authentication, Validity::Valid, date!(2029 - 04 - 10));
        assert_eq!(
            (
                row.name.as_str(),
                row.detail.as_str(),
                row.state.text.as_str()
            ),
            ("Login", "Valid until 10.04.2029.", "Valid")
        );
    }

    fn value<'a>(fields: &'a [Field], label: &str) -> Option<&'a str> {
        fields
            .iter()
            .find(|field| field.label == label)
            .map(|field| field.value.as_str())
    }

    #[test]
    fn address_and_birth_are_one_line() {
        let identity = identity(DocumentKind::IdentityCard);
        let address = address_fields(&identity);
        assert!(value(&address, "Address") == Some("Крунска 12а, Врачар, Београд"));
        let person = person_fields(&identity);
        assert!(
            value(&person, "Date and place of birth")
                == Some("01.01.1990., Београд, Савски венац, Република Србија")
        );
    }

    #[test]
    fn empty_fields_are_hidden() {
        let person = person_fields(&identity(DocumentKind::IdentityCard));
        for label in ["Nationality", "Reason of stay", "Note"] {
            assert!(value(&person, label).is_none(), "{label}");
        }
        let person = person_fields(&identity(DocumentKind::ResidencePermit));
        for label in ["Nationality", "Reason of stay", "Note"] {
            assert!(value(&person, label).is_some(), "{label}");
        }
        assert!(
            value(
                &address_fields(&identity(DocumentKind::IdentityCard)),
                "Entrance"
            )
            .is_none()
        );
    }

    #[test]
    fn a_warning_shows_below_three_attempts() {
        assert_eq!(attempts_warning(3), None);
        let severe: Vec<bool> = (0..3)
            .map(|attempts| attempts_warning(attempts).unwrap().severe)
            .collect();
        assert_eq!(severe, [true, true, false]);
    }

    #[test]
    fn certificate_details() {
        let card = VirtualCard::new(DocumentKind::IdentityCard, Scenario::Normal);
        let list = Card::new(card).certificates().unwrap().list;
        let signature = &list[1];
        let fields = certificate_fields(signature);
        assert_eq!(value(&fields, "Serial number"), Some("03 EA"));
        assert_eq!(value(&fields, "Use"), Some("Signature"));
        assert_eq!(
            value(&fields, "Valid until"),
            Some(date(signature.not_after.date()).as_str())
        );
        let fingerprint = value(&fields, "SHA-256 fingerprint").unwrap();
        assert_eq!(fingerprint.len(), 32 * 3 - 1);
        assert!(
            fingerprint
                .split(' ')
                .all(|pair| pair.len() == 2 && u8::from_str_radix(pair, 16).is_ok())
        );
        let copies: Vec<_> = fields.iter().filter_map(|field| field.copy).collect();
        assert_eq!(
            copies,
            [
                Copyable::CertificateSerial,
                Copyable::CertificateFingerprint
            ]
        );
    }

    #[test]
    fn three_values_can_be_copied() {
        let identity = identity(DocumentKind::IdentityCard);
        let copies: Vec<Copyable> = [
            person_fields(&identity),
            document_fields(&identity),
            address_fields(&identity),
        ]
        .concat()
        .iter()
        .filter_map(|field| field.copy)
        .collect();
        assert_eq!(
            copies,
            [
                Copyable::PersonalNumber,
                Copyable::DocumentNumber,
                Copyable::Address
            ]
        );
    }
}
