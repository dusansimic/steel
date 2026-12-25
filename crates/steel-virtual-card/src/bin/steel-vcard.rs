//! A virtual card for `vpcd`. Write `remove` or `insert` to standard input to
//! move the card. The log file gets one JSON line for each command: its header,
//! its length and the status word of the answer, and for a command with a PIN
//! the result of the comparison. It never gets the data of a command. With
//! `--ca`, a test certificate authority issues the certificates of the card, and
//! the file gets the certificate of the authority in DER.

use std::fmt::Write as _;
use std::fs::{self, File};
use std::io::{self, BufRead, Write};
use std::net::{Shutdown, TcpStream};
use std::process::ExitCode;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use steel_card::DocumentKind;
use steel_virtual_card::{Received, Scenario, VirtualCard, vpcd};

const USAGE: &str = "\
usage: steel-vcard [--scenario NAME] [--document NAME] [--log FILE] [--address HOST:PORT]
                   [--ca FILE]
scenarios: normal no-certificates one-attempt-left locked unknown-atr unknown-card
           damaged-file removed-after=N expired-document certificate-expires-soon
           login-survives-selection
documents: identity-card foreigner-identity-card residence-permit";

struct Options {
    scenario: Scenario,
    document: DocumentKind,
    log: Option<String>,
    address: String,
    ca: Option<String>,
}

impl Options {
    fn parse(mut arguments: impl Iterator<Item = String>) -> Option<Self> {
        let mut options = Self {
            scenario: Scenario::Normal,
            document: DocumentKind::IdentityCard,
            log: None,
            address: vpcd::DEFAULT_ADDRESS.to_owned(),
            ca: None,
        };
        while let Some(name) = arguments.next() {
            let value = arguments.next()?;
            match name.as_str() {
                "--scenario" => options.scenario = scenario(&value)?,
                "--document" => options.document = document(&value)?,
                "--log" => options.log = Some(value),
                "--address" => options.address = value,
                "--ca" => options.ca = Some(value),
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
        "login-survives-selection" => Scenario::LoginSurvivesSelection,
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

/// A command as a JSON line. The data can be a PIN, so it must not go to a file.
fn log_line(command: &Received, status: u16) -> String {
    let mut header = String::new();
    for byte in command.0.iter().take(4) {
        let _ = write!(header, "{byte:02X}");
    }
    let length = command.0.len();
    let pin = match status {
        _ if !command.carries_pin() => "",
        0x9000 => r#","pin":"correct""#,
        0x63C0..=0x63CF => r#","pin":"wrong""#,
        _ => r#","pin":"not checked""#,
    };
    format!(r#"{{"header":"{header}","length":{length},"status":"{status:04X}"{pin}}}"#)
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
            let result = vpcd::serve(&served, &card, &mut |command, status| {
                let mut log = log.lock().unwrap_or_else(PoisonError::into_inner);
                if let Some(file) = log.as_mut()
                    && let Err(error) = writeln!(file, "{}", log_line(command, status))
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
    let card = match options.ca {
        Some(path) => {
            let (card, authority) = VirtualCard::with_authority(options.document, options.scenario);
            fs::write(path, authority)?;
            card
        }
        None => VirtualCard::new(options.document, options.scenario),
    };
    let mut reader = Reader {
        address: options.address,
        card: Arc::new(Mutex::new(card)),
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_has_no_command_data() {
        let verify = Received(b"\x00\x20\x00\x80\x08\x31\x32\x33\x34\0\0\0\0".to_vec());
        for (status, result) in [
            (0x9000, "correct"),
            (0x63C2, "wrong"),
            (0x6983, "not checked"),
        ] {
            assert_eq!(
                log_line(&verify, status),
                format!(
                    r#"{{"header":"00200080","length":13,"status":"{status:04X}","pin":"{result}"}}"#
                )
            );
        }
        let select = Received(vec![0x00, 0xA4, 0x00, 0x00, 0x02, 0x71, 0x02]);
        assert_eq!(
            log_line(&select, 0x9000),
            r#"{"header":"00A40000","length":7,"status":"9000"}"#
        );
        // A short or empty message has no complete header.
        assert_eq!(
            log_line(&Received(vec![0x00]), 0x6700),
            r#"{"header":"00","length":1,"status":"6700"}"#
        );
    }
}
