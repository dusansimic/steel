//! The card side of the `ePorezi` signature. It runs on the worker thread.
//!
//! The worker keeps the certificates of the card that it read last, so that the
//! bridge gets them without a new card access. Only the card on the screen can
//! sign, and its [`Insertion`] goes with each step up to the PIN. The card
//! library then checks the certificate on the connection that gets the PIN,
//! because the board can learn late that the card changed.

use std::fmt;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, mpsc};

use steel_bridge::Answer;
use steel_card::{
    Card, Certificate, Channel, End, Error, KeyId, LastAttempt, Pin, Role, Transport,
};

use crate::Certificates;
use crate::bridge::PageReply;
use crate::worker::{Insertion, Screen};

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
        })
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
    certificates: Arc<[Certificate]>,
}

impl Signer {
    /// The result of the read of one card.
    pub fn remember(&mut self, insertion: Insertion, reader: String, certificates: Certificates) {
        self.read = match certificates {
            Certificates::Read { list, .. } => Some(ReadCard {
                insertion,
                reader,
                certificates: list,
            }),
            Certificates::Pending | Certificates::Unreadable => None,
        };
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
                    card.certificates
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
                let insertion = card.map_or_else(Insertion::default, |c| c.insertion);
                let attempts = card
                    .ok_or(Error::CardRemoved)
                    .and_then(|card| connect(&card.reader))
                    .and_then(|transport| Card::new(transport).attempts_left());
                let _ = events.try_send(CardEvent::Attempts(insertion, attempts));
                screen.watch(insertion, events);
            }
            Request::Sign(job) => self.sign(*job, screen, connect),
        }
    }

    /// The card that the worker read, while it is on the screen.
    fn shown(&self, screen: &impl Screen) -> Option<&ReadCard> {
        let current = screen.current();
        self.read.as_ref().filter(|card| card.insertion == current)
    }

    fn sign<T: Transport>(
        &self,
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
            if job.gate.is_stopped() {
                Err(Error::Pcsc(pcsc::Error::Cancelled))
            } else {
                Ok(())
            }
        };
        let allowed = |has_pin: bool| {
            // The card has the PIN, so the work must come to its end.
            if job.gate.is_sent() {
                return Ok(());
            }
            check()?;
            // The gate comes last: it tells a window that closes that the PIN is
            // gone.
            if !has_pin || job.gate.send() {
                Ok(())
            } else {
                Err(Error::Pcsc(pcsc::Error::Cancelled))
            }
        };
        let card = self
            .read
            .as_ref()
            .filter(|card| card.insertion == job.insertion);
        let signature = check().and_then(|()| {
            let card = card.ok_or(Error::CardRemoved)?;
            let key = card.key(&job.certificate).ok_or(Error::AnotherCard)?;
            let guarded = Guard {
                transport: connect(&card.reader)?,
                allowed: &allowed,
            };
            Card::new(guarded).sign_sha256(&job.certificate, key, &job.digest, &job.pin, job.last)
        });
        if matches!(signature, Err(Error::ResetFailed(_)))
            && let Some(card) = card
        {
            screen.hold(&card.reader, job.unreset.clone());
        }
        job.finish(signature);
    }
}

impl ReadCard {
    /// The key of the certificate, when this card has the certificate.
    fn key(&self, der: &[u8]) -> Option<KeyId> {
        self.certificates.iter().find(|c| c.der == der)?.key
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
    use std::sync::Mutex;
    use std::sync::atomic::{AtomicUsize, Ordering};

    use steel_card::DocumentKind;
    use steel_virtual_card::{PIN, Scenario, VirtualCard};

    use super::*;

    const READER: &str = "A";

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
    }

    impl Screen for Shown {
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
        let list: Arc<[Certificate]> = Card::new(&mut card).certificates().unwrap().list.into();
        let certificate = list
            .iter()
            .find(|c| c.role == Role::Signature)
            .unwrap()
            .der
            .clone();
        let mut signer = Signer::default();
        signer.remember(
            Insertion::of(1),
            READER.into(),
            Certificates::Read {
                list,
                damaged: false,
            },
        );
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

    #[test]
    fn a_failed_reset_holds_the_warning_for_the_reader() {
        /// A card that signs and then does not reset.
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
