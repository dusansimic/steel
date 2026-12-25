//! Command bytes for the tests.

use steel_virtual_card::Received;

/// Bytes from hexadecimal text. Spaces are ignored.
pub fn bytes(text: &str) -> Vec<u8> {
    let digits: Vec<u8> = text
        .chars()
        .filter_map(|c| c.to_digit(16))
        .map(|d| u8::try_from(d).unwrap())
        .collect();
    digits
        .chunks(2)
        .map(|pair| pair[0] << 4 | pair[1])
        .collect()
}

pub fn commands(texts: &[&str]) -> Vec<Received> {
    texts.iter().map(|text| Received(bytes(text))).collect()
}
