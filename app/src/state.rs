//! What the window shows.

use std::fmt;
use std::sync::Arc;

use steel_card::{Certificate, Identity};

use crate::photo::Portrait;

#[derive(Clone)]
pub enum State {
    /// Before the first answer of the card service.
    Starting,
    ServiceUnavailable,
    NoReader,
    NoCard {
        reader: String,
    },
    Reading,
    /// There is a card that Steel reads only when the user asks: the card on
    /// the screen left and this one stays in another reader.
    CardWaiting {
        reader: String,
    },
    /// The data of the card. It comes in three steps: text, photo, certificates.
    Card(CardData),
    /// Also a damaged card. The ATR is empty when the card did not answer.
    NotRecognised {
        atr: Vec<u8>,
    },
    Failed(Failure),
}

impl State {
    /// For logs. It contains no data of the card.
    #[must_use]
    pub fn name(&self) -> &'static str {
        match self {
            Self::Starting => "starting",
            Self::ServiceUnavailable => "service unavailable",
            Self::NoReader => "no reader",
            Self::NoCard { .. } => "no card",
            Self::Reading => "reading",
            Self::CardWaiting { .. } => "card waiting",
            Self::Card(_) => "card",
            Self::NotRecognised { .. } => "not recognised",
            Self::Failed(Failure::InUse) => "card in use",
            Self::Failed(Failure::Other) => "read failed",
        }
    }
}

impl fmt::Debug for State {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.name())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Failure {
    /// Another program uses the card.
    InUse,
    Other,
}

#[derive(Debug, Clone)]
pub struct CardData {
    pub identity: Arc<Identity>,
    pub photo: Photo,
    pub certificates: Certificates,
    /// The PIN attempts that are left, when Steel asked the card and the card
    /// told them.
    pub attempts: Option<u8>,
}

#[derive(Debug, Clone)]
pub enum Photo {
    Pending,
    Image(Arc<Portrait>),
    Unreadable,
}

#[derive(Debug, Clone)]
pub enum Certificates {
    Pending,
    Read {
        list: Arc<[Certificate]>,
        /// The card has a certificate that could not be read.
        damaged: bool,
    },
    Unreadable,
}
