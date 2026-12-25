//! The real path: card code, PC/SC library, `pcscd`, the `vpcd` driver and
//! the virtual card.
//!
//! The test starts and stops `pcscd` itself. It needs root, `pcscd` and the
//! `vpcd` driver of vsmartcard, so run it only in a container where no other
//! `pcscd` runs:
//!
//! ```sh
//! cargo test -p steel-virtual-card --test pcscd -- --ignored
//! ```

mod common;

use std::collections::BTreeSet;
use std::io::{self, Read, Write};
use std::net::{Shutdown, TcpStream};
use std::path::Path;
use std::process::{Child, Command};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};
use std::{env, fs, process};

use sha2::{Digest, Sha256};
use steel_card::{
    Card, DocumentKind, End, Error, LastAttempt, Monitor, PcscTransport, Pin, ReaderEvent, Role,
    Transport,
};
use steel_virtual_card::{PIN, Scenario, VirtualCard, vpcd};

use common::bytes;

/// The first of the two readers of the `vpcd` driver.
const READER: &str = "Virtual PCD 00 00";
/// Enough time for `pcscd` to see that a card went out or in.
const SETTLE: Duration = Duration::from_millis(1500);
const SELECT: &str = "00 A4 04 00 0C A0 00 00 00 63 50 4B 43 53 2D 31 35";
/// The `vpcd` driver in the development container.
const DRIVER: &str = "/usr/lib64/pcsc/drivers/serial/libifdvpcd.so";
/// Control messages of the `vpcd` protocol.
const RESET: u8 = 2;
const GET_ATR: u8 = 4;

struct Daemon(Child);

impl Daemon {
    fn start() -> Self {
        Self::with_arguments(&[])
    }

    fn with_arguments(arguments: &[&str]) -> Self {
        let child = Command::new("pcscd")
            .args(["--foreground", "--disable-polkit"])
            .args(arguments)
            .spawn()
            .expect("pcscd starts");
        Self(child)
    }
}

impl Drop for Daemon {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Inserted {
    stream: TcpStream,
    thread: JoinHandle<()>,
    /// This many of the next resets fail.
    failing_resets: Arc<AtomicU32>,
}

/// The connection of the virtual card to `vpcd`. To make a reset fail, it
/// answers with an ATR that is too long until the next reset.
struct Wire {
    stream: TcpStream,
    failing_resets: Arc<AtomicU32>,
    /// The last message, if it was a control message of one byte.
    control: Option<u8>,
    broken: bool,
}

impl Read for Wire {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let count = self.stream.read(buffer)?;
        self.control = (count == 1).then(|| buffer[0]);
        if self.control == Some(RESET) {
            let less = |left: u32| left.checked_sub(1);
            self.broken = self
                .failing_resets
                .try_update(Ordering::SeqCst, Ordering::SeqCst, less)
                .is_ok();
        }
        Ok(count)
    }
}

