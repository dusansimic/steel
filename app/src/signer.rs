//! The card side of each PIN action: the `ePorezi` signature and the PIN
//! change. It runs on the worker thread.
//!
//! The worker keeps the data of the card that it read last, so that the bridge
//! gets the certificates without a new card access. Only the card on the screen
//! gets a PIN, and its [`Insertion`] goes with each step up to the PIN. The card
//! library then checks the certificate on the connection that gets the PIN,
//! because the board can learn late that the card changed.

use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};

use steel_bridge::Answer;
use steel_card::{
    Card, Certificate, Channel, End, Error, KeyId, LastAttempt, Pin, Role, Transport,
};

use crate::bridge::PageReply;
use crate::worker::{Insertion, Screen};
use crate::{CardData, Certificates};

/// A question about the cards. The answer goes back on the channel in it.
pub enum Request {
    /// The reader of the card on the screen, if it can sign.
    Terminals(mpsc::Sender<Vec<String>>),
    /// The signature certificates (DER) of the card in a reader.
    Certificates {
        reader: String,
        answer: mpsc::Sender<Option<Vec<Vec<u8>>>>,
    },
    /// Reads the attempts before the PIN dialog. `events` also reports when
    /// the card goes away.
    Attempts {
        reader: String,
        certificate: Vec<u8>,
        events: async_channel::Sender<CardEvent>,
    },
    Sign(Box<SignJob>),
    /// As [`Request::Attempts`], before the dialog of a PIN change.
    ChangeAttempts {
        insertion: Insertion,
        events: async_channel::Sender<CardEvent>,
    },
    Change(Box<ChangeJob>),
}

#[derive(Debug)]
pub enum CardEvent {
    /// With the insertion of the card that the PIN dialog is about.
    Attempts(Insertion, Result<u8, Error>),
    /// The card of the dialog left the screen: removed, or another card is
    /// there.
    Left(Error),
}

const WAITING: u8 = 0;
const STOPPED: u8 = 1;
const SENT: u8 = 2;

/// Decides between the PIN and everything that stops it: a window that closes,
/// a page that left, a removed card. Only one of the two wins.
#[derive(Debug, Clone, Default)]
pub struct PinGate(Arc<AtomicU8>);

impl PinGate {
    /// Stops the PIN. It has no effect when the PIN is on its way already.
    pub fn stop(&self) {
        self.change(STOPPED);
    }

    /// Directly before the PIN goes to the card. False when something stopped
    /// it.
    pub fn send(&self) -> bool {
        self.change(SENT) == SENT
    }

    pub fn is_stopped(&self) -> bool {
        self.0.load(Ordering::SeqCst) == STOPPED
    }

    /// An error when something stopped the PIN.
    fn running(&self) -> Result<(), Error> {
        if self.is_stopped() {
            Err(Error::Pcsc(pcsc::Error::Cancelled))
        } else {
            Ok(())
        }
    }

    /// Says if a command can go to the card. `check` can stop the work up to
    /// the PIN. The card has the PIN after it, so the work must come to its end.
    fn guard(&self, has_pin: bool, check: impl FnOnce() -> Result<(), Error>) -> Result<(), Error> {
        if self.is_sent() {
            return Ok(());
        }
        check()?;
        // The gate comes last: it tells a window that closes that the PIN is
        // gone.
        if !has_pin || self.send() {
            Ok(())
        } else {
            Err(Error::Pcsc(pcsc::Error::Cancelled))
        }
    }

    /// True when the PIN is on its way, so the card work must end with a reset.
    pub fn is_sent(&self) -> bool {
        self.0.load(Ordering::SeqCst) == SENT
    }

    /// The first change wins. Returns the state after the call.
    fn change(&self, to: u8) -> u8 {
        self.0
            .compare_exchange(WAITING, to, Ordering::SeqCst, Ordering::SeqCst)
            .map_or_else(|now| now, |_| to)
    }
}

/// One signature with the PIN that the user typed.
pub struct SignJob {
    /// The card that the dialog was opened for. No other card gets the PIN.
    pub insertion: Insertion,
    /// The certificate (DER) whose key signs.
    pub certificate: Vec<u8>,
    pub digest: [u8; 32],
    pub pin: Pin,
    pub last: LastAttempt,
    pub reply: Box<dyn PageReply>,
    pub gate: PinGate,
    pub done: async_channel::Sender<Outcome>,
    /// Kept while a card that did not reset is in its reader.
    pub unreset: async_channel::Sender<()>,
}

/// The data is personal and the PIN is secret.
impl fmt::Debug for SignJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("SignJob")
    }
}

impl SignJob {
    /// Ends the job without the card.
    pub fn refuse(self, error: Error) {
        self.finish(Err(error));
    }

    /// Sends the answer to the page and the outcome to the window.
    fn finish(self, signature: Result<Vec<u8>, Error>) {
        let delivered = !self.reply.is_cancelled();
        let (answer, result) = match signature {
            Ok(signature) => (Answer::Signed(signature), Ok(())),
            Err(error) => (Answer::Failed, Err(error)),
        };
        if let Err(error) = &result {
            gtk::glib::g_message!("steel", "signature failed: {error}");
        }
        self.reply.send(answer);
        let _ = self.done.try_send(Outcome { result, delivered });
    }
}

/// One PIN change with the PINs that the user typed.
pub struct ChangeJob {
    /// The card that the dialog was opened for. No other card gets a PIN.
    pub insertion: Insertion,
    /// A certificate (DER) of that card. The card library compares it.
    pub certificate: Vec<u8>,
    pub old: Pin,
    pub new: Pin,
    pub last: LastAttempt,
    pub gate: PinGate,
    pub done: async_channel::Sender<Result<(), Error>>,
    /// Kept while a card that did not reset is in its reader.
    pub unreset: async_channel::Sender<()>,
}

