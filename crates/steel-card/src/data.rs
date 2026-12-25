//! The data of an identity document.

use std::fmt;

use time::{Date, Month};

use crate::Error;
use crate::tlv::Records;

/// A certificate or document with this number of days or fewer expires soon.
pub const EXPIRES_SOON_DAYS: i64 = 30;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum DocumentKind {
    IdentityCard,
    ForeignerIdentityCard,
    ResidencePermit,
}

impl DocumentKind {
    pub const ALL: [Self; 3] = [
        Self::IdentityCard,
        Self::ForeignerIdentityCard,
        Self::ResidencePermit,
    ];

    /// The identifier of the card application that holds this document.
    #[must_use]
    pub fn aid(self) -> &'static [u8] {
        match self {
            Self::IdentityCard => b"\xF3\x81\x00\x00\x02SERID\x01",
            Self::ForeignerIdentityCard => b"\xF3\x81\x00\x00\x02SERIF\x01",
            Self::ResidencePermit => b"\xF3\x81\x00\x00\x02SERRP\x01",
        }
    }
}

/// A date from the card. The card writes dates as `DDMMYYYY`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CardDate {
    Date(Date),
    /// The original text, when it is not a date.
    Text(String),
}

impl CardDate {
    /// `None` when there is no date: an empty text, or the year `0000` that
    /// the card uses for "not available".
    pub(crate) fn parse(text: &str) -> Option<Self> {
        if text.is_empty() {
            return None;
        }
        if text.len() != 8 || !text.bytes().all(|b| b.is_ascii_digit()) {
            return Some(Self::Text(text.to_owned()));
        }
        let number = |from: usize, to: usize| text[from..to].parse::<u16>().unwrap_or_default();
        let (day, month, year) = (number(0, 2), number(2, 4), number(4, 8));
        if year == 0 {
            return None;
        }
        let date = u8::try_from(month)
            .ok()
            .and_then(|month| Month::try_from(month).ok())
            .zip(u8::try_from(day).ok())
            .and_then(|(month, day)| Date::from_calendar_date(year.into(), month, day).ok());
        Some(date.map_or_else(|| Self::Text(text.to_owned()), Self::Date))
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Validity {
    Valid,
    /// The last valid day is `days_left` days after today.
    ExpiresSoon {
        days_left: i64,
    },
    Expired,
    NoExpiry,
}

impl Validity {
    /// The expiry date is the last valid day.
    #[must_use]
    pub fn on(today: Date, expiry: Date) -> Self {
        match (expiry - today).whole_days() {
            ..0 => Self::Expired,
            days_left @ 0..=EXPIRES_SOON_DAYS => Self::ExpiresSoon { days_left },
            _ => Self::Valid,
        }
    }
}

/// Personal data must not get into a log, so `Debug` shows only the type name.
macro_rules! redacted_debug {
    ($($type:ident),+) => {$(
        impl fmt::Debug for $type {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.debug_struct(stringify!($type)).finish_non_exhaustive()
            }
        }
    )+};
}
redacted_debug!(Identity, Document, Person, Address);

/// All text data of a card. The photo is a separate read.
#[derive(Clone)]
pub struct Identity {
    pub kind: DocumentKind,
    pub document: Document,
    pub person: Person,
    pub address: Address,
}

#[derive(Clone)]
pub struct Document {
    pub number: String,
    pub type_code: String,
    pub serial_number: String,
    pub issued: Option<CardDate>,
    pub expires: Option<CardDate>,
    pub authority: String,
    pub chip_serial_number: String,
    pub name: String,
}

impl Document {
    /// `None` when the card has an expiry date that is not a date.
    #[must_use]
    pub fn validity(&self, today: Date) -> Option<Validity> {
        match &self.expires {
            None => Some(Validity::NoExpiry),
            Some(CardDate::Date(expiry)) => Some(Validity::on(today, *expiry)),
            Some(CardDate::Text(_)) => None,
        }
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, Error> {
        let r = Records::parse(data)?;
        Ok(Self {
            number: r.text(1546),
            type_code: r.text(1547),
            serial_number: r.text(1548),
            issued: r.date(1549),
            expires: r.date(1550),
            authority: r.text(1551),
            chip_serial_number: r.text(1681),
            name: r.text(1682),
        })
    }
}

#[derive(Clone)]
pub struct Person {
    /// The unique personal number (JMBG).
    pub personal_number: String,
    pub surname: String,
    pub given_name: String,
    pub parent_name: String,
    pub sex: String,
    pub birth_place: String,
    pub birth_municipality: String,
    pub birth_state: String,
    pub birth_date: Option<CardDate>,
    pub birth_state_code: String,
    pub nationality: String,
    pub reason_of_stay: String,
    pub note: String,
}

impl Person {
    /// Place, municipality and state of birth as one line.
    #[must_use]
    pub fn birth_place_text(&self) -> String {
        join(&[
            &self.birth_place,
            &self.birth_municipality,
            &self.birth_state,
        ])
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, Error> {
        let r = Records::parse(data)?;
        let mut reason_of_stay = r.text(1683);
        if reason_of_stay.is_empty() {
            reason_of_stay = r.text(1582);
        }
        Ok(Self {
            personal_number: r.text(1558),
            surname: r.text(1559),
            given_name: r.text(1560),
            parent_name: r.text(1561),
            sex: r.text(1562),
            birth_place: r.text(1563),
            birth_municipality: r.text(1564),
            birth_state: r.text(1565),
            birth_date: r.date(1566),
            birth_state_code: r.text(1567),
            nationality: r.text(1583),
            reason_of_stay,
            note: r.text(1684),
        })
    }
}

#[derive(Clone, Default)]
pub struct Address {
    pub state: String,
    pub municipality: String,
    pub place: String,
    pub street: String,
    pub number: String,
    pub letter: String,
    pub entrance: String,
    pub floor: String,
    pub apartment: String,
    /// The date of the last change of address.
    pub date: Option<CardDate>,
    pub label: String,
}

impl Address {
    /// The address as one line: street and number, municipality, place.
    // Same order as Baš Čelik, MIT License, Copyright (c) 2023 - 2026 Nikola Ubavić.
    #[must_use]
    pub fn text(&self) -> String {
        let mut number = format!("{}{}", self.number, self.letter);
        if !number.is_empty() {
            for part in [&self.floor, &self.apartment] {
                if !part.is_empty() {
                    number.push('/');
                    number.push_str(part);
                }
            }
        }
        let street = format!("{} {number}", self.street);
        join(&[street.trim(), &self.municipality, &self.place])
    }

