//! Short command APDUs (ISO 7816-4) and the status words that they return.

use zeroize::Zeroizing;

use crate::{Channel, Error};

pub(crate) const OK: u16 = 0x9000;
pub(crate) const FILE_NOT_FOUND: u16 = 0x6A82;

const VERIFY: u8 = 0x20;
const CHANGE_REFERENCE_DATA: u8 = 0x24;
const PIN_REFERENCE: u8 = 0x80;

/// The largest offset that `READ BINARY` can address.
const MAX_OFFSET: usize = 0xFFFF;

#[derive(Clone, Copy)]
pub(crate) struct Command<'a> {
    /// CLA, INS, P1, P2.
    pub header: [u8; 4],
    pub data: &'a [u8],
    pub le: Option<u8>,
}

impl Command<'_> {
    fn encode(&self) -> Zeroizing<Vec<u8>> {
        // The capacity is exact, so no copy of a PIN stays in freed memory.
        let mut bytes = Zeroizing::new(Vec::with_capacity(6 + self.data.len()));
        bytes.extend_from_slice(&self.header);
        if !self.data.is_empty() {
            let length = u8::try_from(self.data.len()).expect("commands are short");
            bytes.push(length);
            bytes.extend_from_slice(self.data);
        }
        bytes.extend(self.le);
        bytes
    }
}

pub(crate) struct Response {
    pub data: Vec<u8>,
    pub status: u16,
}

/// The commands of one transaction.
pub(crate) struct Session<'a> {
    channel: &'a mut dyn Channel,
}

impl<'a> Session<'a> {
    pub fn new(channel: &'a mut dyn Channel) -> Self {
        Self { channel }
    }

    /// Ends each PIN check on the card, also of other programs.
    pub fn reset(&mut self) -> Result<(), Error> {
        self.channel.reset()
    }

    fn transmit(&mut self, command: &[u8]) -> Result<Response, Error> {
        let mut data = self.channel.transmit(command)?;
        let [.., sw1, sw2] = data[..] else {
            return Err(Error::Malformed("response without status word"));
        };
        data.truncate(data.len() - 2);
        Ok(Response {
            data,
            status: u16::from_be_bytes([sw1, sw2]),
        })
    }

    /// Sends a command that has no PIN. A T=0 connection can answer `6Cxx`
    /// (send again with this Le) or `61xx` (get the rest of the response).
    pub fn exchange(&mut self, mut command: Command<'_>) -> Result<Response, Error> {
        let mut response = self.transmit(&command.encode())?;
        if let [0x6C, le] = response.status.to_be_bytes() {
            command.le = Some(le);
            response = self.transmit(&command.encode())?;
        }
        let mut data = Vec::new();
        // The limit stops a card that always has more data.
        for _ in 0..256 {
            data.append(&mut response.data);
            let [0x61, le] = response.status.to_be_bytes() else {
                response.data = data;
                return Ok(response);
            };
            let get_response = Command {
                header: [0x00, 0xC0, 0x00, 0x00],
                data: &[],
                le: Some(le),
            };
            response = self.transmit(&get_response.encode())?;
        }
        Err(Error::Malformed("endless response"))
    }

    /// Sends a command that contains a PIN. It goes to the card exactly one
    /// time, whatever the answer is.
    fn send_pin(&mut self, instruction: u8, data: &[u8]) -> Result<u16, Error> {
        let command = Command {
            header: [0x00, instruction, 0x00, PIN_REFERENCE],
            data,
            le: None,
        };
        Ok(self.transmit(&command.encode())?.status)
    }

    #[allow(
        clippy::trivially_copy_pass_by_ref,
        reason = "a copy of the PIN would not be erased"
    )]
    pub fn verify_pin(&mut self, pin: &[u8; 8]) -> Result<u16, Error> {
        self.send_pin(VERIFY, pin)
    }

    pub fn change_pin(&mut self, old_and_new: &[u8; 16]) -> Result<u16, Error> {
        self.send_pin(CHANGE_REFERENCE_DATA, old_and_new)
    }

    /// `VERIFY` without data asks for the state of the PIN and uses no attempt.
    pub fn pin_state(&mut self) -> Result<u16, Error> {
        let command = Command {
            header: [0x00, VERIFY, 0x00, PIN_REFERENCE],
            data: &[],
            le: None,
        };
        Ok(self.exchange(command)?.status)
    }

    pub fn select_application(&mut self, aid: &[u8]) -> Result<u16, Error> {
        let command = Command {
            header: [0x00, 0xA4, 0x04, 0x00],
            data: aid,
            le: None,
        };
        Ok(self.exchange(command)?.status)
    }

    /// Selects a file of the current application by its identifier.
    pub fn select_file(&mut self, file: [u8; 2], le: Option<u8>) -> Result<Response, Error> {
        self.exchange(Command {
            header: [0x00, 0xA4, 0x00, 0x00],
            data: &file,
            le,
        })
    }

    /// Selects a data file of a document application by its path.
    pub fn select_path(&mut self, file: [u8; 2]) -> Result<Response, Error> {
        self.exchange(Command {
            header: [0x00, 0xA4, 0x08, 0x00],
            data: &file,
            le: Some(4),
        })
    }

    /// Reads `length` bytes of the selected file.
    pub fn read(&mut self, offset: usize, length: usize) -> Result<Vec<u8>, Error> {
        let end = offset + length;
        if end > MAX_OFFSET {
            return Err(Error::Malformed("file is too large"));
        }
        let mut content = Vec::with_capacity(length);
        while content.len() < length {
            let position = offset + content.len();
            let wanted = (end - position).min(0xFF);
            let [.., p1, p2] = position.to_be_bytes();
            let response = self.exchange(Command {
                header: [0x00, 0xB0, p1, p2],
                data: &[],
                le: u8::try_from(wanted).ok(),
            })?;
            if response.status != OK {
                return Err(Error::Status {
                    command: "read binary",
                    status: response.status,
                });
            }
            if response.data.is_empty() || response.data.len() > wanted {
                return Err(Error::Malformed("file is shorter than its length"));
            }
            content.extend_from_slice(&response.data);
        }
        Ok(content)
    }
}
