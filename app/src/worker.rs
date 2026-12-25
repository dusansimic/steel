//! The thread that owns the card. It reads a card one time after the insertion,
//! or again when the user asks, and then releases it.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, Sender};
use std::thread;

use steel_card::{Card, Error, Monitor, PcscTransport, ReaderEvent, Transport};

use crate::{CardData, Certificates, Failure, Photo, State};

#[derive(Debug)]
pub enum Message {
    Reader(ReaderEvent),
    /// Read the card again. Only after an action of the user.
    Retry,
}

/// The connection to a worker thread.
#[derive(Debug)]
pub struct Worker {
    messages: Sender<Message>,
    pub states: async_channel::Receiver<State>,
}

impl Worker {
    pub fn send(&self, message: Message) {
        // The thread only stops with the process.
        let _ = self.messages.send(message);
    }
}

/// A worker for the readers of the card service.
#[must_use]
pub fn pcsc() -> Worker {
    let worker = spawn(PcscTransport::connect);
    let messages = worker.messages.clone();
    thread::spawn(move || {
        let mut monitor = Monitor::new();
        while let Some(event) = monitor.next_event() {
            if messages.send(Message::Reader(event)).is_err() {
                break;
            }
        }
    });
    worker
}

/// A worker that connects to cards with `connect`.
#[must_use]
pub fn spawn<T: Transport>(
    connect: impl FnMut(&str) -> Result<T, Error> + Send + 'static,
) -> Worker {
    let (messages, inbox) = mpsc::channel();
    let (outbox, states) = async_channel::unbounded();
    thread::spawn(move || {
        run(&inbox, connect, |state| {
            let _ = outbox.send_blocking(state);
        });
    });
    Worker { messages, states }
}

fn run<T: Transport>(
    inbox: &Receiver<Message>,
    mut connect: impl FnMut(&str) -> Result<T, Error>,
    send: impl Fn(State),
) {
    // The readers with a card, the newest last. The last one is on the screen.
    let mut cards: Vec<String> = Vec::new();
    for message in inbox {
        let shown = cards.last().cloned();
        match message {
            Message::Reader(ReaderEvent::ServiceUnavailable) => {
                cards.clear();
                send(State::ServiceUnavailable);
            }
            Message::Reader(ReaderEvent::NoReader) => {
                cards.clear();
                send(State::NoReader);
            }
            Message::Reader(ReaderEvent::NoCard { reader }) => {
                cards.retain(|card| *card != reader);
                if cards.is_empty() {
                    send(State::NoCard { reader });
                }
            }
            Message::Reader(ReaderEvent::CardInserted { reader }) => {
                cards.retain(|card| *card != reader);
                cards.push(reader.clone());
                read(&reader, &mut connect, &send);
            }
            Message::Reader(ReaderEvent::CardRemoved { reader }) => {
                cards.retain(|card| *card != reader);
                if shown.as_ref() == Some(&reader) {
                    if let Some(next) = cards.last() {
                        read(next, &mut connect, &send);
                    } else {
                        send(State::NoCard { reader });
                    }
                }
            }
            Message::Retry => {
                if let Some(reader) = &shown {
                    read(reader, &mut connect, &send);
                }
            }
        }
    }
}

fn read<T: Transport>(
    reader: &str,
    connect: &mut impl FnMut(&str) -> Result<T, Error>,
    send: &impl Fn(State),
) {
    send(State::Reading);
    let mut atr = Vec::new();
    let result = connect(reader).and_then(|mut transport| {
        atr = transport.atr()?;
        read_card(Card::new(transport), send)
    });
    if let Err(error) = result {
        let state = failure(error, reader, atr);
        gtk::glib::g_message!("steel", "read failed: {}", state.name());
        send(state);
    }
}

