//! The thread that owns the card. It reads a card one time after the insertion,
//! or again when the user asks, and then releases it. It also does the card
//! work of an `ePorezi` signature.
//!
//! A read takes some seconds, and the card can leave in that time. So
//! [`Worker::send`] does not wait for the thread: it changes what is on the
//! screen at once, and it drops all results of a card that is not there.

use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread;

use steel_card::{Card, Error, Monitor, PcscTransport, ReaderEvent, Transport};

use crate::photo::Portrait;
use crate::signer::{self, CardEvent, Signer};
use crate::{CardData, Certificates, Failure, Photo, State};

/// One insertion of a card into a reader, or its return to the screen after
/// another card. An action of the user carries it, so that the action never goes
/// to a card that came later.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Insertion(u64);

#[cfg(test)]
impl Insertion {
    pub(crate) fn of(number: u64) -> Self {
        Self(number)
    }
}

/// A state and the insertion of the card that it is about.
#[derive(Debug, Clone)]
pub struct Update {
    pub insertion: Insertion,
    pub state: State,
}

#[derive(Debug)]
pub enum Message {
    Reader(ReaderEvent),
    /// Read the card. Only after an action of the user, with the insertion of
    /// the state that offered the action.
    Retry(Insertion),
    /// The `ePorezi` bridge or the PIN dialog needs the card.
    Sign(signer::Request),
}

/// One piece of card work for the thread.
#[derive(Debug)]
enum Job {
    Read {
        reader: String,
        insertion: Insertion,
    },
    Sign(signer::Request),
}

/// What is in the readers and on the screen. Each thread uses it behind a lock,
/// so no old state can follow a newer one.
#[derive(Debug)]
struct Board {
    /// The readers with a card, the newest last. The last one is on the screen.
    cards: Vec<(String, Insertion)>,
    /// The readers that had a card when the service stopped, until the service
    /// runs again and tells what is in them.
    lost: Vec<String>,
    insertions: u64,
    updates: async_channel::Sender<Update>,
    /// The PIN dialog that waits, and the card that it is about.
    watch: Option<(Insertion, async_channel::Sender<CardEvent>)>,
    /// The readers with a card that did not reset. The sender is dropped when
    /// the card leaves, and that ends the warning. A message tells that the
    /// service stopped, so nobody sees the card leave now.
    unreset: Vec<(String, async_channel::Sender<()>)>,
}

impl Board {
    /// The insertion of the card on the screen, or the default without a card.
    fn current(&self) -> Insertion {
        self.cards.last().map_or_default(|card| card.1)
    }

    fn show(&self, state: State) {
        let insertion = self.current();
        // The channel has no limit. Without a window nobody needs the state.
        let _ = self.updates.try_send(Update { insertion, state });
    }

    /// Shows `state` if the card of `insertion` is still on the screen.
    fn publish(&self, insertion: Insertion, state: State) -> bool {
        let current = insertion == self.current();
        if current {
            self.show(state);
        }
        current
    }

    /// Tells the PIN dialog when its card is not on the screen any more.
    fn watch(&mut self, insertion: Insertion, events: async_channel::Sender<CardEvent>) {
        self.watch = Some((insertion, events));
        self.check_watch();
    }

    /// Ok while the card of `insertion` is on the screen.
    fn check(&self, insertion: Insertion) -> Result<(), Error> {
        if insertion == self.current() {
            Ok(())
        } else if self.cards.iter().any(|card| card.1 == insertion) {
            Err(Error::AnotherCard)
        } else {
            Err(Error::CardRemoved)
        }
    }

    fn check_watch(&mut self) {
        if let Some((watched, events)) = self.watch.take() {
            match self.check(watched) {
                Ok(()) => self.watch = Some((watched, events)),
                Err(error) => {
                    let _ = events.try_send(CardEvent::Left(error));
                }
            }
        }
    }

    /// True while the card in `reader` did not reset.
    fn holds(&self, reader: &str) -> bool {
        self.unreset.iter().any(|(name, _)| name == reader)
    }

