//! Records of the data files: tag (2 bytes), length (2 bytes), UTF-8 value.
//! Both numbers are little-endian.

use std::collections::HashMap;

use crate::{CardDate, Error};

pub(crate) struct Records<'a>(HashMap<u16, &'a [u8]>);

impl<'a> Records<'a> {
    pub fn parse(mut data: &'a [u8]) -> Result<Self, Error> {
        let damaged = Error::Malformed("damaged record");
        let mut records = HashMap::new();
        while !data.is_empty() {
            let Some((&[t0, t1, l0, l1], rest)) = data.split_first_chunk() else {
                return Err(damaged);
            };
            let length = usize::from(u16::from_le_bytes([l0, l1]));
            let Some((value, rest)) = rest.split_at_checked(length) else {
                return Err(damaged);
            };
            records.insert(u16::from_le_bytes([t0, t1]), value);
            data = rest;
        }
        Ok(Self(records))
    }

    /// An absent record gives an empty text.
    pub fn text(&self, tag: u16) -> String {
        self.0
            .get(&tag)
            .map_or_default(|value| clean(&String::from_utf8_lossy(value)))
    }

    pub fn date(&self, tag: u16) -> Option<CardDate> {
        CardDate::parse(&self.text(tag))
    }
}

/// Text of the card goes to the screen and to files. It must be one line that
/// cannot change the order of the text around it. A NUL would also cut it.
pub(crate) fn clean(text: &str) -> String {
    let text: String = text
        .chars()
        // Marks, embeddings, overrides and isolates of the text direction.
        .filter(|c| {
            !matches!(c, '\u{061C}' | '\u{200E}' | '\u{200F}' | '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}')
        })
        .map(|c| {
            if c.is_control() || matches!(c, '\u{2028}' | '\u{2029}') {
                ' '
            } else {
                c
            }
        })
        .collect();
    text.trim().to_owned()
}

// Some cases are ported from Chitach, MIT License, Copyright (c) 2026 Vahid Zekic.
#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;

    fn record(tag: u16, value: &[u8]) -> Vec<u8> {
        let length = u16::try_from(value.len()).unwrap();
        [&tag.to_le_bytes()[..], &length.to_le_bytes(), value].concat()
    }

    #[test]
    fn two_records() {
        let records = Records::parse(&[
            0x01, 0x00, 0x05, 0x00, 0x48, 0x65, 0x6C, 0x6C, 0x6F, 0x09, 0x00, 0x05, 0x00, 0x57,
            0x6F, 0x72, 0x6C, 0x64,
        ])
        .ok()
        .unwrap();
        assert_eq!(records.text(1), "Hello");
        assert_eq!(records.text(9), "World");
        assert_eq!(records.text(2), "");
    }

    #[test]
    fn empty_last_value_is_valid() {
        let data = [record(1, b"x"), record(2, b"")].concat();
        let records = Records::parse(&data).ok().unwrap();
        assert_eq!(records.text(1), "x");
        assert_eq!(records.text(2), "");
    }

    #[test]
    fn text_has_no_control_characters() {
        for (card, shown) in [
            ("Ana\0", "Ana"),
            ("\0\0", ""),
            ("Ana\0Marija", "Ana Marija"),
            (" Ana\r\n", "Ana"),
            ("Ana\tMarija\u{7F}\u{85}", "Ana Marija"),
            ("Ana\u{2028}Marija\u{2029}", "Ana Marija"),
            (
                "\u{202E}Ana\u{202C} \u{2066}Marija\u{2069}\u{200F}",
                "Ana Marija",
            ),
            ("Петровић-Ђурђевић", "Петровић-Ђурђевић"),
        ] {
            let data = record(1, card.as_bytes());
            let records = Records::parse(&data).ok().unwrap();
            assert_eq!(records.text(1), shown, "{card:?}");
        }
        // A NUL at the end does not stop the date.
        let data = record(2, b"01021990\0");
        let records = Records::parse(&data).ok().unwrap();
        assert!(matches!(records.date(2), Some(CardDate::Date(_))));
    }

    #[test]
    fn truncated_input_is_an_error() {
        for data in [
            &[0x01, 0x00, 0x05, 0x00, 0x48, 0x65][..],
            &[0x02, 0x00],
            &[0x02, 0x00, 0x01, 0x00],
        ] {
            assert!(Records::parse(data).is_err(), "{data:02X?}");
        }
    }

    proptest! {
        #[test]
        fn never_panics(data in proptest::collection::vec(any::<u8>(), 0..600)) {
            if let Ok(records) = Records::parse(&data) {
                for tag in records.0.keys() {
                    let _ = (records.text(*tag), records.date(*tag));
                }
            }
        }

        #[test]
        fn text_is_always_clean(value in any::<String>()) {
            let shown = clean(&value);
            prop_assert!(shown.trim() == shown);
            prop_assert!(!shown.chars().any(char::is_control));
        }

        #[test]
        fn reads_back_what_was_written(
            values in proptest::collection::hash_map(
                any::<u16>(),
                // Printable text of one line without a space at an end.
                "([^\\p{C}\\p{Zl}\\p{Zp}]{0,39}[\\p{L}\\p{N}])?"
                    .prop_map(|v| v.trim_start().to_owned()),
                0..12,
            )
        ) {
            let data: Vec<u8> = values.iter().flat_map(|(t, v)| record(*t, v.as_bytes())).collect();
            let records = Records::parse(&data).ok().unwrap();
            for (tag, value) in values {
                prop_assert!(records.text(tag) == value);
            }
        }
    }
}
