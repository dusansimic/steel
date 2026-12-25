//! A simulated Serbian eID card at the level of command APDUs, for tests and
//! demo mode. All persons are fictional. The keys and certificates are made
//! when the card is made.
//!
//! It only does what the reference projects show about the real card: short
//! commands, the file layout and the PIN counter.

mod files;
mod keys;
pub mod vpcd;

use std::collections::HashMap;
use std::fmt::{self, Write as _};

use steel_card::{Channel, DocumentKind, End, Error, Transport};
use zeroize::{Zeroize, Zeroizing};

use crate::keys::{Authority, Key};

/// The PIN of a new virtual card.
pub const PIN: &str = "1234";

const MAX_ATTEMPTS: u8 = 3;
const CRYPTO_AID: &[u8] = b"\xA0\x00\x00\x00\x63PKCS-15";
/// An application that no document reader knows.
const OTHER_AID: &[u8] = b"\xA0\x00\x00\x00\x00OTHER";

/// The ATR of an ID card from 2023.
const ATR: &[u8] = b"\x3B\x9E\x96\x80\x31\xFE\x45SCE 8.0-C1V0\r\n\x6F";
const UNKNOWN_ATR: &[u8] = &[0x3B, 0x80, 0x80, 0x01, 0x01];

const OK: u16 = 0x9000;
const WRONG_LENGTH: u16 = 0x6700;
const NOT_VERIFIED: u16 = 0x6982;
const LOCKED: u16 = 0x6983;
const NO_KEY: u16 = 0x6985;
const NO_FILE_SELECTED: u16 = 0x6986;
const NOT_FOUND: u16 = 0x6A82;
const NO_REFERENCE: u16 = 0x6A88;
const WRONG_PARAMETERS: u16 = 0x6A86;
const WRONG_OFFSET: u16 = 0x6B00;
const UNKNOWN_INSTRUCTION: u16 = 0x6D00;
const UNKNOWN_CLASS: u16 = 0x6E00;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scenario {
    Normal,
    NoCertificates,
    OneAttemptLeft,
    Locked,
    /// A normal card with an ATR that no list contains.
    UnknownAtr,
    /// A card without any document application.
    UnknownCard,
    /// The file with the personal data has a damaged record.
    DamagedFile,
    /// The card leaves the reader after this number of commands.
    RemovedAfter(u32),
    ExpiredDocument,
    CertificateExpiresSoon,
    /// The PIN check stays active when a program selects an application again.
    /// Only a reset ends it.
    LoginSurvivesSelection,
}

/// A command that the card received. It can contain a test PIN, so `Debug`
/// shows only the header and the bytes are erased on drop.
#[derive(Clone, PartialEq, Eq)]
pub struct Received(pub Vec<u8>);

impl Drop for Received {
    fn drop(&mut self) {
        self.0.zeroize();
    }
}

impl Received {
    /// `VERIFY` or `CHANGE REFERENCE DATA` with data.
    #[must_use]
    pub fn carries_pin(&self) -> bool {
        matches!(self.0.get(1), Some(0x20 | 0x24)) && self.0.len() > 5
    }
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().fold(String::new(), |mut text, byte| {
        let _ = write!(text, "{byte:02X}");
        text
    })
}

impl fmt::Debug for Received {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let header = &self.0[..self.0.len().min(4)];
        write!(f, "{}+{}", hex(header), self.0.len() - header.len())
    }
}

/// What the card does with the data of a signature command.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Algorithm {
    /// The data is a padded block of the size of the key.
    Raw,
    /// The data is a `DigestInfo` value and the card pads it.
    Pkcs1,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Application {
    Document,
    Crypto,
}

/// The parts of a short command APDU.
struct Command<'a> {
    cla: u8,
    ins: u8,
    p1: u8,
    p2: u8,
    data: &'a [u8],
    le: Option<usize>,
}

impl<'a> Command<'a> {
    /// `None` for a wrong length. The card has no extended length.
    fn parse(bytes: &'a [u8]) -> Option<Self> {
        let (&[cla, ins, p1, p2], body) = bytes.split_first_chunk()?;
        let expected = |le: u8| if le == 0 { 256 } else { usize::from(le) };
        let (data, le) = match body {
            [] => (body, None),
            [le] => (&body[..0], Some(expected(*le))),
            [0, ..] => return None,
            [length, rest @ ..] => match rest.split_at_checked(usize::from(*length))? {
                (data, []) => (data, None),
                (data, [le]) => (data, Some(expected(*le))),
                _ => return None,
            },
        };
        Some(Self {
            cla,
            ins,
            p1,
            p2,
            data,
            le,
        })
    }
}