    fn hold(&mut self, reader: &str, unreset: async_channel::Sender<()>) {
        let lost = self.lost.iter().any(|name| name == reader);
        if lost {
            let _ = unreset.try_send(());
        }
        if lost || self.cards.iter().any(|(name, _)| name == reader) {
            self.unreset.push((reader.to_owned(), unreset));
        }
    }

    /// The card of `reader` left it, or of all readers with `None`.
    fn left(&mut self, reader: Option<&str>) {
        let stays = |name: &String| reader.is_some_and(|reader| name != reader);
        self.unreset.retain(|(name, _)| stays(name));
        self.lost.retain(stays);
    }

    /// Returns the card work to do now, if there is some.
    fn apply(&mut self, message: Message) -> Option<Job> {
        let job = match message {
            Message::Reader(ReaderEvent::ServiceUnavailable) => {
                // The card can still be in its reader, with its login.
                for (_, unreset) in &self.unreset {
                    let _ = unreset.try_send(());
                }
                self.lost = self.cards.drain(..).map(|(name, _)| name).collect();
                self.show(State::ServiceUnavailable);
                None
            }
            Message::Reader(ReaderEvent::NoReader) => {
                self.left(None);
                self.cards.clear();
                self.show(State::NoReader);
                None
            }
            Message::Reader(
                ReaderEvent::NoCard { reader } | ReaderEvent::CardRemoved { reader },
            ) => {
                self.left(Some(&reader));
                self.remove(reader);
                None
            }
            // After a stop of the service, this can be the card from before. A
            // new card comes after `CardRemoved`.
            Message::Reader(ReaderEvent::CardInserted { reader }) => {
                self.lost.retain(|name| *name != reader);
                self.cards.retain(|(name, _)| *name != reader);
                self.insertions += 1;
                self.cards.push((reader, Insertion(self.insertions)));
                self.read_shown()
            }
            Message::Retry(insertion) if insertion == self.current() => self.read_shown(),
            Message::Retry(_) => None,
            // The PIN of a card that left is dropped here.
            Message::Sign(request) => match request.pin_insertion() {
                Some(insertion) => {
                    // The user has decided, so nothing waits for the card now.
                    self.watch = None;
                    match self.check(insertion) {
                        Ok(()) => Some(Job::Sign(request)),
                        Err(error) => {
                            request.refuse(error);
                            None
                        }
                    }
                }
                None => Some(Job::Sign(request)),
            },
        };
        self.check_watch();
        job
    }

    fn remove(&mut self, reader: String) {
        let shown = self.cards.last().is_some_and(|(name, _)| *name == reader);
        self.cards.retain(|(name, _)| *name != reader);
        match self.cards.last_mut() {
            None => self.show(State::NoCard { reader }),
            // Do not read the other card: nobody inserted it now or asked for
            // it. The new number also stops an old read of this card.
            Some((other, insertion)) if shown => {
                self.insertions += 1;
                *insertion = Insertion(self.insertions);
                let reader = other.clone();
                self.show(State::CardWaiting { reader });
            }
            Some(_) => {}
        }
    }

    fn read_shown(&self) -> Option<Job> {
        let (reader, insertion) = self.cards.last()?.clone();
        self.show(State::Reading);
        Some(Job::Read { reader, insertion })
    }
}

fn lock(board: &Mutex<Board>) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the thread of the card asks the board.
pub trait Screen {
    /// The insertion of the card on the screen.
    fn current(&self) -> Insertion;

    /// Ok while the card of `insertion` is on the screen. Else the error says
    /// if the card is gone or another one is there.
    fn check(&self, insertion: Insertion) -> Result<(), Error>;

    /// Shows new data of the card of `insertion`, if it is on the screen.
    fn show(&self, insertion: Insertion, data: &CardData);

    /// Sends [`CardEvent::Left`] when the card of `insertion` leaves the
    /// screen, or at once if it is not there.
    fn watch(&self, insertion: Insertion, events: async_channel::Sender<CardEvent>);

