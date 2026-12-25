//! A virtual card for `vpcd`. Write `remove` or `insert` to standard input to
//! move the card. The log file gets each command as a JSON line. It contains
//! the PIN of the virtual card, so that tests can check it.

use std::fs::File;
use std::io::{self, BufRead, Write};
use std::net::{Shutdown, TcpStream};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use steel_card::DocumentKind;
use steel_virtual_card::{Scenario, VirtualCard, vpcd};

const USAGE: &str = "\
usage: steel-vcard [--scenario NAME] [--document NAME] [--log FILE] [--address HOST:PORT]
scenarios: normal no-certificates one-attempt-left locked unknown-atr unknown-card
           damaged-file removed-after=N expired-document certificate-expires-soon
documents: identity-card foreigner-identity-card residence-permit";

struct Options {
    scenario: Scenario,
    document: DocumentKind,
    log: Option<String>,
    address: String,
}

impl Options {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Option<Self> {
        let mut options = Self {
            scenario: Scenario::Normal,
            document: DocumentKind::IdentityCard,
            log: None,
            address: vpcd::DEFAULT_ADDRESS.to_owned(),
        };
        while let Some(name) = arguments.next() {
            let value = arguments.next()?;
            match name.as_str() {
                "--scenario" => options.scenario = scenario(&value)?,
                "--document" => options.document = document(&value)?,
                "--log" => options.log = Some(value),
                "--address" => options.address = value,
                _ => return None,
            }
        }
        Some(options)
    }
}

fn scenario(name: &str) -> Option<Scenario> {
    Some(match name {
        "normal" => Scenario::Normal,
        "no-certificates" => Scenario::NoCertificates,
        "one-attempt-left" => Scenario::OneAttemptLeft,
        "locked" => Scenario::Locked,
        "unknown-atr" => Scenario::UnknownAtr,
        "unknown-card" => Scenario::UnknownCard,
        "damaged-file" => Scenario::DamagedFile,
        "expired-document" => Scenario::ExpiredDocument,
        "certificate-expires-soon" => Scenario::CertificateExpiresSoon,
        _ => Scenario::RemovedAfter(name.strip_prefix("removed-after=")?.parse().ok()?),
    })
}

fn document(name: &str) -> Option<DocumentKind> {
    Some(match name {
        "identity-card" => DocumentKind::IdentityCard,
        "foreigner-identity-card" => DocumentKind::ForeignerIdentityCard,
        "residence-permit" => DocumentKind::ResidencePermit,
        _ => return None,
    })
}

struct Reader {
    address: String,
    card: Arc<Mutex<VirtualCard>>,
    log: Arc<Mutex<Option<File>>>,
    connection: Option<(TcpStream, JoinHandle<()>)>,
}

impl Reader {
    fn insert(&mut self) -> io::Result<()> {
        self.remove();
        // `vpcd` listens only after `pcscd` loaded it.
        let start = Instant::now();
        let stream = loop {
            match TcpStream::connect(&self.address) {
                Ok(stream) => break stream,
                Err(error) if start.elapsed() > Duration::from_secs(10) => return Err(error),
                Err(_) => thread::sleep(Duration::from_millis(100)),
            }
        };
        self.card
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .insert();
        let served = stream.try_clone()?;
        let card = Arc::clone(&self.card);
        let log = Arc::clone(&self.log);
        let thread = thread::spawn(move || {
            let result = vpcd::serve(&served, &card, &mut |command| {
                let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(file) = log.as_mut()
                    && let Err(error) = writeln!(file, r#"{{"command":"{}"}}"#, command.hex())
                {
                    eprintln!("steel-vcard: cannot write the log: {error}");
                }
            });
            if let Err(error) = result {
                eprintln!("steel-vcard: connection: {error}");
            }
            // The other handle of the socket stays open, so close it here.
            let _ = served.shutdown(Shutdown::Both);
        });
        self.connection = Some((stream, thread));
        Ok(())
    }

    fn remove(&mut self) {
        if let Some((stream, thread)) = self.connection.take() {
            let _ = stream.shutdown(Shutdown::Both);
            if thread.join().is_err() {
                eprintln!("steel-vcard: the card thread failed");
            }
        }
    }
}

fn run(options: Options) -> io::Result<()> {
    let log = options.log.map(File::create).transpose()?;
    let mut reader = Reader {
        address: options.address,
        card: Arc::new(Mutex::new(VirtualCard::new(
            options.document,
            options.scenario,
        ))),
        log: Arc::new(Mutex::new(log)),
        connection: None,
    };
    reader.insert()?;
    println!("inserted");
    for line in io::stdin().lock().lines() {
        match line?.trim() {
            "insert" => {
                reader.insert()?;
                println!("inserted");
            }
            "remove" => {
                reader.remove();
                println!("removed");
            }
            _ => eprintln!("steel-vcard: write `insert` or `remove`"),
        }
    }
    // Without more input the card stays where it is, until a signal ends us.
    loop {
        thread::park();
    }
}

fn main() -> ExitCode {
    let Some(options) = Options::parse(std::env::args().skip(1)) else {
        eprintln!("{USAGE}");
        return ExitCode::FAILURE;
    };
    match run(options) {
        Ok(()) => ExitCode::SUCCESS,
        Err(error) => {
            eprintln!("steel-vcard: {error}");
            ExitCode::FAILURE
        }
    }
}
