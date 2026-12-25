//! The `vpcd` protocol, with the test as the reader driver.

mod common;
mod recorded;

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::Duration;

use steel_card::DocumentKind;
use steel_virtual_card::{Received, Scenario, VirtualCard, vpcd};

use common::bytes;
use recorded::commands;

struct Driver(TcpStream);

impl Driver {
    fn send(&mut self, message: &[u8]) {
        let length = u16::try_from(message.len()).unwrap().to_be_bytes();
        self.0.write_all(&[&length[..], message].concat()).unwrap();
    }

    fn receive(&mut self) -> std::io::Result<Vec<u8>> {
        let mut length = [0; 2];
        self.0.read_exact(&mut length)?;
        let mut message = vec![0; usize::from(u16::from_be_bytes(length))];
        self.0.read_exact(&mut message)?;
        Ok(message)
    }

    fn exchange(&mut self, message: &[u8]) -> Vec<u8> {
        self.send(message);
        self.receive().unwrap()
    }
}

#[test]
fn control_messages_and_commands() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let card = VirtualCard::new(DocumentKind::IdentityCard, Scenario::RemovedAfter(3));
    let atr = card.atr();
    let card = Arc::new(Mutex::new(card));
    let log = Arc::new(Mutex::new(Vec::<Received>::new()));
    let client = {
        let (card, log) = (Arc::clone(&card), Arc::clone(&log));
        thread::spawn(move || {
            let stream = TcpStream::connect(address).unwrap();
            vpcd::serve(stream, &card, &mut |command, _| {
                log.lock().unwrap().push(command.clone());
            })
        })
    };
    let (stream, _) = listener.accept().unwrap();
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap();
    let mut driver = Driver(stream);

    // Power on and off have no answer.
    driver.send(&[1]);
    assert_eq!(driver.exchange(&[4]), atr);
    let select = "00 A4 04 00 0C A0 00 00 00 63 50 4B 43 53 2D 31 35";
    assert_eq!(driver.exchange(&bytes(select)), [0x90, 0x00]);
    assert_eq!(driver.exchange(&bytes("00 20 00 80")), [0x63, 0xC3]);
    // A reset clears the selected application.
    driver.send(&[2]);
    assert_eq!(driver.exchange(&bytes("00 20 00 80")), [0x6A, 0x88]);
    // The fourth command finds no card: the connection closes.
    driver.send(&bytes("00 20 00 80"));
    assert!(driver.receive().is_err());
    client.join().unwrap().unwrap();

    assert_eq!(
        *log.lock().unwrap(),
        commands(&[select, "00 20 00 80", "00 20 00 80"])
    );
}
