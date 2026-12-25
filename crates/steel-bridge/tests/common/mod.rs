//! A bridge with a virtual card, and a client that does what the web page does.

// Each test file uses a part of this module.
#![allow(dead_code)]

use std::fmt::Write as _;
use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::mpsc::{self, Receiver, RecvTimeoutError, Sender};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use base64::Engine;
use base64::engine::general_purpose::{STANDARD, STANDARD_NO_PAD};
use serde_json::{Value, json};
use steel_bridge::{Answer, Backend, Config, Failed, Reply, Server, SignRequest};
use steel_card::{Card, DocumentKind, LastAttempt, Pin, Role};
use steel_virtual_card::{PIN, Scenario, VirtualCard};
use tungstenite::client::IntoClientRequest;
use tungstenite::{Message, WebSocket};

pub const ORIGIN: &str = "https://eporezi.purs.gov.rs";
pub const TEST_ORIGIN: &str = "https://test.purs.gov.rs";
pub const SESSION: &str = "123e4567-e89b-12d3-a456-426614174000";
pub const READER: &str = "Virtual Reader 00 00";
pub const LOGIN: &str = "<envelopaEPrijave><timestamp>1798196400</timestamp></envelopaEPrijave>";
pub const TAX_FORM: &str = "<envelopaEPrijave><deklaracijaZaglavlje><xmlPath>PP-OPO</xmlPath>\
                            </deklaracijaZaglavlje></envelopaEPrijave>";
/// Long enough for a slow computer. A test that waits this long has failed.
pub const PATIENCE: Duration = Duration::from_secs(10);

pub enum Event {
    Sign(SignRequest, Reply),
    Cancelled,
    Unknown(String),
}

/// The application: the virtual card, and a user that the test plays.
pub struct Cards {
    card: Mutex<Card<VirtualCard>>,
    pub terminals: Mutex<Result<Vec<String>, Failed>>,
    pub certificates: Mutex<Result<Vec<Vec<u8>>, Failed>>,
    events: Mutex<Sender<Event>>,
    /// A test holds this lock to hold the thread of a connection.
    pub gate: Mutex<()>,
}

impl Cards {
    fn event(&self, event: Event) {
        // The test can be over already.
        let _ = self.events.lock().unwrap().send(event);
    }

    /// Signs as the application does it after the PIN dialog.
    pub fn sign_with_card(&self, request: &SignRequest) -> Vec<u8> {
        let mut card = self.card.lock().unwrap();
        let certificate = card
            .certificates()
            .unwrap()
            .list
            .into_iter()
            .find(|certificate| certificate.der == request.certificate)
            .expect("the certificate is on the card");
        card.sign_sha256(
            &certificate.der,
            certificate.key.unwrap(),
            &request.digest,
            &Pin::new(PIN).unwrap(),
            LastAttempt::Refuse,
        )
        .unwrap()
    }
}

impl Backend for Cards {
    fn terminals(&self) -> Result<Vec<String>, Failed> {
        self.terminals.lock().unwrap().clone()
    }

    fn certificates(&self, terminal: &str) -> Result<Vec<Vec<u8>>, Failed> {
        assert_eq!(terminal, READER);
        self.certificates.lock().unwrap().clone()
    }

    fn sign(&self, request: SignRequest, reply: Reply) {
        self.event(Event::Sign(request, reply));
    }

    fn sign_cancelled(&self) {
        self.event(Event::Cancelled);
    }

    fn unknown_operation(&self, operation: &str) {
        self.event(Event::Unknown(operation.to_owned()));
        drop(self.gate.lock());
    }
}

pub struct Bridge {
    pub server: Server,
    pub cards: Arc<Cards>,
    events: Receiver<Event>,
}

/// A config that takes any free port.
pub fn any_port() -> Config {
    Config {
        ports: vec![0],
        test_portal: false,
    }
}

pub fn cards() -> (Arc<Cards>, Receiver<Event>) {
    let mut card = Card::new(VirtualCard::new(
        DocumentKind::IdentityCard,
        Scenario::Normal,
    ));
    let signature = card
        .certificates()
        .unwrap()
        .list
        .into_iter()
        .filter(|certificate| certificate.role == Role::Signature)
        .map(|certificate| certificate.der)
        .collect();
    let (sender, events) = mpsc::channel();
    let cards = Arc::new(Cards {
        card: Mutex::new(card),
        terminals: Mutex::new(Ok(vec![READER.to_owned()])),
        certificates: Mutex::new(Ok(signature)),
        events: Mutex::new(sender),
        gate: Mutex::new(()),
    });
    (cards, events)
}

impl Bridge {
    pub fn start() -> Self {
        Self::with(&any_port())
    }

    pub fn with(config: &Config) -> Self {
        let (cards, events) = cards();
        let server = Server::start(config, cards.clone()).unwrap();
        Self {
            server,
            cards,
            events,
        }
    }

    pub fn connect(&self) -> Page {
        Page::open(self.server.port())
    }

    pub fn event(&self) -> Event {
        self.events.recv_timeout(PATIENCE).expect("an event")
    }

    pub fn sign_request(&self) -> (SignRequest, Reply) {
        match self.event() {
            Event::Sign(request, reply) => (request, reply),
            _ => panic!("expected a signature request"),
        }
    }

