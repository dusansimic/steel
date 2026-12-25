//! The commands that a test expects in the record of the card.

use steel_virtual_card::Received;

use crate::common::bytes;

pub fn commands(texts: &[&str]) -> Vec<Received> {
    texts.iter().map(|text| Received(bytes(text))).collect()
}
