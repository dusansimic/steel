//! `--demo`: a virtual card instead of the card service.

use std::sync::{Arc, Mutex, PoisonError};

use steel_card::{Channel, DocumentKind, End, Error, ReaderEvent, Transport};
use steel_virtual_card::{Scenario, VirtualCard};

use crate::worker::{self, Message, Worker};

pub const USAGE: &str = "\
usage: steel --demo[=SCENARIO]
scenarios: normal foreigner residence-permit no-service no-reader no-card in-use
           no-certificates unknown-card damaged-file expired-document
           certificate-expires-soon";

const READER: &str = "Steel Demo Reader";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Demo {
    Card(DocumentKind, Scenario),
    NoService,
    NoReader,
    NoCard,
    InUse,
}

impl Demo {
    fn parse(name: &str) -> Option<Self> {
        let identity_card = |scenario| Self::Card(DocumentKind::IdentityCard, scenario);
        Some(match name {
            "normal" => identity_card(Scenario::Normal),
            "foreigner" => Self::Card(DocumentKind::ForeignerIdentityCard, Scenario::Normal),
            "residence-permit" => Self::Card(DocumentKind::ResidencePermit, Scenario::Normal),
            "no-certificates" => identity_card(Scenario::NoCertificates),
            "unknown-card" => identity_card(Scenario::UnknownCard),
            "damaged-file" => identity_card(Scenario::DamagedFile),
            "expired-document" => identity_card(Scenario::ExpiredDocument),
            "certificate-expires-soon" => identity_card(Scenario::CertificateExpiresSoon),
            "no-service" => Self::NoService,
            "no-reader" => Self::NoReader,
            "no-card" => Self::NoCard,
            "in-use" => Self::InUse,
            _ => return None,
        })
    }
}

/// `None` without a `--demo` argument. Else the scenario, which is `None` for
/// a wrong name, and the other arguments.
#[must_use]
pub fn arguments(arguments: &[String]) -> Option<(Option<Demo>, Vec<String>)> {
    let demo = |argument: &&String| *argument == "--demo" || argument.starts_with("--demo=");
    let name = match arguments.iter().find(demo)?.split_once('=') {
        Some((_, name)) => name,
        None => "normal",
    };
    let rest = arguments.iter().filter(|a| !demo(a)).cloned().collect();
    Some((Demo::parse(name), rest))
}

/// A connection to the one card of the demo, so that it keeps its keys and
/// the PIN counter. The PIN is 1234.
struct Shared(Arc<Mutex<VirtualCard>>);

impl Transport for Shared {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        Transport::atr(&mut *self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        let mut card = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        card.transaction(end, operation)
    }
}

/// A worker that sees one reader, with the card of the scenario.
#[must_use]
pub fn worker(demo: Demo) -> Worker {
    let card = match demo {
        Demo::Card(kind, scenario) => Some(Arc::new(Mutex::new(VirtualCard::new(kind, scenario)))),
        _ => None,
    };
    let worker = worker::spawn(move |_| match &card {
        Some(card) => Ok(Shared(Arc::clone(card))),
        None => Err(Error::CardReset),
    });
    let reader = READER.to_owned();
    worker.send(Message::Reader(match demo {
        Demo::NoService => ReaderEvent::ServiceUnavailable,
        Demo::NoReader => ReaderEvent::NoReader,
        Demo::NoCard => ReaderEvent::NoCard { reader },
        Demo::Card(..) | Demo::InUse => ReaderEvent::CardInserted { reader },
    }));
    worker
}

#[cfg(test)]
mod tests {
    use super::*;

    fn parse(list: &[&str]) -> Option<(Option<Demo>, Vec<String>)> {
        arguments(&list.iter().map(|&a| a.to_owned()).collect::<Vec<_>>())
    }

    #[test]
    fn demo_arguments() {
        let normal = Demo::Card(DocumentKind::IdentityCard, Scenario::Normal);
        let rest = vec!["steel".to_owned()];
        assert_eq!(parse(&["steel"]), None);
        assert_eq!(
            parse(&["steel", "--demo"]),
            Some((Some(normal), rest.clone()))
        );
        assert_eq!(
            parse(&["steel", "--demo=no-card"]),
            Some((Some(Demo::NoCard), rest.clone()))
        );
        assert_eq!(parse(&["steel", "--demo=x"]), Some((None, rest)));
    }
}
