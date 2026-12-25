//! The client side of the `vpcd` virtual reader driver of vsmartcard.
//!
//! Each message has a 2 byte big-endian length. A message of one byte is a
//! control message, all others are command APDUs. The card is in the reader as
//! long as the connection is open.

use std::io::{self, ErrorKind, Read, Write};
use std::sync::{Mutex, PoisonError};

use zeroize::Zeroizing;

use crate::{Received, VirtualCard};

pub const DEFAULT_ADDRESS: &str = "127.0.0.1:35963";

const POWER_OFF: u8 = 0;
const POWER_ON: u8 = 1;
const RESET: u8 = 2;
const GET_ATR: u8 = 4;

/// Answers `vpcd` until the connection closes or the card leaves the reader.
/// `on_command` gets each command that the card received, with the status word
/// of the answer.
pub fn serve(
    mut stream: impl Read + Write,
    card: &Mutex<VirtualCard>,
    on_command: &mut dyn FnMut(&Received, u16),
) -> io::Result<()> {
    loop {
        let message = match read_message(&mut stream) {
            Ok(message) => message,
            Err(error) if error.kind() == ErrorKind::UnexpectedEof => return Ok(()),
            Err(error) => return Err(error),
        };
        let mut card = card.lock().unwrap_or_else(PoisonError::into_inner);
        let response = match message[..] {
            [GET_ATR] => Some(card.atr().to_vec()),
            [POWER_OFF | POWER_ON | RESET] => {
                card.reset();
                None
            }
            [] | [_] => None,
            _ => {
                let Some(response) = card.process(&message) else {
                    return Ok(());
                };
                if let (Some(command), Some(&status)) =
                    (card.received().last(), response.last_chunk())
                {
                    on_command(command, u16::from_be_bytes(status));
                }
                Some(response)
            }
        };
        drop(card);
        if let Some(response) = response {
            write_message(&mut stream, &response)?;
        }
    }
}

/// A message can contain a test PIN.
fn read_message(stream: &mut impl Read) -> io::Result<Zeroizing<Vec<u8>>> {
    let mut length = [0; 2];
    stream.read_exact(&mut length)?;
    let mut message = Zeroizing::new(vec![0; usize::from(u16::from_be_bytes(length))]);
    stream.read_exact(&mut message)?;
    Ok(message)
}

fn write_message(stream: &mut impl Write, message: &[u8]) -> io::Result<()> {
    let length = u16::try_from(message.len()).map_err(|_| ErrorKind::InvalidInput)?;
    // One write, so that the message goes out in one packet.
    stream.write_all(&[&length.to_be_bytes()[..], message].concat())
}