/// Reads all data and drops the connection, so that other programs can use
/// the card.
fn read_card<T: Transport>(mut card: Card<T>, send: &impl Fn(State)) -> Result<(), Error> {
    let mut data = CardData {
        identity: Arc::new(card.read_identity()?),
        photo: Photo::Pending,
        certificates: Certificates::Pending,
    };
    send(State::Card(data.clone()));

    data.photo = match card.read_photo() {
        Ok(photo) => Photo::Image(photo.into()),
        // A damaged photo must not hide the other data.
        Err(Error::Malformed(_) | Error::Status { .. }) => Photo::Unreadable,
        Err(error) => return Err(error),
    };
    send(State::Card(data.clone()));

    data.certificates = match card.certificates() {
        // Only damaged files: there is nothing to show.
        Ok(found) if found.list.is_empty() && found.damaged => Certificates::Unreadable,
        Ok(found) => Certificates::Read {
            list: found.list.into(),
            damaged: found.damaged,
        },
        Err(Error::Malformed(_) | Error::Status { .. }) => Certificates::Unreadable,
        Err(error) => return Err(error),
    };
    send(State::Card(data));
    Ok(())
}

fn failure(error: Error, reader: &str, atr: Vec<u8>) -> State {
    match error {
        Error::CardRemoved | Error::NoCard => State::NoCard {
            reader: reader.to_owned(),
        },
        Error::ServiceUnavailable => State::ServiceUnavailable,
        Error::NoReader => State::NoReader,
        Error::CardReset | Error::AlreadyVerified | Error::Pcsc(pcsc::Error::SharingViolation) => {
            State::Failed(Failure::InUse)
        }
        // The card did not answer, so only the error can have an ATR.
        Error::NotRecognised { atr: from_error } if atr.is_empty() => {
            State::NotRecognised { atr: from_error }
        }
        Error::NotRecognised { .. } | Error::Malformed(_) | Error::Status { .. } => {
            State::NotRecognised { atr }
        }
        _ => State::Failed(Failure::Other),
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Mutex};

    use steel_card::{Channel, DocumentKind, End};
    use steel_virtual_card::{Scenario, VirtualCard};

    use super::*;

    const A: &str = "A";

    /// A connection to a card that the test keeps.
    struct Shared(Arc<Mutex<VirtualCard>>);

    impl Transport for Shared {
        fn atr(&mut self) -> Result<Vec<u8>, Error> {
            Transport::atr(&mut *self.0.lock().unwrap())
        }

        fn transaction(
            &mut self,
            end: End,
            operation: &mut dyn FnMut(&mut dyn Channel),
        ) -> Result<(), Error> {
            self.0.lock().unwrap().transaction(end, operation)
        }
    }

    fn inserted() -> Message {
        Message::Reader(ReaderEvent::CardInserted { reader: A.into() })
    }

    fn removed(reader: &str) -> Message {
        Message::Reader(ReaderEvent::CardRemoved {
            reader: reader.into(),
        })
    }

    /// Runs the worker over the messages and gives all states.
    fn states<T: Transport>(
        messages: Vec<Message>,
        connect: impl FnMut(&str) -> Result<T, Error>,
    ) -> Vec<State> {
        let (sender, inbox) = mpsc::channel();
        for message in messages {
            sender.send(message).unwrap();
        }
        drop(sender);
        let states = Mutex::new(Vec::new());
        run(&inbox, connect, |state| states.lock().unwrap().push(state));
        states.into_inner().unwrap()
    }

    fn names(states: &[State]) -> Vec<&'static str> {
        states.iter().map(State::name).collect()
    }

    fn last_card(states: &[State]) -> &CardData {
        states
            .iter()
            .rev()
            .find_map(|state| match state {
                State::Card(data) => Some(data),
                _ => None,
            })
            .expect("a card state")
    }

    fn of(scenario: Scenario) -> impl FnMut(&str) -> Result<VirtualCard, Error> {
        move |_| Ok(VirtualCard::new(DocumentKind::IdentityCard, scenario))
    }

    #[test]
    fn reads_text_then_photo_then_certificates_and_clears_on_removal() {
        let states = states(vec![inserted(), removed(A)], of(Scenario::Normal));
        assert_eq!(
            names(&states),
            ["reading", "card", "card", "card", "no card"]
        );
        let steps: Vec<_> = states
            .iter()
            .filter_map(|state| match state {
                State::Card(data) => Some((
                    matches!(data.photo, Photo::Image(_)),
                    matches!(data.certificates, Certificates::Read { .. }),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(steps, [(false, false), (true, false), (true, true)]);
    }

    #[test]
    fn sends_no_pin_and_does_not_reset_the_card() {
        let card = Arc::new(Mutex::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        )));
        states(vec![inserted()], |_| Ok(Shared(Arc::clone(&card))));
        let card = card.lock().unwrap();
        assert!(!card.received().is_empty());
        assert!(
            card.received()
                .iter()
                .all(|command| !command.carries_pin() && command.0[1] != 0x2A)
        );
        assert_eq!(card.resets(), 0);
    }

    #[test]
    fn card_without_certificates_has_an_empty_list() {
        let states = states(vec![inserted()], of(Scenario::NoCertificates));
        assert!(matches!(
            &last_card(&states).certificates,
            Certificates::Read { list, damaged: false } if list.is_empty()
        ));
    }

    #[test]
    fn unknown_and_damaged_cards_have_the_atr() {
        for scenario in [Scenario::UnknownCard, Scenario::DamagedFile] {
            let states = states(vec![inserted()], of(scenario));
            assert!(
                matches!(states.last(), Some(State::NotRecognised { atr }) if !atr.is_empty()),
                "{scenario:?}"
            );
        }
    }

    #[test]
    fn a_removal_during_the_read_gives_the_empty_state() {
        let states = states(vec![inserted()], of(Scenario::RemovedAfter(5)));
        assert_eq!(names(&states), ["reading", "no card"]);
    }

    #[test]
    fn reads_again_only_on_retry() {
        let connects = Mutex::new(0);
        let states = states(vec![inserted(), Message::Retry], |_| {
            let mut connects = connects.lock().unwrap();
            *connects += 1;
            if *connects == 1 {
                return Err(Error::Pcsc(pcsc::Error::SharingViolation));
            }
            Ok(VirtualCard::new(
                DocumentKind::IdentityCard,
                Scenario::Normal,
            ))
        });
        assert_eq!(*connects.lock().unwrap(), 2);
        assert_eq!(
            names(&states),
            ["reading", "card in use", "reading", "card", "card", "card"]
        );
    }

    #[test]
    fn retry_without_a_card_does_nothing() {
        let states = states(vec![Message::Retry], of(Scenario::Normal));
        assert!(states.is_empty());
    }

    #[test]
    fn shows_the_newest_card_and_then_the_other_one() {
        let inserted_b = Message::Reader(ReaderEvent::CardInserted { reader: "B".into() });
        let mut readers = Vec::new();
        let states = states(
            vec![inserted(), inserted_b, removed(A), removed("B")],
            |reader| {
                readers.push(reader.to_owned());
                Ok::<_, Error>(VirtualCard::new(
                    DocumentKind::IdentityCard,
                    Scenario::NoCertificates,
                ))
            },
        );
        // The removal of the hidden card A changes nothing.
        assert_eq!(readers, ["A", "B"]);
        assert_eq!(states.last().map(State::name), Some("no card"));
    }

    #[test]
    fn errors_have_their_states() {
        for (error, name) in [
            (Error::CardReset, "card in use"),
            (Error::AlreadyVerified, "card in use"),
            (Error::ServiceUnavailable, "service unavailable"),
            (Error::NoReader, "no reader"),
            (Error::NoCard, "no card"),
            (Error::Pcsc(pcsc::Error::InternalError), "read failed"),
            (Error::NotRecognised { atr: Vec::new() }, "not recognised"),
        ] {
            assert_eq!(failure(error, A, Vec::new()).name(), name);
        }
    }
}
