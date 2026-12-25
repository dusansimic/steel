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

use std::net::{Shutdown, TcpStream};
use std::process::{Child, Command};
use std::sync::mpsc::{self, Receiver};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use sha2::{Digest, Sha256};
use steel_card::{
    Card, DocumentKind, Error, LastAttempt, Monitor, PcscTransport, Pin, ReaderEvent, Role,
};
use steel_virtual_card::{PIN, Scenario, VirtualCard, vpcd};

/// The first of the two readers of the `vpcd` driver.
const READER: &str = "Virtual PCD 00 00";

struct Daemon(Child);

impl Daemon {
    fn start() -> Self {
        let child = Command::new("pcscd")
            .args(["--foreground", "--disable-polkit"])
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
    let served = stream.try_clone().unwrap();
    let card = Arc::clone(card);
    let thread = thread::spawn(move || {
        let _ = vpcd::serve(served, &card, &mut |_| {});
    });
    Inserted { stream, thread }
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
        Scenario::Normal,
    )));
    let inserted = insert(&virtual_card);
    expect(&events, &ReaderEvent::CardInserted { reader: reader() });

    let mut card = Card::new(PcscTransport::connect(READER).unwrap());
    let identity = card.read_identity().unwrap();
    assert!(identity.person.surname == "Петровић");
    assert!(card.read_photo().unwrap().starts_with(&[0xFF, 0xD8]));
    let certificates = card.certificates().unwrap();
    let signature_key = certificates
        .iter()
        .find(|c| c.role == Role::Signature)
        .and_then(|c| c.key)
        .unwrap();
    assert_eq!(card.attempts_left().unwrap(), 3);

    let digest: [u8; 32] = Sha256::digest(b"text").into();
    let pin = |text| Pin::new(text).unwrap();
    let resets = virtual_card.lock().unwrap().resets();
    let signature = card
        .sign_sha256(signature_key, &digest, &pin(PIN), LastAttempt::Refuse)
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
    card.change_pin(&pin(PIN), &pin("5678"), LastAttempt::Refuse)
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
    drop(daemon);
}