    pub(crate) fn parse(data: &[u8]) -> Result<Self, Error> {
        let r = Records::parse(data)?;
        Ok(Self {
            state: r.text(1568),
            municipality: r.text(1569),
            place: r.text(1570),
            street: r.text(1571),
            number: r.text(1572),
            letter: r.text(1573),
            entrance: r.text(1574),
            floor: r.text(1575),
            apartment: r.text(1578),
            date: r.date(1580),
            label: r.text(1581),
        })
    }
}

fn join(parts: &[&str]) -> String {
    let present: Vec<&str> = parts.iter().copied().filter(|p| !p.is_empty()).collect();
    present.join(", ")
}

#[cfg(test)]
mod tests {
    use time::macros::date;

    use super::*;

    #[test]
    fn dates() {
        assert_eq!(
            CardDate::parse("23051987"),
            Some(CardDate::Date(date!(1987 - 05 - 23)))
        );
        assert_eq!(CardDate::parse(""), None);
        assert_eq!(CardDate::parse("01010000"), None);
        for text in ["31022020", "01132020", "123", "1.1.1990", "Неограничен"] {
            assert_eq!(CardDate::parse(text), Some(CardDate::Text(text.to_owned())));
        }
    }

    #[test]
    fn validity_limits() {
        let today = date!(2026 - 01 - 10);
        for (expiry, expected) in [
            (date!(2026 - 01 - 09), Validity::Expired),
            (today, Validity::ExpiresSoon { days_left: 0 }),
            (
                date!(2026 - 02 - 09),
                Validity::ExpiresSoon { days_left: 30 },
            ),
            (date!(2026 - 02 - 10), Validity::Valid),
        ] {
            assert_eq!(Validity::on(today, expiry), expected, "{expiry}");
        }
    }

    #[test]
    fn validity_without_a_date() {
        let mut document = Document::parse(&[]).unwrap();
        let today = date!(2026 - 01 - 10);
        assert_eq!(document.validity(today), Some(Validity::NoExpiry));
        document.expires = Some(CardDate::Text("?".to_owned()));
        assert_eq!(document.validity(today), None);
    }

    #[test]
    fn address_line() {
        let mut address = Address {
            street: "Крунска".to_owned(),
            number: "12".to_owned(),
            letter: "а".to_owned(),
            municipality: "Врачар".to_owned(),
            place: "Београд".to_owned(),
            ..Address::default()
        };
        assert!(address.text() == "Крунска 12а, Врачар, Београд");
        address.floor = "3".to_owned();
        address.apartment = "5".to_owned();
        assert!(address.text() == "Крунска 12а/3/5, Врачар, Београд");
        address.street.clear();
        address.number.clear();
        address.letter.clear();
        assert!(address.text() == "Врачар, Београд");
        assert!(Address::default().text().is_empty());
    }

    #[test]
    fn debug_hides_personal_data() {
        let person = Person::parse(&[0x17, 0x06, 0x02, 0x00, b'A', b'B']).unwrap();
        assert_eq!(person.surname.len(), 2);
        assert_eq!(format!("{person:?}"), "Person { .. }");
    }
}