/// The PINs are secret.
impl fmt::Debug for ChangeJob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("ChangeJob")
    }
}

impl ChangeJob {
    /// Ends the job and tells the window the result.
    pub fn refuse(self, error: Error) {
        self.finish(Err(error));
    }

    fn finish(self, result: Result<(), Error>) {
        if let Err(error) = &result {
            gtk::glib::g_message!("steel", "PIN change failed: {error}");
        }
        let _ = self.done.try_send(result);
    }
}

#[derive(Debug)]
pub struct Outcome {
    pub result: Result<(), Error>,
    /// False when the page stopped to wait before the answer was there.
    pub delivered: bool,
}

/// The data of a request is personal, so `Debug` shows only its kind.
impl fmt::Debug for Request {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Terminals(_) => "Terminals",
            Self::Certificates { .. } => "Certificates",
            Self::Attempts { .. } => "Attempts",
            Self::Sign(_) => "Sign",
            Self::ChangeAttempts { .. } => "ChangeAttempts",
            Self::Change(_) => "Change",
        })
    }
}

impl Request {
    /// The card of a request that carries a PIN.
    pub(crate) fn pin_insertion(&self) -> Option<Insertion> {
        match self {
            Self::Sign(job) => Some(job.insertion),
            Self::Change(job) => Some(job.insertion),
            _ => None,
        }
    }

    /// Ends a request that carries a PIN without the card.
    pub(crate) fn refuse(self, error: Error) {
        match self {
            Self::Sign(job) => job.refuse(error),
            Self::Change(job) => job.refuse(error),
            _ => {}
        }
    }
}

/// What the worker knows about the card, for the signature.
#[derive(Default)]
pub struct Signer {
    /// The card that the worker read last, when it has certificates.
    read: Option<ReadCard>,
}

struct ReadCard {
    insertion: Insertion,
    reader: String,
    data: CardData,
}

impl Signer {
    /// The result of the read of one card.
    pub fn remember(&mut self, insertion: Insertion, reader: String, data: Option<CardData>) {
        self.read = data
            .filter(|data| matches!(data.certificates, Certificates::Read { .. }))
            .map(|data| ReadCard {
                insertion,
                reader,
                data,
            });
    }

    pub fn handle<T: Transport>(
        &mut self,
        request: Request,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) {
        match request {
            Request::Terminals(answer) => {
                let readers = self
                    .shown(screen)
                    .map(|card| card.reader.clone())
                    .into_iter()
                    .collect();
                let _ = answer.send(readers);
            }
            Request::Certificates { reader, answer } => {
                let certificates = self.shown(screen).filter(|c| c.reader == reader);
                let _ = answer.send(certificates.map(|card| {
                    card.certificates()
                        .iter()
                        .filter(|c| c.role == Role::Signature && c.key.is_some())
                        .map(|c| c.der.clone())
                        .collect()
                }));
            }
            Request::Attempts {
                reader,
                certificate,
                events,
            } => {
                let card = self
                    .shown(screen)
                    .filter(|c| c.reader == reader && c.key(&certificate).is_some());
                let insertion = card.map(|c| c.insertion);
                self.report_attempts(insertion, events, screen, connect);
            }
            Request::Sign(job) => self.sign(*job, screen, connect),
            Request::ChangeAttempts { insertion, events } => {
                let card = self.shown(screen).filter(|c| c.insertion == insertion);
                let insertion = card.map(|c| c.insertion);
                self.report_attempts(insertion, events, screen, connect);
            }
            Request::Change(job) => self.change(*job, screen, connect),
        }
    }

    /// Reads the attempts before a PIN dialog. `None` when the card of the
    /// question is not there.
    fn report_attempts<T: Transport>(
        &mut self,
        insertion: Option<Insertion>,
        events: async_channel::Sender<CardEvent>,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) {
        let attempts = insertion
            .ok_or(Error::CardRemoved)
            .and_then(|insertion| self.attempts(insertion, connect));
        let insertion = insertion.unwrap_or_default();
        match &attempts {
            Ok(attempts) => self.show_attempts(insertion, Some(*attempts), screen),
            // A login of another program hides the number.
            Err(Error::AlreadyVerified) => self.show_attempts(insertion, None, screen),
            Err(_) => {}
        }
        let _ = events.try_send(CardEvent::Attempts(insertion, attempts));
        screen.watch(insertion, events);
    }

    fn attempts<T: Transport>(
        &self,
        insertion: Insertion,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) -> Result<u8, Error> {
        let card = self.card(insertion).ok_or(Error::CardRemoved)?;
        Card::new(connect(&card.reader)?).attempts_left()
    }

    /// Shows the number on the screen when it is not the same as before. `None`
    /// means that nobody knows it.
    fn show_attempts(&mut self, insertion: Insertion, attempts: Option<u8>, screen: &impl Screen) {
        if let Some(card) = &mut self.read
            && card.insertion == insertion
            && card.data.attempts != attempts
        {
            card.data.attempts = attempts;
            screen.show(insertion, &card.data);
        }
    }

    /// After a PIN action, while the card is still on the screen. The old number
    /// can be too high now. So when this fails, for example because another
    /// program has the card, only the number in the answer of the card stays.
    fn read_attempts_again<T: Transport>(
        &mut self,
        insertion: Insertion,
        answered: Option<u8>,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) {
        if screen.current() == insertion {
            let attempts = match self.attempts(insertion, connect) {
                Ok(attempts) => Some(attempts),
                Err(Error::AlreadyVerified) => None,
                Err(_) => answered,
            };
            self.show_attempts(insertion, attempts, screen);
        }
    }

