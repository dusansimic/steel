//! Certificate names in the text forms that Java writes, because the tax server
//! is a Java program.
//!
//! The rules come from eKarta (<https://github.com/vladbabic/ekarta>,
//! MIT License, see `THIRD_PARTY.md`).

use std::fmt::Write as _;

use x509_parser::asn1_rs::ToDer;
use x509_parser::x509::{AttributeTypeAndValue, X509Name};

const COMMON_NAME: &str = "2.5.4.3";
const SURNAME: &str = "2.5.4.4";
const GIVEN_NAME: &str = "2.5.4.42";

/// `X500Principal.getName()`: RFC 2253, without spaces.
pub(crate) fn rfc2253(name: &X509Name<'_>) -> String {
    format(name, ",", "+", |attribute| {
        let oid = attribute.attr_type().to_id_string();
        let Some(keyword) = rfc2253_keyword(&oid) else {
            return format!("{oid}=#{}", der_hex(attribute));
        };
        let Some(value) = string(attribute) else {
            return format!("{keyword}=#{}", der_hex(attribute));
        };
        let mut result = format!("{keyword}=");
        let last = value.chars().count().saturating_sub(1);
        for (index, character) in value.chars().enumerate() {
            let escape = match character {
                ',' | '+' | '"' | '\\' | '<' | '>' | ';' => true,
                '#' => index == 0,
                ' ' => index == 0 || index == last,
                _ => false,
            };
            if escape {
                result.push('\\');
            }
            result.push(character);
        }
        result
    })
}

/// `X500Principal.toString()`.
pub(crate) fn java(name: &X509Name<'_>) -> String {
    format(name, ", ", " + ", |attribute| {
        let oid = attribute.attr_type().to_id_string();
        let keyword = java_keyword(&oid).map_or_else(|| format!("OID.{oid}"), str::to_owned);
        match string(attribute) {
            Some(value) => format!("{keyword}={}", quote(&value)),
            None => format!("{keyword}=#{}", der_hex(attribute)),
        }
    })
}

/// The given name and the surname. The common name of a card holder ends with
/// numbers, one of them the personal number, which the page must not get.
pub(crate) fn holder(name: &X509Name<'_>) -> String {
    let value = |oid: &str| {
        name.iter_attributes()
            .find(|attribute| attribute.attr_type().to_id_string() == oid)
            .and_then(string)
    };
    if let (Some(given), Some(surname)) = (value(GIVEN_NAME), value(SURNAME)) {
        return format!("{given} {surname}");
    }
    let common_name = value(COMMON_NAME).unwrap_or_default();
    let words: Vec<&str> = common_name
        .split_whitespace()
        .filter(|word| !is_number(word))
        .collect();
    words.join(" ")
}

fn is_number(word: &str) -> bool {
    word.chars().any(|c| c.is_ascii_digit()) && word.chars().all(|c| c.is_ascii_digit() || c == '-')
}

/// Java writes the last part of the DER name first.
fn format(
    name: &X509Name<'_>,
    between: &str,
    within: &str,
    attribute: impl Fn(&AttributeTypeAndValue<'_>) -> String,
) -> String {
    let mut parts: Vec<String> = name
        .iter_rdn()
        .map(|rdn| {
            let attributes: Vec<String> = rdn.iter().map(&attribute).collect();
            attributes.join(within)
        })
        .collect();
    parts.reverse();
    parts.join(between)
}

fn quote(value: &str) -> String {
    let space = |c: char| c == ' ' || c == '\n';
    let needs_quotes = value.contains([',', '+', '=', '\n', '<', '>', '#', ';', '\\', '"'])
        || value.starts_with(space)
        || value.ends_with(space)
        || value
            .chars()
            .zip(value.chars().skip(1))
            .any(|(a, b)| space(a) && space(b));
    let escaped = value.replace('\\', "\\\\").replace('"', "\\\"");
    if needs_quotes {
        format!("\"{escaped}\"")
    } else {
        escaped
    }
}

/// `None` for a value that is not a string.
fn string(attribute: &AttributeTypeAndValue<'_>) -> Option<String> {
    let value = attribute.attr_value();
    let data = value.data;
    match value.header.tag().0 {
        // UTF8String, NumericString, PrintableString, IA5String, VisibleString
        12 | 18 | 19 | 22 | 26 => std::str::from_utf8(data).ok().map(str::to_owned),
        // T61String: Java reads it as Latin-1.
        20 => Some(data.iter().map(|&byte| char::from(byte)).collect()),
        // BMPString
        30 => {
            let (pairs, rest) = data.as_chunks::<2>();
            let units: Vec<u16> = pairs.iter().map(|&pair| u16::from_be_bytes(pair)).collect();
            String::from_utf16(&units).ok().filter(|_| rest.is_empty())
        }
        _ => None,
    }
}

fn der_hex(attribute: &AttributeTypeAndValue<'_>) -> String {
    let der = attribute.attr_value().to_der_vec().unwrap_or_default();
    der.iter().fold(String::new(), |mut hex, byte| {
        // Writing to a String cannot fail.
        let _ = write!(hex, "{byte:02x}");
        hex
    })
}

fn rfc2253_keyword(oid: &str) -> Option<&'static str> {
    Some(match oid {
        COMMON_NAME => "CN",
        "2.5.4.6" => "C",
        "2.5.4.7" => "L",
        "2.5.4.8" => "ST",
        "2.5.4.9" => "STREET",
        "2.5.4.10" => "O",
        "2.5.4.11" => "OU",
        "0.9.2342.19200300.100.1.1" => "UID",
        "0.9.2342.19200300.100.1.25" => "DC",
        _ => return None,
    })
}