type Answer = (Vec<u8>, u16);

fn status(status: u16) -> Answer {
    (Vec::new(), status)
}

/// One card. It implements [`Transport`], so card code can use it directly.
pub struct VirtualCard {
    atr: &'static [u8],
    document_aid: &'static [u8],
    document_files: HashMap<[u8; 2], Vec<u8>>,
    crypto_files: HashMap<[u8; 2], Vec<u8>>,
    keys: Vec<Key>,
    pin: Zeroizing<[u8; 8]>,
    attempts: u8,
    // State that a reset clears.
    application: Option<Application>,
    file: Option<[u8; 2]>,
    verified: bool,
    key: Option<(usize, Algorithm)>,
    pending: Vec<u8>,
    // Test behaviour.
    scenario: Scenario,
    t0: bool,
    commands_left: Option<u32>,
    removed: bool,
    resets: u32,
    received: Vec<Received>,
}

impl fmt::Debug for VirtualCard {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("VirtualCard").finish_non_exhaustive()
    }
}

impl VirtualCard {
    /// Makes a card. Scenarios with certificates generate two RSA keys. The
    /// certificates are self-signed.
    #[must_use]
    pub fn new(kind: DocumentKind, scenario: Scenario) -> Self {
        Self::build(kind, scenario, None)
    }

    /// Makes a card with certificates from a new test certificate authority,
    /// for a server that checks them. Returns the card and the DER certificate
    /// of the authority.
    #[must_use]
    pub fn with_authority(kind: DocumentKind, scenario: Scenario) -> (Self, Vec<u8>) {
        let authority = Authority::new();
        let card = Self::build(kind, scenario, Some(&authority));
        (card, authority.certificate)
    }

    fn build(kind: DocumentKind, scenario: Scenario, authority: Option<&Authority>) -> Self {
        let keys = match scenario {
            Scenario::NoCertificates | Scenario::UnknownCard => Vec::new(),
            _ => keys::generate(scenario == Scenario::CertificateExpiresSoon, authority),
        };
        let mut pin = Zeroizing::new([0; 8]);
        pin[..PIN.len()].copy_from_slice(PIN.as_bytes());
        Self {
            atr: match scenario {
                Scenario::UnknownAtr | Scenario::UnknownCard => UNKNOWN_ATR,
                _ => ATR,
            },
            document_aid: match scenario {
                Scenario::UnknownCard => OTHER_AID,
                _ => kind.aid(),
            },
            document_files: files::document(kind, scenario),
            crypto_files: files::crypto(&keys),
            keys,
            pin,
            attempts: match scenario {
                Scenario::OneAttemptLeft => 1,
                Scenario::Locked => 0,
                _ => MAX_ATTEMPTS,
            },
            application: None,
            file: None,
            verified: false,
            key: None,
            pending: Vec::new(),
            scenario,
            t0: false,
            commands_left: match scenario {
                Scenario::RemovedAfter(commands) => Some(commands),
                _ => None,
            },
            removed: false,
            resets: 0,
            received: Vec::new(),
        }
    }

    /// Answers like a T=0 connection: `61xx` and `6Cxx`.
    #[must_use]
    pub fn with_t0(mut self) -> Self {
        self.t0 = true;
        self
    }