    fn card(&self, insertion: Insertion) -> Option<&ReadCard> {
        self.read
            .as_ref()
            .filter(|card| card.insertion == insertion)
    }

    /// The card that the worker read, while it is on the screen.
    fn shown(&self, screen: &impl Screen) -> Option<&ReadCard> {
        self.card(screen.current())
    }

    fn sign<T: Transport>(
        &mut self,
        job: SignJob,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) {
        // The first, cheap check: what the board knows.
        let check = || {
            screen.check(job.insertion)?;
            if job.reply.is_cancelled() {
                job.gate.stop();
            }
            job.gate.running()
        };
        let allowed = |has_pin: bool| job.gate.guard(has_pin, check);
        let signature = check().and_then(|()| {
            let card = self.card(job.insertion).ok_or(Error::CardRemoved)?;
            let key = card.key(&job.certificate).ok_or(Error::AnotherCard)?;
            let guarded = Guard {
                transport: connect(&card.reader)?,
                allowed: &allowed,
            };
            Card::new(guarded).sign_sha256(&job.certificate, key, &job.digest, &job.pin, job.last)
        });
        // Before the job ends: the end drops the sender of the warning.
        let count = self.settle(&signature, job.insertion, &job.unreset, &job.gate, screen);
        let insertion = job.insertion;
        let answered = answered_attempts(&signature);
        job.finish(signature);
        if count {
            self.read_attempts_again(insertion, answered, screen, connect);
        }
    }

    /// What follows each PIN action. The number of attempts in the answer shows
    /// at once: a new read can wait for another program. A card that did not reset keeps the warning
    /// up while it is in its reader. True when the attempts can be read again:
    /// the PIN can have reached the card, and the card reset.
    fn settle<R>(
        &mut self,
        result: &Result<R, Error>,
        insertion: Insertion,
        unreset: &async_channel::Sender<()>,
        gate: &PinGate,
        screen: &impl Screen,
    ) -> bool {
        if let Some(attempts) = answered_attempts(result) {
            self.show_attempts(insertion, Some(attempts), screen);
        }
        match result {
            Err(Error::ResetFailed(_)) => {
                if let Some(card) = self.card(insertion) {
                    screen.hold(&card.reader, unreset.clone());
                }
                false
            }
            Err(Error::CardRemoved | Error::AnotherCard | Error::Pcsc(pcsc::Error::Cancelled)) => {
                false
            }
            // Without a PIN, the number on the screen is still correct.
            _ => gate.is_sent(),
        }
    }

    fn change<T: Transport>(
        &mut self,
        job: ChangeJob,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) {
        let result = self.change_on_card(&job, screen, connect);
        // Before the job ends: the end drops the sender of the warning.
        let count = self.settle(&result, job.insertion, &job.unreset, &job.gate, screen);
        let insertion = job.insertion;
        let answered = answered_attempts(&result);
        job.finish(result);
        if count {
            self.read_attempts_again(insertion, answered, screen, connect);
        }
    }

    /// The only place where a PIN change reaches the card.
    fn change_on_card<T: Transport>(
        &self,
        job: &ChangeJob,
        screen: &impl Screen,
        connect: &mut impl FnMut(&str) -> Result<T, Error>,
    ) -> Result<(), Error> {
        let check = || {
            screen.check(job.insertion)?;
            job.gate.running()
        };
        let allowed = |has_pin: bool| job.gate.guard(has_pin, check);
        check()?;
        let card = self.card(job.insertion).ok_or(Error::CardRemoved)?;
        let guarded = Guard {
            transport: connect(&card.reader)?,
            allowed: &allowed,
        };
        Card::new(guarded).change_pin(&job.certificate, &job.old, &job.new, job.last)
    }
}

/// The attempts that are left, when the answer of the card to a PIN tells them.
fn answered_attempts<R>(result: &Result<R, Error>) -> Option<u8> {
    let mut error = result.as_ref().err()?;
    if let Error::ResetFailed(cause) = error {
        error = cause.as_deref()?;
    }
    match error {
        Error::WrongPin { attempts_left } => Some(*attempts_left),
        Error::Locked => Some(0),
        Error::LastAttempt => Some(1),
        _ => None,
    }
}

impl ReadCard {
    fn certificates(&self) -> &[Certificate] {
        match &self.data.certificates {
            Certificates::Read { list, .. } => list,
            Certificates::Pending | Certificates::Unreadable => &[],
        }
    }

    /// The key of the certificate, when this card has the certificate.
    fn key(&self, der: &[u8]) -> Option<KeyId> {
        self.certificates().iter().find(|c| c.der == der)?.key
    }
}

/// A transport that stops the card work when the card left or the page does not
/// wait any more. It looks before each command up to the PIN. So the PIN does not
/// go to the card, and when another program made the transaction wait, the login
/// of that program stays.
struct Guard<'a, T> {
    transport: T,
    allowed: &'a Allowed<'a>,
}

/// Says if a command can go to the card. The argument is true for the PIN.
type Allowed<'a> = dyn Fn(bool) -> Result<(), Error> + 'a;

impl<T: Transport> Transport for Guard<'_, T> {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        self.transport.atr()
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        let allowed = self.allowed;
        self.transport.transaction(end, &mut |channel| {
            operation(&mut GuardedChannel { channel, allowed });
        })
    }
}

struct GuardedChannel<'a> {
    channel: &'a mut dyn Channel,
    allowed: &'a Allowed<'a>,
}

