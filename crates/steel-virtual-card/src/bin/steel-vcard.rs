//! A virtual card for `vpcd`. Write `remove` or `insert` to standard input to
//! move the card. The log file gets each command as a JSON line. A command with
//! a PIN shows only the result of the comparison, not the PIN.

use std::fs::File;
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
scenarios: normal no-certificates one-attempt-left locked unknown-atr unknown-card
           damaged-file removed-after=N expired-document certificate-expires-soon
           login-survives-selection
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

/// A command as a JSON line. A PIN must not go to a file.
fn log_line(command: &Received, status: u16) -> String {
    if !command.carries_pin() {
        return format!(r#"{{"command":"{}"}}"#, command.hex());
    }
    let header = Received(command.0[..4].to_vec()).hex();
    let length = command.0.len() - 5;
    let pin = match status {
        0x9000 => "correct",
        0x63C0..=0x63CF => "wrong",
        _ => "not checked",
    };
    format!(r#"{{"header":"{header}","length":{length},"pin":"{pin}"}}"#)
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_has_no_pin() {
        let verify = Received(b"\x00\x20\x00\x80\x08\x31\x32\x33\x34\0\0\0\0".to_vec());
        for (status, result) in [
            (0x9000, "correct"),
            (0x63C2, "wrong"),
            (0x6983, "not checked"),
        ] {
            assert_eq!(
                log_line(&verify, status),
                format!(r#"{{"header":"00200080","length":8,"pin":"{result}"}}"#)
            );
        }
        let change = Received([&[0x00, 0x24, 0x00, 0x80, 0x10][..], &[0x31; 16]].concat());
        assert_eq!(
            log_line(&change, 0x9000),
            r#"{"header":"00240080","length":16,"pin":"correct"}"#
        );
        let state = Received(vec![0x00, 0x20, 0x00, 0x80]);
        assert_eq!(log_line(&state, 0x63C3), r#"{"command":"00200080"}"#);
    }
}