    #[must_use]
    pub fn atr(&self) -> &'static [u8] {
        self.atr
    }

    #[must_use]
    pub fn received(&self) -> &[Received] {
        &self.received
    }

    #[must_use]
    pub fn attempts_left(&self) -> u8 {
        self.attempts
    }

    /// The certificate (DER) of the key for signatures, when the card has one.
    #[must_use]
    pub fn signature_certificate(&self) -> Option<&[u8]> {
        self.keys.get(1).map(|key| key.certificate.as_slice())
    }

    /// True while the card accepts a signature without a new PIN.
    #[must_use]
    pub fn is_verified(&self) -> bool {
        self.verified
    }

    /// The number of resets since the card was made.
    #[must_use]
    pub fn resets(&self) -> u32 {
        self.resets
    }

    pub fn reset(&mut self) {
        self.application = None;
        self.file = None;
        self.verified = false;
        self.key = None;
        self.pending.clear();
        self.resets += 1;
    }

    /// Puts a removed card back into the reader.
    pub fn insert(&mut self) {
        self.removed = false;
        self.reset();
    }

    /// The response with the status word, or `None` when the card is not in
    /// the reader.
    pub fn process(&mut self, bytes: &[u8]) -> Option<Vec<u8>> {
        match &mut self.commands_left {
            Some(0) => {
                self.commands_left = None;
                self.removed = true;
            }
            Some(left) => *left -= 1,
            None => {}
        }
        if self.removed {
            return None;
        }
        self.received.push(Received(bytes.to_vec()));
        let (mut response, status) = match Command::parse(bytes) {
            Some(command) => self.answer(&command),
            None => status(WRONG_LENGTH),
        };
        response.extend_from_slice(&status.to_be_bytes());
        Some(response)
    }

    fn answer(&mut self, command: &Command<'_>) -> Answer {
        if (command.cla, command.ins) == (0xB0, 0x83) {
            return random(command.le);
        }
        if command.cla != 0 {
            return status(UNKNOWN_CLASS);
        }
        if command.ins == 0xC0 {
            return self.get_response(command.le.unwrap_or(256));
        }
        self.pending.clear();
        let (data, result) = match command.ins {
            0xA4 => self.select(command),
            0xB0 => self.read(command),
            0x20 => self.verify(command),
            0x24 => self.change(command),
            0x22 => self.set_key(command),
            0x2A => self.sign(command),
            _ => status(UNKNOWN_INSTRUCTION),
        };
        // A T=0 card cannot send data as the answer to a command with data.
        if self.t0 && !command.data.is_empty() && !data.is_empty() {
            self.pending = data;
            let waiting = u8::try_from(self.pending.len()).unwrap_or(0);
            return status(u16::from_be_bytes([0x61, waiting]));
        }
        (data, result)
    }

    fn get_response(&mut self, le: usize) -> Answer {
        let data: Vec<u8> = self.pending.drain(..le.min(self.pending.len())).collect();
        if self.pending.is_empty() {
            (data, OK)
        } else {
            let waiting = u8::try_from(self.pending.len()).unwrap_or(0);
            (data, u16::from_be_bytes([0x61, waiting]))
        }
    }

    fn files(&self) -> Option<&HashMap<[u8; 2], Vec<u8>>> {
        match self.application? {
            Application::Document => Some(&self.document_files),
            Application::Crypto => Some(&self.crypto_files),
        }
    }

    fn select(&mut self, command: &Command<'_>) -> Answer {
        if command.p1 == 0x04 {
            let application = if command.data == self.document_aid {
                Application::Document
            } else if command.data == CRYPTO_AID && !self.crypto_files.is_empty() {
                Application::Crypto
            } else {
                return status(NOT_FOUND);
            };
            self.application = Some(application);
            self.file = None;
            self.verified &= self.scenario == Scenario::LoginSurvivesSelection;
            self.key = None;
            return status(OK);
        }
        let found = <[u8; 2]>::try_from(command.data)
            .ok()
            .and_then(|id| Some((id, self.files()?.get(&id)?.len())));
        let Some((id, size)) = found else {
            return status(NOT_FOUND);
        };
        self.file = Some(id);
        // File size, type and state, as ISO 7816-4 control information.
        let [high, low] = u16::try_from(size).unwrap_or(u16::MAX).to_be_bytes();
        let mut information = vec![0x81, 0x02, high, low, 0x82, 0x01, 0x01, 0x8A, 0x01, 0x05];
        information.truncate(command.le.unwrap_or(0));
        (information, OK)
    }

    fn read(&mut self, command: &Command<'_>) -> Answer {
        let private_key = self.application == Some(Application::Crypto)
            && self.keys.iter().any(|key| self.file == Some(key.id));
        if private_key {
            return status(NOT_VERIFIED);
        }
        let Some(content) = self.file.and_then(|id| self.files()?.get(&id)) else {
            return status(NO_FILE_SELECTED);
        };
        let offset = usize::from(u16::from_be_bytes([command.p1, command.p2]));
        let Some(rest) = content.get(offset..).filter(|rest| !rest.is_empty()) else {
            return status(WRONG_OFFSET);
        };
        let wanted = command.le.unwrap_or(256);
        if self.t0 && wanted > rest.len() {
            let available = u8::try_from(rest.len()).unwrap_or(0);
            return status(u16::from_be_bytes([0x6C, available]));
        }
        (rest[..wanted.min(rest.len())].to_vec(), OK)
    }

    fn pin_reference(&self, command: &Command<'_>) -> bool {
        self.application == Some(Application::Crypto) && (command.p1, command.p2) == (0x00, 0x80)
    }

    fn verify(&mut self, command: &Command<'_>) -> Answer {
        if !self.pin_reference(command) {
            return status(NO_REFERENCE);
        }
        status(match command.data.len() {
            0 if self.verified => OK,
            0 => self.counter(),
            8 => self.check(command.data),
            _ => WRONG_LENGTH,
        })
    }

    fn counter(&self) -> u16 {
        match self.attempts {
            0 => LOCKED,
            attempts => 0x63C0 | u16::from(attempts),
        }
    }

    fn check(&mut self, pin: &[u8]) -> u16 {
        if self.attempts == 0 {
            return LOCKED;
        }
        self.verified = pin == self.pin.as_slice();
        if self.verified {
            self.attempts = MAX_ATTEMPTS;
            OK
        } else {
            self.attempts -= 1;
            0x63C0 | u16::from(self.attempts)
        }
    }

    fn change(&mut self, command: &Command<'_>) -> Answer {
        if !self.pin_reference(command) {
            return status(NO_REFERENCE);
        }
        let Some((old, new)) = command.data.split_first_chunk::<8>() else {
            return status(WRONG_LENGTH);
        };
        if new.len() != self.pin.len() {
            return status(WRONG_LENGTH);
        }
        // The real card refuses a change without a PIN check before it.
        if !self.verified {
            return status(NOT_VERIFIED);
        }
        let result = self.check(old);
        if result == OK {
            self.pin.copy_from_slice(new);
        }
        status(result)
    }

    fn set_key(&mut self, command: &Command<'_>) -> Answer {
        let (Some(Application::Crypto), &[0x80, 0x01, algorithm, 0x84, 0x02, k0, k1]) =
            (self.application, command.data)
        else {
            return status(NO_REFERENCE);
        };
        let algorithm = match algorithm {
            0 => Algorithm::Raw,
            2 => Algorithm::Pkcs1,
            _ => return status(NO_REFERENCE),
        };
        self.key = self
            .keys
            .iter()
            .position(|key| key.id == [k0, k1])
            .map(|index| (index, algorithm));
        status(if self.key.is_some() { OK } else { NO_REFERENCE })
    }

    fn sign(&mut self, command: &Command<'_>) -> Answer {
        if command.p1 != 0x9E {
            return status(UNKNOWN_INSTRUCTION);
        }
        if !self.verified {
            return status(NOT_VERIFIED);
        }
        let Some((index, algorithm)) = self.key else {
            return status(NO_KEY);
        };
        let Some(key) = self.keys.get(index) else {
            return status(NO_KEY);
        };
        let signature = match algorithm {
            // The first byte of the block is in P2.
            Algorithm::Raw => key.raw_rsa(&[&[command.p2], command.data].concat()),
            Algorithm::Pkcs1 if command.p2 == 0 => key.pkcs1(command.data),
            Algorithm::Pkcs1 => return status(WRONG_PARAMETERS),
        };
        match signature {
            Some(signature) => (signature, OK),
            None => status(WRONG_LENGTH),
        }
    }
}

/// The random number generator of the card.
fn random(le: Option<usize>) -> Answer {
    let Some(length) = le else {
        return status(WRONG_LENGTH);
    };
    let mut data = vec![0; length];
    getrandom::fill(&mut data).expect("the system has random numbers");
    (data, OK)
}

impl Channel for VirtualCard {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        self.process(command).ok_or(Error::CardRemoved)
    }

    fn reset(&mut self) -> Result<(), Error> {
        if self.removed {
            return Err(Error::CardRemoved);
        }
        VirtualCard::reset(self);
        Ok(())
    }
}

impl Transport for VirtualCard {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        if self.removed {
            return Err(Error::CardRemoved);
        }
        Ok(self.atr.to_vec())
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        if self.removed {
            return Err(Error::CardRemoved);
        }
        let before = (self.received.len(), self.resets);
        operation(self);
        if end == End::Reset && before != (self.received.len(), self.resets) {
            self.reset();
        }
        Ok(())
    }
}