impl Channel for GuardedChannel<'_> {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        // `VERIFY` with data is the command with the PIN.
        let has_pin = command.get(1) == Some(&0x20) && command.len() > 5;
        (self.allowed)(has_pin)?;
        self.channel.transmit(command)
    }

    fn reset(&mut self) -> Result<(), Error> {
        (self.allowed)(false)?;
        self.channel.reset()
    }
}

#[cfg(test)]
mod tests {
    use std::cell::Cell;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use std::sync::{Arc, Mutex};

    use steel_card::DocumentKind;
    use steel_virtual_card::{PIN, Received, Scenario, VirtualCard};

    use super::*;
    use crate::Photo;

    const READER: &str = "A";
    const NEW_PIN: &str = "87654321";

    #[derive(Debug, Default)]
    struct Page {
        /// The answer of `is_cancelled` from this call on. 0 is never.
        cancelled_from: usize,
        calls: AtomicUsize,
        answers: Arc<Mutex<Vec<Answer>>>,
    }

    impl PageReply for Page {
        fn is_cancelled(&self) -> bool {
            let call = self.calls.fetch_add(1, Ordering::SeqCst) + 1;
            self.cancelled_from != 0 && call >= self.cancelled_from
        }

        fn send(self: Box<Self>, answer: Answer) {
            self.answers.lock().unwrap().push(answer);
        }
    }

    /// A screen whose card changes after some looks. 0 is never.
    #[derive(Default)]
    struct Shown {
        changes_from: usize,
        looks: AtomicUsize,
        watched: Mutex<Vec<Insertion>>,
        held: Mutex<Vec<(String, async_channel::Sender<()>)>>,
        /// The attempts of each card data that the screen got.
        counts: Mutex<Vec<Option<u8>>>,
    }

    impl Screen for Shown {
        fn show(&self, _: Insertion, data: &CardData) {
            self.counts.lock().unwrap().push(data.attempts);
        }

        fn current(&self) -> Insertion {
            let look = self.looks.fetch_add(1, Ordering::SeqCst) + 1;
            if self.changes_from != 0 && look >= self.changes_from {
                Insertion::of(2)
            } else {
                Insertion::of(1)
            }
        }

        fn check(&self, insertion: Insertion) -> Result<(), Error> {
            if self.current() == insertion {
                Ok(())
            } else {
                Err(Error::CardRemoved)
            }
        }

        fn watch(&self, insertion: Insertion, _: async_channel::Sender<CardEvent>) {
            self.watched.lock().unwrap().push(insertion);
        }

        fn hold(&self, reader: &str, unreset: async_channel::Sender<()>) {
            self.held.lock().unwrap().push((reader.to_owned(), unreset));
        }
    }

    /// A card, its certificates as the worker reads them, and a signer.
    fn read(scenario: Scenario) -> (Mutex<VirtualCard>, Signer, Vec<u8>) {
        let mut card = VirtualCard::new(DocumentKind::IdentityCard, scenario);
        let mut reader = Card::new(&mut card);
        let identity = Arc::new(reader.read_identity().unwrap());
        let list: Arc<[Certificate]> = reader.certificates().unwrap().list.into();
        let attempts = reader.attempts_left().ok();
        let certificate = list
            .iter()
            .find(|c| c.role == Role::Signature)
            .unwrap()
            .der
            .clone();
        let mut signer = Signer::default();
        let data = CardData {
            identity,
            photo: Photo::Unreadable,
            certificates: Certificates::Read {
                list,
                damaged: false,
            },
            attempts,
        };
        signer.remember(Insertion::of(1), READER.into(), Some(data));
        (Mutex::new(card), signer, certificate)
    }