impl Write for Wire {
    fn write(&mut self, message: &[u8]) -> io::Result<usize> {
        if self.broken && self.control == Some(GET_ATR) {
            // PC/SC takes at most 33 bytes.
            self.stream
                .write_all(&[&[0, 40][..], &[0x3B; 40]].concat())?;
        } else {
            self.stream.write_all(message)?;
        }
        Ok(message.len())
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

fn insert(card: &Arc<Mutex<VirtualCard>>) -> Inserted {
    let start = Instant::now();
    let stream = loop {
        match TcpStream::connect(vpcd::DEFAULT_ADDRESS) {
            Ok(stream) => break stream,
            Err(error) => assert!(start.elapsed() < Duration::from_secs(10), "{error}"),
        }
        thread::sleep(Duration::from_millis(100));
    };
    let failing_resets = Arc::default();
    let served = Wire {
        stream: stream.try_clone().unwrap(),
        failing_resets: Arc::clone(&failing_resets),
        control: None,
        broken: false,
    };
    let card = Arc::clone(card);
    let thread = thread::spawn(move || {
        let _ = vpcd::serve(served, &card, &mut |_, _| {});
    });
    Inserted {
        stream,
        thread,
        failing_resets,
    }
}

fn remove(inserted: Inserted) {
    inserted.stream.shutdown(Shutdown::Both).unwrap();
    inserted.thread.join().unwrap();
}

/// Waits for this event and ignores others, for example of the second reader.
fn expect(events: &Receiver<ReaderEvent>, expected: &ReaderEvent) {
    loop {
        match events.recv_timeout(Duration::from_secs(20)) {
            Ok(event) if event == *expected => return,
            Ok(_) => {}
            Err(error) => panic!("no {expected:?}: {error}"),
        }
    }
}

#[test]
#[ignore = "needs root, pcscd and vpcd in a container: see the module documentation"]
fn through_pcscd() {
    let reader = || READER.to_owned();
    let mut monitor = Monitor::new();
    let canceller = monitor.canceller();
    let (sender, events) = mpsc::channel();
    let watcher = thread::spawn(move || {
        while let Some(event) = monitor.next_event() {
            sender.send(event).unwrap();
        }
    });

    // The service starts after the monitor.
    expect(&events, &ReaderEvent::ServiceUnavailable);
    let daemon = Daemon::start();
    expect(&events, &ReaderEvent::NoCard { reader: reader() });
    assert!(matches!(PcscTransport::connect(READER), Err(Error::NoCard)));

    let virtual_card = Arc::new(Mutex::new(VirtualCard::new(
        DocumentKind::IdentityCard,
        Scenario::LoginSurvivesSelection,
    )));
    let inserted = insert(&virtual_card);
    expect(&events, &ReaderEvent::CardInserted { reader: reader() });
    let inserted = quick_swap(&virtual_card, inserted);
    // The other monitor sees the swap too, or only its result.
    thread::sleep(Duration::from_secs(1));
    while events.try_recv().is_ok() {}

    let mut card = Card::new(PcscTransport::connect(READER).unwrap());
    let identity = card.read_identity().unwrap();
    assert!(identity.person.surname == "Петровић");
    assert!(card.read_photo().unwrap().starts_with(&[0xFF, 0xD8]));
    let certificates = card.certificates().unwrap();
    let signature_certificate = certificates
        .list
        .iter()
        .find(|c| c.role == Role::Signature)
        .unwrap();
    let certificate = &signature_certificate.der;
    let signature_key = signature_certificate.key.unwrap();
    assert_eq!(card.attempts_left().unwrap(), 3);

    let digest: [u8; 32] = Sha256::digest(b"text").into();
    let pin = |text| Pin::new(text).unwrap();
    let resets = virtual_card.lock().unwrap().resets();
    let signature = card
        .sign_sha256(
            certificate,
            signature_key,
            &digest,
            &pin(PIN),
            LastAttempt::Refuse,
        )
        .unwrap();
    assert_eq!(signature.len(), 256);
    // The same connection works after its own reset.
    assert_eq!(card.attempts_left().unwrap(), 3);
    {
        let virtual_card = virtual_card.lock().unwrap();
        assert!(virtual_card.resets() > resets, "the reset reached the card");
        assert!(!virtual_card.is_verified());
    }

    assert!(matches!(
        card.verify_pin(&pin("9999"), LastAttempt::Refuse),
        Err(Error::WrongPin { attempts_left: 2 })
    ));
    card.change_pin(certificate, &pin(PIN), &pin("5678"), LastAttempt::Refuse)
        .unwrap();
    card.verify_pin(&pin("5678"), LastAttempt::Refuse).unwrap();

    // A second connection, as another program has one.
    let mut other = Card::new(PcscTransport::connect(READER).unwrap());
    assert_eq!(other.attempts_left().unwrap(), 3);
    card.verify_pin(&pin("5678"), LastAttempt::Refuse).unwrap();
    // The reset of the first connection is an error one time for the second.
    assert!(matches!(other.attempts_left(), Err(Error::CardReset)));
    assert_eq!(other.attempts_left().unwrap(), 3);
    // A read recovers without an error.
    card.verify_pin(&pin("5678"), LastAttempt::Refuse).unwrap();
    assert!(other.read_identity().is_ok());
    drop(other);

    other_login(&mut card, &virtual_card);

    // A reset must not look like a removal of the card.
    assert!(events.try_recv().is_err());

    remove(inserted);
    expect(&events, &ReaderEvent::CardRemoved { reader: reader() });
    assert!(matches!(card.read_identity(), Err(Error::CardRemoved)));
    drop(card);

    // The service restarts.
    drop(daemon);
    expect(&events, &ReaderEvent::ServiceUnavailable);
    let daemon = Daemon::start();
    expect(&events, &ReaderEvent::NoCard { reader: reader() });

    let started = Instant::now();
    canceller.cancel();
    watcher.join().unwrap();
    assert!(started.elapsed() < Duration::from_secs(5));

    failed_resets(&virtual_card, daemon);
    idle_monitor(&virtual_card);
}

/// Another program logs in and stays logged in.
fn other_login(card: &mut Card<PcscTransport>, virtual_card: &Mutex<VirtualCard>) {
    let pin = Pin::new("5678").unwrap();
    let mut other = PcscTransport::connect(READER).unwrap();
    other
        .transaction(End::Leave, &mut |channel| {
            for command in [SELECT, "00 20 00 80 08 35 36 37 38 00 00 00 00"] {
                assert_eq!(channel.transmit(&bytes(command)).unwrap(), [0x90, 0x00]);
            }
        })
        .unwrap();
    assert!(matches!(card.attempts_left(), Err(Error::AlreadyVerified)));
    assert!(virtual_card.lock().unwrap().is_verified());
    // A transaction without a command leaves that login.
    let mut unused = PcscTransport::connect(READER).unwrap();
    unused.transaction(End::Reset, &mut |_| {}).unwrap();
    drop(unused);
    assert!(virtual_card.lock().unwrap().is_verified());
    // The reset inside the transaction ends that login.
    let resets = virtual_card.lock().unwrap().resets();
    card.verify_pin(&pin, LastAttempt::Refuse).unwrap();
    assert!(virtual_card.lock().unwrap().resets() >= resets + 2);
    assert!(!virtual_card.lock().unwrap().is_verified());
}

/// The card does not reset at the end of a transaction.
fn failed_resets(card: &Arc<Mutex<VirtualCard>>, daemon: Daemon) {
    let pin = |text| Pin::new(text).unwrap();
    let connect = || Card::new(PcscTransport::connect(READER).unwrap());

    // Only the first reset fails: the second try ends the login.
    let inserted = insert(card);
    thread::sleep(SETTLE);
    inserted.failing_resets.store(1, Ordering::SeqCst);
    let resets = card.lock().unwrap().resets();
    let mut reader = connect();
    reader
        .verify_pin(&pin("5678"), LastAttempt::Refuse)
        .unwrap();
    assert!(card.lock().unwrap().resets() >= resets + 2);
    // The connection still works.
    assert_eq!(reader.attempts_left().unwrap(), 3);
    remove(inserted);
    thread::sleep(SETTLE);

    // Each reset fails. `SCardDisconnect` still reports success.
    for (text, wrong) in [("5678", false), ("9999", true)] {
        let inserted = insert(card);
        thread::sleep(SETTLE);
        inserted.failing_resets.store(2, Ordering::SeqCst);
        let result = connect().verify_pin(&pin(text), LastAttempt::Refuse);
        let Err(Error::ResetFailed(cause)) = result else {
            panic!("no failed reset: {result:?}");
        };
        match cause.as_deref() {
            None => assert!(!wrong),
            Some(Error::WrongPin { attempts_left: 2 }) => assert!(wrong),
            Some(error) => panic!("another cause: {error}"),
        }
        assert_eq!(inserted.failing_resets.load(Ordering::SeqCst), 0);
        remove(inserted);
        thread::sleep(SETTLE);
    }

    // The card leaves the reader before the end: nothing is left to reset.
    let mut inserted = Some(insert(card));
    thread::sleep(SETTLE);
    let mut transport = PcscTransport::connect(READER).unwrap();
    let ended = transport.transaction(End::Reset, &mut |channel| {
        channel.transmit(&bytes(SELECT)).unwrap();
        remove(inserted.take().unwrap());
        thread::sleep(SETTLE);
    });
    assert!(ended.is_ok(), "{ended:?}");

    // The service stops before the end: the card can still be logged in.
    let inserted = insert(card);
    thread::sleep(SETTLE);
    let mut transport = PcscTransport::connect(READER).unwrap();
    let mut daemon = Some(daemon);
    let ended = transport.transaction(End::Reset, &mut |channel| {
        channel.transmit(&bytes(SELECT)).unwrap();
        drop(daemon.take());
    });
    assert!(matches!(ended, Err(Error::ResetFailed(None))), "{ended:?}");
    remove(inserted);
}

/// The monitor must wait inside PC/SC, also when the count of reader events is
/// not the number of readers. With two readers of two slots, `pcscd` counted two
/// events for four readers.
fn idle_monitor(card: &Arc<Mutex<VirtualCard>>) {
    let directory = env::temp_dir().join(format!("steel-pcscd-{}", process::id()));
    fs::create_dir_all(&directory).unwrap();
    // A copy of the driver, so that the second reader has its own state.
    let second = directory.join("second.so");
    fs::copy(DRIVER, &second).unwrap();
    let config = directory.join("reader.conf");
    let entry = |name: &str, port: u16, driver: &str| {
        format!(
            "FRIENDLYNAME \"{name}\"\nDEVICENAME /dev/null:{port:#X}\n\
             LIBPATH {driver}\nCHANNELID {port:#X}\n"
        )
    };
    let entries = [
        entry("Virtual PCD", 0x8C7B, DRIVER),
        entry("Second PCD", 0x8C8B, second.to_str().unwrap()),
    ];
    fs::write(&config, entries.concat()).unwrap();
    let daemon = Daemon::with_arguments(&["--config", config.to_str().unwrap()]);

    let mut monitor = Monitor::new();
    let canceller = monitor.canceller();
    let (sender, events) = mpsc::channel();
    let (task_sender, task) = mpsc::channel();
    let watcher = thread::spawn(move || {
        task_sender
            .send(fs::read_link("/proc/thread-self").unwrap())
            .unwrap();
        while let Some(event) = monitor.next_event() {
            sender.send(event).unwrap();
        }
    });
    let schedule = Path::new("/proc")
        .join(task.recv().unwrap())
        .join("schedstat");
    // The first number is the time on a processor, in nanoseconds.
    let busy = || {
        let text = fs::read_to_string(&schedule).unwrap();
        Duration::from_nanos(text.split(' ').next().unwrap().parse().unwrap())
    };
    let assert_idle = || {
        thread::sleep(SETTLE);
        let before = busy();
        thread::sleep(Duration::from_secs(2));
        let used = busy().saturating_sub(before);
        assert!(used < Duration::from_millis(100), "busy for {used:?}");
    };

    let mut empty = BTreeSet::new();
    while empty.len() < 4 {
        match events.recv_timeout(Duration::from_secs(20)).unwrap() {
            ReaderEvent::NoCard { reader } => empty.insert(reader),
            _ => false,
        };
    }
    assert_idle();
    let inserted = insert(card);
    expect(
        &events,
        &ReaderEvent::CardInserted {
            reader: READER.to_owned(),
        },
    );
    assert_idle();
    remove(inserted);
    expect(
        &events,
        &ReaderEvent::CardRemoved {
            reader: READER.to_owned(),
        },
    );
    assert_idle();

    canceller.cancel();
    watcher.join().unwrap();
    drop(daemon);
    fs::remove_dir_all(&directory).unwrap();
}

/// A card goes out and in while the monitor does not wait. Only the card
/// counter of PC/SC shows it.
fn quick_swap(card: &Arc<Mutex<VirtualCard>>, inserted: Inserted) -> Inserted {
    let mut monitor = Monitor::new();
    let canceller = monitor.canceller();
    // Ends the test if an event does not come.
    thread::spawn(move || {
        thread::sleep(Duration::from_secs(20));
        canceller.cancel();
    });
    let mut next = move || loop {
        match monitor
            .next_event()
            .expect("an event before the time limit")
        {
            ReaderEvent::CardInserted { reader } if reader == READER => return "inserted",
            ReaderEvent::CardRemoved { reader } if reader == READER => return "removed",
            _ => {}
        }
    };
    assert_eq!(next(), "inserted");

    remove(inserted);
    thread::sleep(SETTLE);
    let inserted = insert(card);
    thread::sleep(SETTLE);

    assert_eq!([next(), next()], ["removed", "inserted"]);
    inserted
}