    /// Keeps `unreset` as long as the card stays in `reader`.
    fn hold(&self, reader: &str, unreset: async_channel::Sender<()>);
}

impl Screen for Mutex<Board> {
    fn current(&self) -> Insertion {
        lock(self).current()
    }

    fn check(&self, insertion: Insertion) -> Result<(), Error> {
        lock(self).check(insertion)
    }

    fn show(&self, insertion: Insertion, data: &CardData) {
        lock(self).publish(insertion, State::Card(data.clone()));
    }

    fn watch(&self, insertion: Insertion, events: async_channel::Sender<CardEvent>) {
        lock(self).watch(insertion, events);
    }

    fn hold(&self, reader: &str, unreset: async_channel::Sender<()>) {
        lock(self).hold(reader, unreset);
    }
}

/// The connection to a worker thread.
#[derive(Debug, Clone)]
pub struct Worker {
    board: Arc<Mutex<Board>>,
    jobs: Sender<Job>,
    pub states: async_channel::Receiver<Update>,
}

impl Worker {
    /// Returns when the new state is in [`Worker::states`]. The read of a card
    /// comes later.
    pub fn send(&self, message: Message) {
        // The lock stays, so that the jobs have the order of the states.
        let mut board = lock(&self.board);
        if let Some(job) = board.apply(message) {
            // The thread only stops with the process.
            let _ = self.jobs.send(job);
        }
    }
}

/// A worker for the readers of the card service.
#[must_use]
pub fn pcsc() -> Worker {
    let worker = spawn(PcscTransport::connect);
    let events = worker.clone();
    thread::spawn(move || {
        let mut monitor = Monitor::new();
        while let Some(event) = monitor.next_event() {
            events.send(Message::Reader(event));
        }
    });
    worker
}

/// A worker that connects to cards with `connect`.
#[must_use]
pub fn spawn<T: Transport>(
    connect: impl FnMut(&str) -> Result<T, Error> + Send + 'static,
) -> Worker {
    let (jobs, queue) = mpsc::channel();
    let (updates, states) = async_channel::unbounded();
    let board = Arc::new(Mutex::new(Board {
        cards: Vec::new(),
        lost: Vec::new(),
        insertions: 0,
        updates,
        watch: None,
        unreset: Vec::new(),
    }));
    let shared = Arc::clone(&board);
    thread::spawn(move || run(&queue, connect, &shared));
    Worker {
        board,
        jobs,
        states,
    }
}

fn run<T: Transport>(
    queue: &Receiver<Job>,
    mut connect: impl FnMut(&str) -> Result<T, Error>,
    board: &Mutex<Board>,
) {
    let mut signer = Signer::default();
    for job in queue {
        match job {
            Job::Read { reader, insertion } => {
                // The card can leave before its turn.
                if board.current() != insertion {
                    continue;
                }
                let publish = |state| lock(board).publish(insertion, state);
                // A card that did not reset gets no question about its PIN.
                let count = !lock(board).holds(&reader);
                let data = read(&reader, &mut connect, &publish, count);
                signer.remember(insertion, reader, data);
            }
            Job::Sign(request) => signer.handle(request, board, &mut connect),
        }
    }
}

fn read<T: Transport>(
    reader: &str,
    connect: &mut impl FnMut(&str) -> Result<T, Error>,
    publish: &impl Fn(State) -> bool,
    count: bool,
) -> Option<CardData> {
    let mut atr = Vec::new();
    let result = connect(reader).and_then(|mut transport| {
        atr = transport.atr()?;
        read_card(Card::new(transport), publish, count)
    });
    result.unwrap_or_else(|error| {
        let state = failure(error, reader, atr);
        let name = state.name();
        if publish(state) {
            gtk::glib::g_message!("steel", "read failed: {name}");
        }
        None
    })
}

