//! Protocol of the Serbian eID card: data, certificates, PIN and signature.
//!
//! The crate has no user interface and no network code. All card code works on
//! the [`Transport`] trait, so it also runs with a simulated card.

mod apdu;
mod card;
mod certificate;
mod data;
mod error;
mod key_map;
mod monitor;
mod pcsc_transport;
mod pin;
mod tlv;
mod transport;

pub use card::Card;
pub use certificate::{Certificate, Certificates, KeyId, Role};
pub use data::{
    Address, CardDate, Document, DocumentKind, EXPIRES_SOON_DAYS, Identity, Person, Validity,
};
pub use error::Error;
pub use monitor::{Canceller, Monitor, ReaderEvent};
pub use pcsc_transport::PcscTransport;
pub use pin::{LastAttempt, Pin};
pub use time;
pub use transport::{Channel, End, Transport};