fn java_keyword(oid: &str) -> Option<&'static str> {
    rfc2253_keyword(oid).or(match oid {
        SURNAME => Some("SURNAME"),
        "2.5.4.5" => Some("SERIALNUMBER"),
        "2.5.4.12" => Some("T"),
        GIVEN_NAME => Some("GIVENNAME"),
        "2.5.4.43" => Some("INITIALS"),
        "2.5.4.44" => Some("GENERATION"),
        "2.5.4.46" => Some("DNQ"),
        "1.2.840.113549.1.9.1" => Some("EMAILADDRESS"),
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use x509_parser::prelude::FromDer;

    use super::*;

    const UTF8: u8 = 12;

    /// A DER element with a short or a two byte length.
    fn element(tag: u8, content: &[u8]) -> Vec<u8> {
        let mut element = vec![tag];
        match u8::try_from(content.len()) {
            Ok(length) if length < 0x80 => element.push(length),
            _ => {
                element.push(0x82);
                element.extend(u16::try_from(content.len()).unwrap().to_be_bytes());
            }
        }
        element.extend_from_slice(content);
        element
    }

    fn attribute(oid: &[u8], tag: u8, value: &[u8]) -> Vec<u8> {
        element(0x30, &[element(6, oid), element(tag, value)].concat())
    }

    /// Each inner list is one part of the name, in DER order.
    fn name(parts: &[Vec<Vec<u8>>]) -> Vec<u8> {
        let sets: Vec<u8> = parts
            .iter()
            .flat_map(|part| element(0x31, &part.concat()))
            .collect();
        element(0x30, &sets)
    }

    fn texts(der: &[u8]) -> (String, String, String) {
        let (_, name) = X509Name::from_der(der).unwrap();
        (java(&name), rfc2253(&name), holder(&name))
    }

    fn one(oid: u8, value: &str) -> Vec<Vec<u8>> {
        vec![attribute(&[0x55, 4, oid], UTF8, value.as_bytes())]
    }

    /// The subject from the signature test of eKarta. The person is fictional.
    #[test]
    fn name_of_a_card_holder() {
        let der = name(&[
            one(6, "RS"),
            one(10, "MUP Test"),
            one(42, "PETAR"),
            one(4, "PETROVIĆ"),
            one(5, "PNORS-0101990710000"),
            one(3, "PETAR PETROVIĆ 0101990710000"),
        ]);
        let (java, rfc2253, holder) = texts(&der);
        assert!(
            java == "CN=PETAR PETROVIĆ 0101990710000, SERIALNUMBER=PNORS-0101990710000, \
                     SURNAME=PETROVIĆ, GIVENNAME=PETAR, O=MUP Test, C=RS"
        );
        assert!(rfc2253.starts_with("CN=PETAR PETROVIĆ 0101990710000,2.5.4.5=#0c13504e"));
        assert!(rfc2253.ends_with(",O=MUP Test,C=RS"));
        assert!(holder == "PETAR PETROVIĆ");
    }

    #[test]
    fn holder_name_from_the_common_name_has_no_numbers() {
        let der = name(&[one(3, "Милица Петровић 123456789-0101990715006")]);
        assert!(texts(&der).2 == "Милица Петровић");
    }

    #[test]
    fn special_characters_are_quoted_and_escaped() {
        for (value, java, rfc2253) in [
            ("a,b", r#"CN="a,b""#, r"CN=a\,b"),
            ("a=b", r#"CN="a=b""#, "CN=a=b"),
            (r#"a"b\c"#, r#"CN="a\"b\\c""#, r#"CN=a\"b\\c"#),
            (" a ", r#"CN=" a ""#, r"CN=\ a\ "),
            ("#a#", r##"CN="#a#""##, r"CN=\#a#"),
            ("a  b", r#"CN="a  b""#, "CN=a  b"),
            ("a+<b>;", r#"CN="a+<b>;""#, r"CN=a\+\<b\>\;"),
            (
                "Đorđe Šćepanović",
                "CN=Đorđe Šćepanović",
                "CN=Đorđe Šćepanović",
            ),
        ] {
            let texts = texts(&name(&[one(3, value)]));
            assert_eq!((texts.0.as_str(), texts.1.as_str()), (java, rfc2253));
        }
    }

    #[test]
    fn several_attributes_in_one_part_and_unknown_types() {
        // organizationIdentifier, 2.5.4.97, and a BMPString.
        let der = name(&[
            vec![
                attribute(&[0x55, 4, 97], UTF8, b"VATRS-1"),
                attribute(&[0x55, 4, 11], 30, &[0x04, 0x16, 0x00, 0x41]),
            ],
            vec![attribute(&[0x55, 4, 3], 2, &[5])],
        ]);
        let (java, rfc2253, _) = texts(&der);
        assert_eq!(java, "CN=#020105, OID.2.5.4.97=VATRS-1 + OU=ЖA");
        assert_eq!(rfc2253, "CN=#020105,2.5.4.97=#0c0756415452532d31+OU=ЖA");
    }
}