    /// The backend got no call after the last one.
    pub fn assert_quiet(&self) {
        let next = self.events.recv_timeout(Duration::from_millis(200));
        assert!(matches!(next, Err(RecvTimeoutError::Timeout)));
    }

    /// Confirms the dialog.
    pub fn confirm(&self) -> SignRequest {
        let (request, reply) = self.sign_request();
        let signature = self.cards.sign_with_card(&request);
        reply.send(Answer::Signed(signature));
        request
    }
}

pub fn get_info() -> Value {
    json!({"operation": "GET_INFO",
           "input": {"sbSession": SESSION, "host": "eporezi.purs.gov.rs", "language": "sr-Latn-RS"}})
}

pub fn get_terminals() -> Value {
    json!({"operation": "GET_TERMINALS", "input": {"providerId": 3}})
}

pub fn get_certificates(pin: &str) -> Value {
    json!({"operation": "GET_CERTIFICATES", "input": {"terminalId": 0, "pin": pin}})
}

pub fn sign_xml(alias: &str, pin: &str, xml: &str) -> Value {
    json!({"operation": "GET_SIGNED_XML",
           "input": {"certificate": {"alias": alias, "name": "x"}, "pin": pin,
                     "xml": STANDARD.encode(xml)}})
}

/// The signed document of a successful `GET_SIGNED_XML` reply.
pub fn signed_document(reply: &str) -> Vec<u8> {
    let reply: Value = serde_json::from_str(reply).unwrap();
    assert_eq!(reply["status"], 0, "{reply}");
    let xml = reply["payload"]["xml"].as_str().unwrap();
    assert!(!xml.ends_with('='));
    STANDARD_NO_PAD.decode(xml).unwrap()
}

/// The web page on an open connection.
pub struct Page {
    socket: WebSocket<TcpStream>,
    pub greeting: String,
}

impl Page {
    pub fn open(port: u16) -> Self {
        let stream = TcpStream::connect(("127.0.0.1", port)).unwrap();
        stream.set_read_timeout(Some(PATIENCE)).unwrap();
        let mut request = format!("ws://127.0.0.1:{port}")
            .into_client_request()
            .unwrap();
        request
            .headers_mut()
            .insert("Origin", ORIGIN.parse().unwrap());
        let (mut socket, _) = tungstenite::client(request, stream).unwrap();
        let greeting = socket.read().unwrap().into_text().unwrap().to_string();
        Self { socket, greeting }
    }

    pub fn send(&mut self, message: &str) {
        self.socket.send(Message::text(message)).unwrap();
    }

    pub fn try_send(&mut self, message: &str) -> Result<(), tungstenite::Error> {
        self.socket.send(Message::text(message))
    }

    pub fn receive(&mut self) -> String {
        self.socket.read().unwrap().into_text().unwrap().to_string()
    }

    pub fn ask(&mut self, message: &Value) -> String {
        self.send(&message.to_string());
        self.receive()
    }

    /// `GET_INFO`, `GET_PROVIDERS`, `GET_TERMINALS` and `GET_CERTIFICATES`, as
    /// the page does them. Returns the alias of the certificate.
    pub fn choose_certificate(&mut self) -> String {
        self.ask(&get_info());
        self.ask(&json!({"operation": "GET_PROVIDERS"}));
        self.ask(&get_terminals());
        let reply: Value = serde_json::from_str(&self.ask(&get_certificates(""))).unwrap();
        reply["payload"]["certificates"][0]["alias"]
            .as_str()
            .expect("one certificate")
            .to_owned()
    }

    /// Ends the connection without a close frame, as a closed tab can.
    pub fn vanish(self) {
        drop(self.socket);
    }

    pub fn close(mut self) {
        self.socket.close(None).unwrap();
        while self.socket.read().is_ok() {}
    }

    /// True when the server ended the connection.
    pub fn is_closed(&mut self) -> bool {
        matches!(
            self.socket.read(),
            Ok(Message::Close(_))
                | Err(tungstenite::Error::Protocol(_) | tungstenite::Error::ConnectionClosed)
        ) || matches!(self.socket.read(), Err(tungstenite::Error::Io(e))
                if e.kind() == std::io::ErrorKind::ConnectionReset)
    }
}

/// Sends a WebSocket handshake with exactly these headers, and returns the
/// status line of the answer. Empty when the server only closes.
pub fn handshake(address: &str, headers: &[(&str, &str)]) -> String {
    let mut stream = TcpStream::connect(address).unwrap();
    stream.set_read_timeout(Some(PATIENCE)).unwrap();
    let mut request = String::from(
        "GET / HTTP/1.1\r\nConnection: Upgrade\r\nUpgrade: websocket\r\n\
         Sec-WebSocket-Version: 13\r\nSec-WebSocket-Key: dGhlIHNhbXBsZSBub25jZQ==\r\n",
    );
    for (name, value) in headers {
        // Writing to a String cannot fail.
        let _ = write!(request, "{name}: {value}\r\n");
    }
    request.push_str("\r\n");
    stream.write_all(request.as_bytes()).unwrap();
    let mut answer = [0; 64];
    let length = stream.read(&mut answer).unwrap_or(0);
    String::from_utf8_lossy(&answer[..length])
        .lines()
        .next()
        .unwrap_or_default()
        .to_owned()
}