    /// A connection to the card that the test keeps.
    struct Shared<'a>(&'a Mutex<VirtualCard>);

    impl Transport for Shared<'_> {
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

    /// The header of each command with a PIN that the card got.
    fn pin_headers(card: &Mutex<VirtualCard>) -> Vec<[u8; 4]> {
        let card = card.lock().unwrap();
        card.received()
            .iter()
            .filter(|c| c.carries_pin())
            .map(|c| *c.0.first_chunk().unwrap())
            .collect()
    }

    const VERIFY: [u8; 4] = [0x00, 0x20, 0x00, 0x80];
    const CHANGE: [u8; 4] = [0x00, 0x24, 0x00, 0x80];

    /// What happens to the change command.
    #[derive(Clone, Copy, PartialEq, Eq)]
    enum Lost {
        Nothing,
        /// The command does not arrive.
        Command,
        /// The card changes the PIN, but the answer does not arrive.
        Answer,
    }

    /// A connection that can break at the change command.
    struct Breaking<'a> {
        card: &'a Mutex<VirtualCard>,
        lost: Lost,
    }

    struct BreakingChannel<'a> {
        channel: &'a mut dyn Channel,
        lost: Lost,
    }

    impl Channel for BreakingChannel<'_> {
        fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
            if command.get(1) == Some(&0x24) && self.lost != Lost::Nothing {
                if self.lost == Lost::Answer {
                    self.channel.transmit(command)?;
                }
                return Err(Error::CardRemoved);
            }
            self.channel.transmit(command)
        }

        fn reset(&mut self) -> Result<(), Error> {
            self.channel.reset()
        }
    }

    impl Transport for Breaking<'_> {
        fn atr(&mut self) -> Result<Vec<u8>, Error> {
            Transport::atr(&mut *self.card.lock().unwrap())
        }

        fn transaction(
            &mut self,
            end: End,
            operation: &mut dyn FnMut(&mut dyn Channel),
        ) -> Result<(), Error> {
            let lost = self.lost;
            self.card.lock().unwrap().transaction(end, &mut |channel| {
                operation(&mut BreakingChannel { channel, lost });
            })
        }
    }

    /// The job of a change for the card of insertion 1, and its result.
    fn change_job(
        certificate: Vec<u8>,
        old: &str,
        last: LastAttempt,
    ) -> (ChangeJob, async_channel::Receiver<Result<(), Error>>) {
        let (done, result) = async_channel::unbounded();
        let job = ChangeJob {
            insertion: Insertion::of(1),
            certificate,
            old: Pin::new(old).unwrap(),
            new: Pin::new(NEW_PIN).unwrap(),
            last,
            gate: PinGate::default(),
            done,
            unreset: async_channel::bounded(1).0,
        };
        (job, result)
    }

    /// The certificate that the signer read for the card on the screen.
    fn seen(signer: &Signer) -> Vec<u8> {
        signer.card(Insertion::of(1)).unwrap().certificates()[0]
            .der
            .clone()
    }

    /// Changes the PIN as the window asks for it.
    fn change(
        card: &Mutex<VirtualCard>,
        signer: &mut Signer,
        old: &str,
        last: LastAttempt,
        screen: &Shown,
        broken: Lost,
    ) -> Result<(), Error> {
        let (job, result) = change_job(seen(signer), old, last);
        signer.handle(Request::Change(Box::new(job)), screen, &mut |_| {
            Ok(Breaking { card, lost: broken })
        });
        result.try_recv().unwrap()
    }

    /// True when the card accepts this PIN.
    fn accepts(card: &Mutex<VirtualCard>, pin: &str) -> bool {
        let mut card = card.lock().unwrap();
        let checked =
            Card::new(&mut *card).verify_pin(&Pin::new(pin).unwrap(), LastAttempt::Refuse);
        checked.is_ok()
    }

    #[test]
    fn a_change_sends_each_pin_command_one_time() {
        let (card, mut signer, _) = read(Scenario::Normal);
        let screen = Shown::default();
        change(
            &card,
            &mut signer,
            PIN,
            LastAttempt::Refuse,
            &screen,
            Lost::Nothing,
        )
        .unwrap();
        assert_eq!(pin_headers(&card), [VERIFY, CHANGE]);
        assert!(!card.lock().unwrap().is_verified(), "no reset");
        // Three attempts before and after, so the screen does not change.
        assert!(screen.counts.lock().unwrap().is_empty());
        assert!(!accepts(&card, PIN));
        assert!(accepts(&card, NEW_PIN));
    }

    #[test]
    fn a_wrong_old_pin_uses_one_attempt_and_changes_nothing() {
        let (card, mut signer, _) = read(Scenario::Normal);
        let screen = Shown::default();
        let result = change(
            &card,
            &mut signer,
            "0000",
            LastAttempt::Refuse,
            &screen,
            Lost::Nothing,
        );
        assert!(matches!(result, Err(Error::WrongPin { attempts_left: 2 })));
        assert_eq!(pin_headers(&card), [VERIFY]);
        assert_eq!(*screen.counts.lock().unwrap(), [Some(2)]);
        assert!(accepts(&card, PIN));
    }

    #[test]
    fn the_last_attempt_of_a_change_needs_a_confirmation() {
        let (card, mut signer, _) = read(Scenario::OneAttemptLeft);
        let screen = Shown::default();
        let result = change(
            &card,
            &mut signer,
            PIN,
            LastAttempt::Refuse,
            &screen,
            Lost::Nothing,
        );
        assert!(matches!(result, Err(Error::LastAttempt)));
        assert!(pin_headers(&card).is_empty());

        change(
            &card,
            &mut signer,
            PIN,
            LastAttempt::Confirmed,
            &screen,
            Lost::Nothing,
        )
        .unwrap();
        assert_eq!(pin_headers(&card), [VERIFY, CHANGE]);
        assert_eq!(*screen.counts.lock().unwrap(), [Some(3)]);
    }

    #[test]
    fn a_replacement_card_gets_no_pin_of_a_change() {
        // Before the connection and before each command up to the PIN.
        for changes_from in 1.. {
            let (card, mut signer, _) = read(Scenario::Normal);
            let screen = Shown {
                changes_from,
                ..Shown::default()
            };
            let result = change(
                &card,
                &mut signer,
                PIN,
                LastAttempt::Refuse,
                &screen,
                Lost::Nothing,
            );
            if result.is_ok() {
                assert!(changes_from > 5, "not a check for each command");
                break;
            }
            assert!(matches!(result, Err(Error::CardRemoved)));
            assert!(pin_headers(&card).is_empty(), "changed at {changes_from}");
        }
    }

    #[test]
    fn a_card_that_replaced_the_read_one_gets_no_pin_of_a_change() {
        let (_, mut signer, _) = read(Scenario::Normal);
        let (card, _, _) = read(Scenario::Normal);
        let screen = Shown::default();
        let result = change(
            &card,
            &mut signer,
            PIN,
            LastAttempt::Refuse,
            &screen,
            Lost::Nothing,
        );
        assert!(matches!(result, Err(Error::AnotherCard)));
        assert!(pin_headers(&card).is_empty());
        assert!(screen.counts.lock().unwrap().is_empty());
        assert!(accepts(&card, PIN));
    }

    #[test]
    fn a_stopped_change_keeps_the_login_of_another_program() {
        let (card, mut signer, _) = read(Scenario::Normal);
        {
            let mut card = card.lock().unwrap();
            Card::new(&mut *card).attempts_left().unwrap();
            let login = b"\x00\x20\x00\x80\x081234\0\0\0\0";
            assert_eq!(card.process(login).unwrap(), [0x90, 0x00]);
        }
        let before = pin_headers(&card).len();
        let (job, result) = change_job(seen(&signer), PIN, LastAttempt::Refuse);
        job.gate.stop();
        signer.handle(
            Request::Change(Box::new(job)),
            &Shown::default(),
            &mut |_| Ok(Shared(&card)),
        );
        assert!(matches!(
            result.try_recv(),
            Ok(Err(Error::Pcsc(pcsc::Error::Cancelled)))
        ));
        assert_eq!(pin_headers(&card).len(), before);
        assert!(card.lock().unwrap().is_verified());
    }

    /// The warning stays, and nothing asks that card about its PIN.
    #[test]
    fn a_change_without_a_reset_holds_the_warning_and_reads_no_attempts() {
        for (old, changed) in [(PIN, true), ("0000", false)] {
            let (card, mut signer, _) = read(Scenario::Normal);
            let (mut job, result) = change_job(seen(&signer), old, LastAttempt::Refuse);
            let (unreset, left) = async_channel::bounded(1);
            job.unreset = unreset;
            let screen = Shown::default();
            signer.handle(Request::Change(Box::new(job)), &screen, &mut |_| {
                Ok(NoReset(Shared(&card)))
            });
            match result.try_recv() {
                Ok(Err(Error::ResetFailed(None))) => assert!(changed),
                Ok(Err(Error::ResetFailed(Some(cause)))) => {
                    assert!(!changed);
                    assert!(matches!(*cause, Error::WrongPin { attempts_left: 2 }));
                }
                other => panic!("{other:?}"),
            }
            assert!(matches!(&screen.held.lock().unwrap()[..], [(reader, _)] if reader == READER));
            assert!(!left.is_closed());
            // The answer to the wrong PIN had the number.
            let shown: &[_] = if changed { &[] } else { &[Some(2)] };
            assert_eq!(*screen.counts.lock().unwrap(), shown);
            let card = card.lock().unwrap();
            let commands = card.received();
            let last_pin = commands.iter().rposition(Received::carries_pin).unwrap();
            assert!(commands[last_pin + 1..].iter().all(|c| c.0[1] != 0x20));
        }
    }

    /// Another program takes the card directly after the PIN.
    #[test]
    fn the_old_number_of_attempts_does_not_stay_after_a_pin() {
        for (old, shown) in [("0000", Some(2)), (PIN, None)] {
            let (card, mut signer, _) = read(Scenario::Normal);
            let (job, result) = change_job(seen(&signer), old, LastAttempt::Refuse);
            let screen = Shown::default();
            let mut connections = 0;
            signer.handle(Request::Change(Box::new(job)), &screen, &mut |_| {
                connections += 1;
                if connections == 1 {
                    Ok(Shared(&card))
                } else {
                    Err(Error::Pcsc(pcsc::Error::SharingViolation))
                }
            });
            assert_eq!(result.try_recv().unwrap().is_ok(), shown.is_none());
            assert_eq!(connections, 2);
            assert_eq!(*screen.counts.lock().unwrap(), [shown]);
        }
    }

    /// Another program has the card before the PIN. The warning must stay.
    #[test]
    fn the_number_of_attempts_stays_without_a_pin() {
        let (card, mut signer, _) = read(Scenario::OneAttemptLeft);
        let (job, result) = change_job(seen(&signer), PIN, LastAttempt::Confirmed);
        let screen = Shown::default();
        signer.handle(Request::Change(Box::new(job)), &screen, &mut |_| {
            Err::<Shared<'_>, _>(Error::Pcsc(pcsc::Error::SharingViolation))
        });
        assert!(result.try_recv().unwrap().is_err());
        assert!(pin_headers(&card).is_empty());
        assert!(screen.counts.lock().unwrap().is_empty());
    }

    #[test]
    fn a_lost_change_command_has_an_unknown_end() {
        for (lost, valid) in [(Lost::Command, PIN), (Lost::Answer, NEW_PIN)] {
            let (card, mut signer, _) = read(Scenario::Normal);
            let screen = Shown::default();
            let result = change(&card, &mut signer, PIN, LastAttempt::Refuse, &screen, lost);
            assert!(matches!(result, Err(Error::ChangeUnknown(_))));
            // The change command is not sent again.
            let expected: &[[u8; 4]] = if lost == Lost::Answer {
                &[VERIFY, CHANGE]
            } else {
                &[VERIFY]
            };
            assert_eq!(pin_headers(&card), expected);
            assert!(accepts(&card, valid));
        }
    }

    #[test]
    fn a_login_of_another_program_hides_the_attempts() {
        let (card, mut signer, _) = read(Scenario::LoginSurvivesSelection);
        card.lock()
            .unwrap()
            .transaction(End::Leave, &mut |channel| {
                let select = b"\x00\xA4\x04\x00\x0B\xA0\x00\x00\x00\x63PKCS-15";
                channel.transmit(select).unwrap();
                let verify = b"\x00\x20\x00\x80\x081234\0\0\0\0";
                channel.transmit(verify).unwrap();
            })
            .unwrap();
        let screen = Shown::default();
        let (events, inbox) = async_channel::unbounded();
        let request = Request::ChangeAttempts {
            insertion: Insertion::of(1),
            events,
        };
        signer.handle(request, &screen, &mut |_| Ok(Shared(&card)));
        assert!(matches!(
            inbox.try_recv(),
            Ok(CardEvent::Attempts(_, Err(Error::AlreadyVerified)))
        ));
        assert_eq!(*screen.counts.lock().unwrap(), [None]);
    }

    #[test]
    fn the_attempts_before_a_change_need_the_card_of_the_screen() {
        let (card, mut signer, _) = read(Scenario::Normal);
        for (insertion, found) in [(Insertion::of(1), true), (Insertion::of(2), false)] {
            let screen = Shown::default();
            let (events, inbox) = async_channel::unbounded();
            let request = Request::ChangeAttempts { insertion, events };
            signer.handle(request, &screen, &mut |_| Ok(Shared(&card)));
            let Ok(CardEvent::Attempts(_, attempts)) = inbox.try_recv() else {
                panic!("no answer");
            };
            assert_eq!(attempts.ok(), found.then_some(3));
        }
        assert!(pin_headers(&card).is_empty());
    }

    fn pins(card: &Mutex<VirtualCard>) -> usize {
        let card = card.lock().unwrap();
        card.received().iter().filter(|c| c.carries_pin()).count()
    }

    /// A job for the card of insertion 1, and what comes back from it.
    struct Job {
        sign: SignJob,
        answers: Arc<Mutex<Vec<Answer>>>,
        outcome: async_channel::Receiver<Outcome>,
        left: async_channel::Receiver<()>,
    }

    fn job(certificate: Vec<u8>, pin: &str, cancelled_from: usize) -> Job {
        let page = Page {
            cancelled_from,
            ..Page::default()
        };
        let answers = Arc::clone(&page.answers);
        let (done, outcome) = async_channel::unbounded();
        let (unreset, left) = async_channel::bounded(1);
        let sign = SignJob {
            insertion: Insertion::of(1),
            certificate,
            digest: [7; 32],
            pin: Pin::new(pin).unwrap(),
            last: LastAttempt::Refuse,
            reply: Box::new(page),
            gate: PinGate::default(),
            done,
            unreset,
        };
        Job {
            sign,
            answers,
            outcome,
            left,
        }
    }

    /// Signs with the card and returns the outcome and the answers to the page.
    fn sign(
        card: &Mutex<VirtualCard>,
        signer: &mut Signer,
        job: Job,
        screen: &Shown,
    ) -> (Outcome, Vec<Answer>) {
        signer.handle(Request::Sign(Box::new(job.sign)), screen, &mut |_| {
            Ok(Shared(card))
        });
        let answers = job.answers.lock().unwrap().clone();
        (job.outcome.try_recv().unwrap(), answers)
    }

    #[test]
    fn signs_with_one_pin_command_and_resets_the_card() {
        let (card, mut signer, certificate) = read(Scenario::Normal);
        let (outcome, answers) = sign(
            &card,
            &mut signer,
            job(certificate, PIN, 0),
            &Shown::default(),
        );
        assert!(outcome.result.is_ok() && outcome.delivered);
        assert!(matches!(&answers[..], [Answer::Signed(s)] if s.len() == 256));
        assert_eq!(pins(&card), 1);
        assert!(!card.lock().unwrap().is_verified());
    }

    #[test]
    fn a_wrong_pin_uses_one_attempt() {
        let (card, mut signer, certificate) = read(Scenario::Normal);
        let (outcome, answers) = sign(
            &card,
            &mut signer,
            job(certificate, "0000", 0),
            &Shown::default(),
        );
        assert!(matches!(
            outcome.result,
            Err(Error::WrongPin { attempts_left: 2 })
        ));
        assert_eq!(answers, [Answer::Failed]);
        assert_eq!(pins(&card), 1);
        assert_eq!(card.lock().unwrap().attempts_left(), 2);
    }

    /// The last check is directly before the PIN goes to the card.
    #[test]
    fn a_cancel_before_the_pin_command_keeps_the_pin() {
        for cancelled_from in 1.. {
            let (card, mut signer, certificate) = read(Scenario::Normal);
            let screen = Shown::default();
            let (outcome, _) = sign(
                &card,
                &mut signer,
                job(certificate, PIN, cancelled_from),
                &screen,
            );
            if outcome.result.is_ok() {
                // The PIN was on the card before the cancel.
                assert_eq!(pins(&card), 1);
                assert!(cancelled_from > 5, "not a check for each command");
                break;
            }
            assert!(!outcome.delivered);
            assert_eq!(pins(&card), 0, "cancelled from call {cancelled_from}");
        }
    }

    /// The user left the page of ePorezi and logs in with the browser.
    #[test]
    fn a_cancelled_job_keeps_the_login_of_another_program() {
        // Before the connection, and when the transaction starts.
        for cancelled_from in [1, 2] {
            let (card, mut signer, certificate) = read(Scenario::Normal);
            let login = b"\x00\x20\x00\x80\x08".iter().chain(PIN.as_bytes());
            let login: Vec<u8> = login.copied().chain([0; 4]).collect();
            {
                let mut card = card.lock().unwrap();
                Card::new(&mut *card).attempts_left().unwrap();
                assert_eq!(card.process(&login).unwrap(), [0x90, 0x00]);
            }
            let (outcome, _) = sign(
                &card,
                &mut signer,
                job(certificate, PIN, cancelled_from),
                &Shown::default(),
            );
            assert!(outcome.result.is_err());
            assert!(card.lock().unwrap().is_verified(), "call {cancelled_from}");
        }
    }

    /// The card can change at each step up to the PIN command.
    #[test]
    fn a_replacement_card_gets_no_pin() {
        for changes_from in 1.. {
            let (card, mut signer, certificate) = read(Scenario::Normal);
            let screen = Shown {
                changes_from,
                ..Shown::default()
            };
            let (outcome, answers) = sign(&card, &mut signer, job(certificate, PIN, 0), &screen);
            if outcome.result.is_ok() {
                assert!(changes_from > 5, "not a check for each command");
                break;
            }
            assert!(matches!(outcome.result, Err(Error::CardRemoved)));
            assert_eq!(answers, [Answer::Failed]);
            assert_eq!(pins(&card), 0, "changed at look {changes_from}");
        }
    }

    #[test]
    fn another_card_gets_no_pin() {
        let (card, mut signer, _) = read(Scenario::Normal);
        let (_, _, old) = read(Scenario::Normal);
        let (outcome, answers) = sign(&card, &mut signer, job(old, PIN, 0), &Shown::default());
        assert!(matches!(outcome.result, Err(Error::AnotherCard)));
        assert_eq!(answers, [Answer::Failed]);
        assert_eq!(pins(&card), 0);
    }

    /// The card changed and the board does not know it yet: the connection
    /// reaches the new card while all numbers still match.
    #[test]
    fn a_card_that_replaced_the_read_one_gets_no_pin() {
        let (_, mut signer, certificate) = read(Scenario::Normal);
        let (card, _, _) = read(Scenario::Normal);
        let job = job(certificate, PIN, 0);
        let (outcome, answers) = sign(&card, &mut signer, job, &Shown::default());
        assert!(matches!(outcome.result, Err(Error::AnotherCard)));
        assert_eq!(answers, [Answer::Failed]);
        assert_eq!(pins(&card), 0);
        assert_eq!(card.lock().unwrap().attempts_left(), 3);
    }

    #[test]
    fn a_stopped_gate_keeps_the_pin() {
        let (card, mut signer, certificate) = read(Scenario::Normal);
        let job = job(certificate, PIN, 0);
        let gate = job.sign.gate.clone();
        gate.stop();
        let (outcome, _) = sign(&card, &mut signer, job, &Shown::default());
        assert!(matches!(
            outcome.result,
            Err(Error::Pcsc(pcsc::Error::Cancelled))
        ));
        assert_eq!(pins(&card), 0);
        assert!(!gate.is_sent());
    }

    #[test]
    fn the_first_change_of_a_gate_wins() {
        let gate = PinGate::default();
        gate.stop();
        assert!(!gate.send() && !gate.is_sent());
        let gate = PinGate::default();
        assert!(gate.send());
        gate.stop();
        assert!(gate.is_sent() && gate.send());
    }

    /// A card that does its work and then does not reset.
    struct NoReset<'a>(Shared<'a>);

    impl Transport for NoReset<'_> {
        fn atr(&mut self) -> Result<Vec<u8>, Error> {
            self.0.atr()
        }

        fn transaction(
            &mut self,
            end: End,
            operation: &mut dyn FnMut(&mut dyn Channel),
        ) -> Result<(), Error> {
            self.0.transaction(End::Leave, operation)?;
            match end {
                End::Reset => Err(Error::ResetFailed(None)),
                End::Leave => Ok(()),
            }
        }
    }

    #[test]
    fn a_failed_reset_holds_the_warning_for_the_reader() {
        let (card, mut signer, certificate) = read(Scenario::Normal);
        let job = job(certificate, PIN, 0);
        let screen = Shown::default();
        signer.handle(Request::Sign(Box::new(job.sign)), &screen, &mut |_| {
            Ok(NoReset(Shared(&card)))
        });
        let outcome = job.outcome.try_recv().unwrap();
        assert!(matches!(outcome.result, Err(Error::ResetFailed(None))));
        assert_eq!(*job.answers.lock().unwrap(), [Answer::Failed]);
        assert!(matches!(&screen.held.lock().unwrap()[..], [(reader, _)] if reader == READER));
        assert!(!job.left.is_closed());
    }

    #[test]
    fn the_attempts_query_tells_the_insertion_and_watches_it() {
        let (card, mut signer, certificate) = read(Scenario::Normal);
        let screen = Shown::default();
        let (events, inbox) = async_channel::unbounded();
        let request = Request::Attempts {
            reader: READER.into(),
            certificate,
            events,
        };
        let connects = Cell::new(0);
        signer.handle(request, &screen, &mut |_| {
            connects.set(connects.get() + 1);
            Ok(Shared(&card))
        });
        assert!(matches!(
            inbox.try_recv(),
            Ok(CardEvent::Attempts(insertion, Ok(3))) if insertion == Insertion::of(1)
        ));
        assert_eq!(*screen.watched.lock().unwrap(), [Insertion::of(1)]);
        assert_eq!((connects.get(), pins(&card)), (1, 0));
    }

    #[test]
    fn debug_output_has_no_pin_and_no_data() {
        let job = job(vec![0x30], PIN, 0).sign;
        assert_eq!(format!("{job:?}"), "SignJob");
        assert_eq!(format!("{:?}", Request::Sign(Box::new(job))), "Sign");
        let (job, _result) = change_job(vec![0x30], PIN, LastAttempt::Refuse);
        assert_eq!(format!("{job:?}"), "ChangeJob");
        assert_eq!(format!("{:?}", Request::Change(Box::new(job))), "Change");
    }

    #[test]
    fn terminals_and_certificates_need_no_card_access() {
        let (_, mut signer, certificate) = read(Scenario::Normal);
        let mut connect = |_: &str| -> Result<VirtualCard, Error> { panic!("card access") };
        let mut ask = |screen: &Shown| {
            let (answer, terminals) = mpsc::channel();
            signer.handle(Request::Terminals(answer), screen, &mut connect);
            let (answer, certificates) = mpsc::channel();
            let request = Request::Certificates {
                reader: READER.into(),
                answer,
            };
            signer.handle(request, screen, &mut connect);
            (terminals.recv().unwrap(), certificates.recv().unwrap())
        };
        let (terminals, certificates) = ask(&Shown::default());
        assert_eq!(terminals, [READER]);
        assert!(certificates == Some(vec![certificate]));
        // Another card is on the screen now and nobody read it.
        let (terminals, certificates) = ask(&Shown {
            changes_from: 1,
            ..Shown::default()
        });
        assert!(terminals.is_empty() && certificates.is_none());
    }
}