/// Reads all data and drops the connection, so that other programs can use
/// the card. `count` asks for the PIN attempts too. When `publish` says that the
/// card is not on the screen, it stops and returns `None`.
fn read_card<T: Transport>(
    mut card: Card<T>,
    publish: &impl Fn(State) -> bool,
    count: bool,
) -> Result<Option<CardData>, Error> {
    let mut data = CardData {
        identity: Arc::new(card.read_identity()?),
        photo: Photo::Pending,
        certificates: Certificates::Pending,
        attempts: None,
    };
    if !publish(State::Card(data.clone())) {
        return Ok(None);
    }

    data.photo = match card.read_photo() {
        // Decoded here, away from the thread of the interface.
        Ok(jpeg) => Portrait::decode(jpeg).map_or(Photo::Unreadable, |portrait| {
            Photo::Image(Arc::new(portrait))
        }),
        // A damaged photo must not hide the other data.
        Err(Error::Malformed(_) | Error::Status { .. }) => Photo::Unreadable,
        Err(error) => return Err(error),
    };
    if !publish(State::Card(data.clone())) {
        return Ok(None);
    }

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
    // Once, together with the certificates and without a PIN. A login in the
    // browser does not warn before the last attempt, so Steel must.
    if count && matches!(&data.certificates, Certificates::Read { list, .. } if !list.is_empty()) {
        data.attempts = match card.attempts_left() {
            Ok(attempts) => Some(attempts),
            Err(error @ (Error::CardRemoved | Error::NoCard)) => return Err(error),
            // A login of another program hides the number. No error here must
            // hide the data of the card.
            Err(_) => None,
        };
    }
    publish(State::Card(data.clone()));
    Ok(Some(data))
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
    use std::sync::mpsc::SyncSender;
    use std::sync::{Arc, Mutex};

    use steel_bridge::Answer;
    use steel_card::{Channel, DocumentKind, End, LastAttempt, Pin, Role};
    use steel_virtual_card::{PIN, Scenario, VirtualCard};

    use super::*;
    use crate::bridge::PageReply;
    use crate::signer::{PinGate, SignJob};

    const A: &str = "A";
    const B: &str = "B";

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

    /// A card whose read stops after the identity data, until the test sends
    /// the word to go on.
    struct Slow {
        card: VirtualCard,
        transactions: u32,
        blocked: Option<(SyncSender<()>, Receiver<()>)>,
        counter: Arc<Mutex<u32>>,
    }

    impl Transport for Slow {
        fn atr(&mut self) -> Result<Vec<u8>, Error> {
            Transport::atr(&mut self.card)
        }

        fn transaction(
            &mut self,
            end: End,
            operation: &mut dyn FnMut(&mut dyn Channel),
        ) -> Result<(), Error> {
            self.transactions += 1;
            *self.counter.lock().unwrap() += 1;
            // The second transaction reads the photo.
            if self.transactions == 2
                && let Some((here, go_on)) = &self.blocked
            {
                here.send(()).unwrap();
                go_on.recv().unwrap();
            }
            self.card.transaction(end, operation)
        }
    }

    /// The test side of a slow first connection.
    struct Gate {
        worker: Worker,
        blocked: Receiver<()>,
        go_on: SyncSender<()>,
        connected: Arc<Mutex<Vec<String>>>,
        /// The transactions of all connections.
        transactions: Arc<Mutex<u32>>,
    }

    fn slow() -> Gate {
        let (here, blocked) = mpsc::sync_channel(1);
        let (go_on, wait) = mpsc::sync_channel(1);
        let mut first = Some((here, wait));
        let connected = Arc::new(Mutex::new(Vec::new()));
        let transactions = Arc::new(Mutex::new(0));
        let (log, counter) = (Arc::clone(&connected), Arc::clone(&transactions));
        let worker = spawn(move |reader| {
            log.lock().unwrap().push(reader.to_owned());
            Ok(Slow {
                card: VirtualCard::new(DocumentKind::IdentityCard, Scenario::Normal),
                transactions: 0,
                blocked: first.take(),
                counter: Arc::clone(&counter),
            })
        });
        Gate {
            worker,
            blocked,
            go_on,
            connected,
            transactions,
        }
    }

    fn inserted(reader: &str) -> Message {
        Message::Reader(ReaderEvent::CardInserted {
            reader: reader.into(),
        })
    }

    fn removed(reader: &str) -> Message {
        Message::Reader(ReaderEvent::CardRemoved {
            reader: reader.into(),
        })
    }

    fn next(worker: &Worker) -> Update {
        worker.states.recv_blocking().expect("the worker runs")
    }

    /// The states until the read ends: with all data or with an error.
    fn until_read(worker: &Worker) -> Vec<Update> {
        let mut updates = Vec::new();
        loop {
            let update = next(worker);
            let done = match &update.state {
                State::Reading => false,
                State::Card(data) => !matches!(data.certificates, Certificates::Pending),
                _ => true,
            };
            updates.push(update);
            if done {
                return updates;
            }
        }
    }

    /// The states that are there now, without a wait.
    fn now(worker: &Worker) -> Vec<&'static str> {
        std::iter::from_fn(|| worker.states.try_recv().ok())
            .map(|update| update.state.name())
            .collect()
    }

    fn names(updates: &[Update]) -> Vec<&'static str> {
        updates.iter().map(|update| update.state.name()).collect()
    }

    fn last_card(updates: &[Update]) -> &CardData {
        updates
            .iter()
            .rev()
            .find_map(|update| match &update.state {
                State::Card(data) => Some(data),
                _ => None,
            })
            .expect("a card state")
    }

    fn of(scenario: Scenario) -> impl FnMut(&str) -> Result<VirtualCard, Error> + Send + 'static {
        move |_| Ok(VirtualCard::new(DocumentKind::IdentityCard, scenario))
    }

    #[test]
    fn reads_text_then_photo_then_certificates_and_clears_on_removal() {
        let worker = spawn(of(Scenario::Normal));
        worker.send(inserted(A));
        let updates = until_read(&worker);
        assert_eq!(names(&updates), ["reading", "card", "card", "card"]);
        let steps: Vec<_> = updates
            .iter()
            .filter_map(|update| match &update.state {
                State::Card(data) => Some((
                    matches!(data.photo, Photo::Image(_)),
                    matches!(data.certificates, Certificates::Read { .. }),
                )),
                _ => None,
            })
            .collect();
        assert_eq!(steps, [(false, false), (true, false), (true, true)]);
        worker.send(removed(A));
        assert_eq!(now(&worker), ["no card"]);
    }

    #[test]
    fn sends_no_pin_and_does_not_reset_the_card() {
        let card = Arc::new(Mutex::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        )));
        let shared = Arc::clone(&card);
        let worker = spawn(move |_| Ok(Shared(Arc::clone(&shared))));
        worker.send(inserted(A));
        until_read(&worker);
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
        let worker = spawn(of(Scenario::NoCertificates));
        worker.send(inserted(A));
        assert!(matches!(
            &last_card(&until_read(&worker)).certificates,
            Certificates::Read { list, damaged: false } if list.is_empty()
        ));
    }

    #[test]
    fn unknown_and_damaged_cards_have_the_atr() {
        for scenario in [Scenario::UnknownCard, Scenario::DamagedFile] {
            let worker = spawn(of(scenario));
            worker.send(inserted(A));
            assert!(
                matches!(
                    until_read(&worker).last().map(|update| &update.state),
                    Some(State::NotRecognised { atr }) if !atr.is_empty()
                ),
                "{scenario:?}"
            );
        }
    }

    #[test]
    fn a_removal_that_the_read_finds_gives_the_empty_state() {
        let worker = spawn(of(Scenario::RemovedAfter(5)));
        worker.send(inserted(A));
        assert_eq!(names(&until_read(&worker)), ["reading", "no card"]);
    }

    #[test]
    fn a_removal_during_the_read_clears_at_once_and_drops_the_results() {
        let gate = slow();
        gate.worker.send(inserted(A));
        assert_eq!(next(&gate.worker).state.name(), "reading");
        let first = next(&gate.worker);
        assert_eq!(first.state.name(), "card");
        gate.blocked.recv().unwrap();

        // The read still waits for the card here.
        gate.worker.send(removed(A));
        assert_eq!(now(&gate.worker), ["no card"]);
        // The user can ask before the window shows the removal.
        gate.worker.send(Message::Retry(first.insertion));
        assert!(now(&gate.worker).is_empty());

        gate.go_on.send(()).unwrap();
        gate.worker.send(inserted(B));
        let updates = until_read(&gate.worker);
        // Nothing of card A comes after its removal.
        assert_eq!(names(&updates), ["reading", "card", "card", "card"]);
        assert!(updates.iter().all(|u| u.insertion != first.insertion));
        assert_eq!(*gate.connected.lock().unwrap(), [A, B]);
        // Identity and photo of A, not its certificates. Then all of B:
        // identity, photo, certificates and attempts.
        assert_eq!(*gate.transactions.lock().unwrap(), 6);
    }

    #[test]
    fn a_retry_does_not_read_a_replacement_card() {
        let gate = slow();
        gate.worker.send(inserted(A));
        let first = next(&gate.worker).insertion;
        gate.blocked.recv().unwrap();
        // The retry waits behind the read of the first card.
        gate.worker.send(Message::Retry(first));
        gate.worker.send(removed(A));
        gate.worker.send(inserted(A));
        now(&gate.worker);
        gate.go_on.send(()).unwrap();
        let updates = until_read(&gate.worker);
        assert!(updates.iter().all(|u| u.insertion != first));
        // The first card and the replacement, one time each.
        gate.worker.send(inserted(B));
        until_read(&gate.worker);
        assert_eq!(*gate.connected.lock().unwrap(), [A, A, B]);
    }

    /// The answers to a page that waits.
    struct Page(Sender<Answer>);

    impl PageReply for Page {
        fn is_cancelled(&self) -> bool {
            false
        }

        fn send(self: Box<Self>, answer: Answer) {
            self.0.send(answer).unwrap();
        }
    }

    #[test]
    fn a_replacement_card_gets_no_pin_of_the_old_dialog() {
        let card = Arc::new(Mutex::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        )));
        let shared = Arc::clone(&card);
        let worker = spawn(move |_| Ok(Shared(Arc::clone(&shared))));
        worker.send(inserted(A));
        let certificates = last_card(&until_read(&worker)).certificates.clone();
        let Certificates::Read { list, .. } = certificates else {
            panic!("no certificates");
        };
        let certificate = list
            .iter()
            .find(|c| c.role == Role::Signature)
            .expect("a signature certificate")
            .der
            .clone();

        // The dialog opens for this card.
        let (events, dialog) = async_channel::unbounded();
        worker.send(Message::Sign(signer::Request::Attempts {
            reader: A.into(),
            certificate: certificate.clone(),
            events,
        }));
        let Ok(CardEvent::Attempts(insertion, Ok(3))) = dialog.recv_blocking() else {
            panic!("no attempts");
        };

        worker.send(removed(A));
        assert!(matches!(
            dialog.recv_blocking(),
            Ok(CardEvent::Left(Error::CardRemoved))
        ));
        worker.send(inserted(A));
        until_read(&worker);

        let (answer, answered) = mpsc::channel();
        let (done, outcome) = async_channel::bounded(1);
        worker.send(Message::Sign(signer::Request::Sign(Box::new(SignJob {
            insertion,
            certificate,
            digest: [7; 32],
            pin: Pin::new(PIN).unwrap(),
            last: LastAttempt::Refuse,
            reply: Box::new(Page(answer)),
            gate: PinGate::default(),
            done,
            unreset: async_channel::bounded(1).0,
        }))));
        assert_eq!(answered.recv().unwrap(), Answer::Failed);
        assert!(matches!(
            outcome.recv_blocking().unwrap().result,
            Err(Error::CardRemoved)
        ));
        let card = card.lock().unwrap();
        assert!(card.received().iter().all(|command| !command.carries_pin()));
    }

    #[test]
    fn the_board_tells_a_removed_card_from_a_hidden_one() {
        let worker = spawn(of(Scenario::NoCertificates));
        worker.send(inserted(A));
        let first = until_read(&worker)[0].insertion;
        assert!(worker.board.check(first).is_ok());
        worker.send(inserted(B));
        assert!(matches!(worker.board.check(first), Err(Error::AnotherCard)));
        worker.send(removed(A));
        assert!(matches!(worker.board.check(first), Err(Error::CardRemoved)));
    }

    #[test]
    fn a_warning_ends_when_its_card_leaves_the_reader() {
        let worker = spawn(of(Scenario::NoCertificates));
        worker.send(inserted(A));
        until_read(&worker);
        let held = |reader| {
            let (unreset, left) = async_channel::bounded::<()>(1);
            worker.board.hold(reader, unreset);
            left
        };
        // A card in another reader changes nothing.
        let left = held(A);
        worker.send(inserted(B));
        worker.send(removed(B));
        assert!(!left.is_closed());
        // The service stops and starts again, with the same card in the reader.
        worker.send(Message::Reader(ReaderEvent::ServiceUnavailable));
        assert_eq!(left.try_recv(), Ok(()));
        // The reset fails because the service stopped.
        let late = held(A);
        assert_eq!(late.try_recv(), Ok(()));
        assert!(held(B).is_closed());
        worker.send(inserted(A));
        assert!(!left.is_closed() && !late.is_closed());
        worker.send(removed(A));
        assert!(left.is_closed() && late.is_closed());
        // The reader leaves while the service does not run.
        worker.send(inserted(A));
        worker.send(Message::Reader(ReaderEvent::ServiceUnavailable));
        let left = held(A);
        worker.send(inserted(B));
        assert!(!left.is_closed());
        worker.send(removed(A));
        assert!(left.is_closed());
        // The card left before the warning.
        assert!(held(A).is_closed());
    }

    #[test]
    fn reads_again_only_on_retry() {
        let connects = Arc::new(Mutex::new(0));
        let count = Arc::clone(&connects);
        let worker = spawn(move |_| {
            let mut connects = count.lock().unwrap();
            *connects += 1;
            if *connects == 1 {
                return Err(Error::Pcsc(pcsc::Error::SharingViolation));
            }
            Ok(VirtualCard::new(
                DocumentKind::IdentityCard,
                Scenario::Normal,
            ))
        });
        worker.send(inserted(A));
        let updates = until_read(&worker);
        assert_eq!(names(&updates), ["reading", "card in use"]);
        assert_eq!(*connects.lock().unwrap(), 1);
        worker.send(Message::Retry(updates[1].insertion));
        assert_eq!(
            names(&until_read(&worker)),
            ["reading", "card", "card", "card"]
        );
        assert_eq!(*connects.lock().unwrap(), 2);
    }

    #[test]
    fn retry_without_a_card_does_nothing() {
        let worker = spawn(of(Scenario::Normal));
        worker.send(Message::Retry(Insertion::default()));
        assert!(now(&worker).is_empty());
    }

    #[test]
    fn a_card_in_another_reader_waits_for_the_user() {
        let readers = Arc::new(Mutex::new(Vec::new()));
        let log = Arc::clone(&readers);
        let worker = spawn(move |reader| {
            log.lock().unwrap().push(reader.to_owned());
            Ok::<_, Error>(VirtualCard::new(
                DocumentKind::IdentityCard,
                Scenario::NoCertificates,
            ))
        });
        worker.send(inserted(A));
        until_read(&worker);
        worker.send(inserted(B));
        let second = until_read(&worker)[0].insertion;

        worker.send(removed(B));
        let waiting = next(&worker);
        assert!(matches!(&waiting.state, State::CardWaiting { reader } if reader == A));
        assert!(now(&worker).is_empty());
        assert_eq!(*readers.lock().unwrap(), [A, B]);

        // An action from the page of card B does not read card A.
        worker.send(Message::Retry(second));
        assert!(now(&worker).is_empty());

        worker.send(Message::Retry(waiting.insertion));
        assert_eq!(
            names(&until_read(&worker)),
            ["reading", "card", "card", "card"]
        );
        assert_eq!(*readers.lock().unwrap(), [A, B, A]);
        worker.send(removed(A));
        assert_eq!(now(&worker), ["no card"]);
    }

    #[test]
    fn a_waiting_card_does_not_continue_an_old_read() {
        let (updates, states) = async_channel::unbounded();
        let mut board = Board {
            cards: Vec::new(),
            lost: Vec::new(),
            insertions: 0,
            updates,
            watch: None,
            unreset: Vec::new(),
        };
        board.apply(inserted(A));
        let old = board.current();
        board.apply(inserted(B));
        board.apply(removed(B));
        // The thread asks both questions: one before a read that was in the
        // queue, the other one for each result.
        assert_ne!(board.current(), old);
        assert!(!board.publish(old, State::Reading));
        let shown: Vec<_> = std::iter::from_fn(|| states.try_recv().ok())
            .map(|update| update.state.name())
            .collect();
        assert_eq!(shown, ["reading", "reading", "card waiting"]);
    }

    #[test]
    fn the_removal_of_a_hidden_card_changes_nothing() {
        let worker = spawn(of(Scenario::NoCertificates));
        worker.send(inserted(A));
        until_read(&worker);
        worker.send(inserted(B));
        until_read(&worker);
        worker.send(removed(A));
        assert!(now(&worker).is_empty());
        worker.send(removed(B));
        assert_eq!(now(&worker), ["no card"]);
    }

    #[test]
    fn a_read_gets_the_attempts_one_time_without_a_pin() {
        for (scenario, attempts) in [
            (Scenario::Normal, Some(3)),
            (Scenario::OneAttemptLeft, Some(1)),
            (Scenario::Locked, Some(0)),
            (Scenario::NoCertificates, None),
        ] {
            let card = Arc::new(Mutex::new(VirtualCard::new(
                DocumentKind::IdentityCard,
                scenario,
            )));
            let shared = Arc::clone(&card);
            let worker = spawn(move |_| Ok(Shared(Arc::clone(&shared))));
            worker.send(inserted(A));
            let updates = until_read(&worker);
            assert_eq!(last_card(&updates).attempts, attempts, "{scenario:?}");
            let card = card.lock().unwrap();
            let asked = card
                .received()
                .iter()
                .filter(|c| c.0 == [0x00, 0x20, 0x00, 0x80]);
            assert_eq!(
                asked.count(),
                usize::from(attempts.is_some()),
                "{scenario:?}"
            );
            assert!(card.received().iter().all(|c| !c.carries_pin()));
        }
    }

    /// The card service stops and starts again, with the same card in the
    /// reader.
    #[test]
    fn a_card_that_did_not_reset_is_not_asked_for_its_attempts() {
        let card = Arc::new(Mutex::new(VirtualCard::new(
            DocumentKind::IdentityCard,
            Scenario::Normal,
        )));
        let shared = Arc::clone(&card);
        let worker = spawn(move |_| Ok(Shared(Arc::clone(&shared))));
        worker.send(inserted(A));
        until_read(&worker);
        let (unreset, left) = async_channel::bounded(1);
        worker.board.hold(A, unreset);
        let before = card.lock().unwrap().received().len();
        worker.send(Message::Reader(ReaderEvent::ServiceUnavailable));
        worker.send(inserted(A));
        assert_eq!(next(&worker).state.name(), "service unavailable");
        let updates = until_read(&worker);
        assert_eq!(last_card(&updates).attempts, None);
        let card = card.lock().unwrap();
        assert!(card.received()[before..].iter().all(|c| c.0[1] != 0x20));
        assert_eq!(left.try_recv(), Ok(()));
        assert!(!left.is_closed());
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
