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
}

impl Copyable {
    pub fn button_label(self) -> String {
        match self {
            Self::PersonalNumber => gettext("Copy Personal Number"),
            Self::DocumentNumber => gettext("Copy Document Number"),
            Self::Address => gettext("Copy Address"),
        }
    }

    pub fn copied_message(self) -> String {
        match self {
            Self::PersonalNumber => gettext("Personal number copied"),
            Self::DocumentNumber => gettext("Document number copied"),
            Self::Address => gettext("Address copied"),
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

fn certificate_row_for(role: Role, validity: Validity, expiry: Date) -> CertificateRow {
    let detail = validity_text(validity, expiry);
    let state = match validity {
        Validity::Valid | Validity::NoExpiry => gettext("Valid"),
        Validity::ExpiresSoon { .. } => gettext("Expires soon"),
        Validity::Expired => gettext("Expired"),
    };
    CertificateRow {
        name: match role {
            Role::Authentication => gettext("Login"),
            Role::Signature => gettext("Signature"),
        },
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
