//! The `SmartBox` messages of one connection.
//!
//! The messages and codes come from the protocol document of eKarta
//! (<https://github.com/vladbabic/ekarta>, MIT License, see `THIRD_PARTY.md`).

use std::fmt::Write as _;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, TryRecvError};

use serde::de::IgnoredAny;
use serde::{Deserialize, Deserializer, Serialize};
use sha2::{Digest, Sha256};
use x509_parser::prelude::{FromDer, X509Certificate};

use crate::xml::{self, Draft, Xml};
use crate::{Answer, Backend, Failed, Reply, SignRequest, name};

/// The certificate authority of the police, the issuer of ID cards.
const PROVIDER_ID: i64 = 3;
const PROVIDER_NAME: &str = "Ministarstvo unutrašnjih poslova CA";

const MAX_OPERATION_CHARS: usize = 40;
/// The limit of a session, an identifier and an alias. A reply that repeats one
/// stays short.
const MAX_ID_BYTES: usize = 64;

/// What all connections share.
pub(crate) struct Shared {
    pub(crate) backend: Arc<dyn Backend>,
    /// The server ends.
    pub(crate) stop: Arc<AtomicBool>,
    /// Only one dialog at a time.
    signing: AtomicBool,
}

impl Shared {
    pub(crate) fn new(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend,
            stop: Arc::default(),
            signing: AtomicBool::new(false),
        }
    }
}

/// The right to ask for a signature.
struct Turn<'a>(&'a AtomicBool);

impl<'a> Turn<'a> {
    fn take(signing: &'a AtomicBool) -> Option<Self> {
        (!signing.swap(true, Ordering::SeqCst)).then(|| Self(signing))
    }
}

impl Drop for Turn<'_> {
    fn drop(&mut self) {
        self.0.store(false, Ordering::SeqCst);
    }
}

/// A signature that the user did not decide yet.
struct Pending<'a> {
    draft: Draft,
    answer: Receiver<Answer>,
    cancelled: Arc<AtomicBool>,
    _turn: Turn<'a>,
}

#[derive(Debug, Clone, Copy)]
enum Status {
    Malformed = 1001,
    MissingField = 1002,
    NoSession = 1003,
    UnavailableProvider = 1004,
    UnavailableTerminal = 1005,
    UnavailableCertificate = 1006,
    Terminals = 1300,
    Certificates = 1400,
    Sign = 1500,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Info,
    Providers,
    Terminals,
    Certificates,
    SignedXml,
}

impl Operation {
    const ALL: [Self; 5] = [
        Self::Info,
        Self::Providers,
        Self::Terminals,
        Self::Certificates,
        Self::SignedXml,
    ];

    fn name(self) -> &'static str {
        match self {
            Self::Info => "GET_INFO",
            Self::Providers => "GET_PROVIDERS",
            Self::Terminals => "GET_TERMINALS",
            Self::Certificates => "GET_CERTIFICATES",
            Self::SignedXml => "GET_SIGNED_XML",
        }
    }
}

#[derive(Deserialize)]
struct Head {
    operation: String,
}

#[derive(Deserialize)]
struct Request {
    input: Option<Input>,
}

/// All inputs of all operations. There is no field for the PIN, so the parser
/// skips it.
#[derive(Default, Deserialize)]
#[serde(default, rename_all = "camelCase")]
struct Input {
    #[serde(deserialize_with = "short")]
    sb_session: Option<Field>,
    host: Option<Field>,
    #[serde(deserialize_with = "short")]
    provider_id: Option<Field>,
    #[serde(deserialize_with = "short")]
    terminal_id: Option<Field>,
    certificate: Option<CertificateInput>,
    xml: Option<Field>,
}

#[derive(Deserialize)]
struct CertificateInput {
    #[serde(default, deserialize_with = "short")]
    alias: Option<Field>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Field {
    Number(i64),
    Text(String),
    Other(IgnoredAny),
}

impl Field {
    fn into_text(self) -> Result<String, Status> {
        match self {
            Self::Text(text) => Ok(text),
            Self::Number(_) | Self::Other(_) => Err(Status::Malformed),
        }
    }
}

/// A long text is as wrong as a value of another type.
fn short<'de, D: Deserializer<'de>>(deserializer: D) -> Result<Option<Field>, D::Error> {
    Ok(Option::deserialize(deserializer)?.map(|field| match field {
        Field::Text(text) if text.len() > MAX_ID_BYTES => Field::Other(IgnoredAny),
        field => field,
    }))
}

/// An identifier can be a number or a number as text.
fn number(field: Option<Field>) -> Result<i64, Status> {
    match field {
        None => Err(Status::MissingField),
        Some(Field::Number(number)) => Ok(number),
        Some(Field::Text(text)) => text.parse().map_err(|_| Status::Malformed),
        Some(Field::Other(_)) => Err(Status::Malformed),
    }
}

#[derive(Serialize)]
struct Response<'a, P> {
    operation: &'a str,
    status: u16,
    #[serde(skip_serializing_if = "Option::is_none")]
    payload: Option<P>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Greeting {
    app_name: &'static str,
    app_version: &'static str,
    app_build: u32,
    os_name: &'static str,
    #[serde(skip_serializing_if = "str::is_empty")]
    os_version: String,
    os_arch: &'static str,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
// The names of the protocol.
#[allow(clippy::struct_field_names)]
struct Info<'a> {
    #[serde(skip_serializing_if = "Option::is_none")]
    terminal_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    provider_id: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    certificate_id: Option<&'a str>,
}

#[derive(Serialize)]
struct Providers {
    providers: [Provider; 1],
}

#[derive(Serialize)]
struct Provider {
    id: i64,
    name: &'static str,
}

#[derive(Serialize)]
struct Terminals<'a> {
    terminals: Vec<Terminal<'a>>,
}

#[derive(Serialize)]
struct Terminal<'a> {
    id: usize,
    name: &'a str,
}

#[derive(Serialize)]
struct Certificates {
    certificates: Vec<Certificate>,
}

#[derive(Serialize)]
struct Certificate {
    alias: String,
    name: String,
    #[serde(skip)]
    der: Vec<u8>,
}

#[derive(Serialize)]
struct SignedXml {
    xml: String,
}

/// The same text as Gson writes: it escapes the characters that have a meaning
/// in HTML.
fn encode<P: Serialize>(operation: &str, status: u16, payload: Option<P>) -> String {
    let response = Response {
        operation,
        status,
        payload,
    };
    // These types always serialize.
    let json = serde_json::to_string(&response).unwrap_or_default();
    let mut escaped = String::with_capacity(json.len());
    for character in json.chars() {
        // Outside of a string, JSON has none of these characters.
        if matches!(
            character,
            '<' | '>' | '&' | '=' | '\'' | '\u{2028}' | '\u{2029}'
        ) {
            // Writing to a String cannot fail.
            let _ = write!(escaped, "\\u{:04x}", u32::from(character));
        } else {
            escaped.push(character);
        }
    }
    escaped
}

fn success<P: Serialize>(operation: Operation, payload: P) -> String {
    encode(operation.name(), 0, Some(payload))
}

fn error(operation: &str, status: Status) -> String {
    encode(operation, status as u16, None::<()>)
}

/// The first message. It tells the page what `SmartBox` on Linux tells it.
pub(crate) fn greeting() -> String {
    let os_version = std::fs::read_to_string("/proc/sys/kernel/osrelease").unwrap_or_default();
    encode(
        "ON_OPEN_EVENT",
        0,
        Some(Greeting {
            app_name: "SmartBox",
            app_version: "2.0.0",
            app_build: 1,
            os_name: "Linux",
            os_version: os_version.trim().to_owned(),
            // The name that Java uses.
            os_arch: match std::env::consts::ARCH {
                "x86_64" => "amd64",
                other => other,
            },
        }),
    )
}

/// The state of one connection.
pub(crate) struct Session<'a> {
    shared: &'a Shared,
    origin: String,
    /// `sbSession` of `GET_INFO`.
    id: Option<String>,
    provider_id: Option<i64>,
    /// The readers that the page got from `GET_TERMINALS`.
    terminals: Vec<String>,
    terminal_id: Option<i64>,
    certificate_id: Option<String>,
    pending: Option<Pending<'a>>,
}

impl<'a> Session<'a> {
    pub(crate) fn new(shared: &'a Shared, origin: String) -> Self {
        Self {
            shared,
            origin,
            id: None,
            provider_id: None,
            terminals: Vec::new(),
            terminal_id: None,
            certificate_id: None,
            pending: None,
        }
    }

    /// The reply to one message of the page. `None` for a text that is not a
    /// message, and for a signature, which [`Session::poll`] answers.
    pub(crate) fn handle(&mut self, message: &str) -> Option<String> {
        let head: Head = serde_json::from_str(message).ok()?;
        let Some(operation) = Operation::ALL
            .into_iter()
            .find(|operation| operation.name() == head.operation)
        else {
            // Letters only: the text comes from the page and goes to the app.
            let unknown: String = head
                .operation
                .chars()
                .filter(|c| c.is_ascii_alphabetic() || *c == '_')
                .take(MAX_OPERATION_CHARS)
                .collect();
            self.shared.backend.unknown_operation(&unknown);
            return Some(error(&unknown, Status::Malformed));
        };
        let reply = serde_json::from_str::<Request>(message)
            .map_err(|_| Status::Malformed)
            .and_then(|request| self.run(operation, request.input.unwrap_or_default()));
        match reply {
            Ok(reply) => reply,
            Err(status) => Some(error(operation.name(), status)),
        }
    }

    fn run(&mut self, operation: Operation, input: Input) -> Result<Option<String>, Status> {
        if operation != Operation::Info && self.id.is_none() {
            return Err(Status::NoSession);
        }
        match operation {
            // While a dialog is open, this thread must see the end of the page.
            // Thus it does not wait for a card.
            Operation::Terminals if self.pending.is_some() => Err(Status::Terminals),
            Operation::Certificates if self.pending.is_some() => Err(Status::Certificates),
            Operation::Info => self.info(input).map(Some),
            Operation::Providers => Ok(Some(success(
                operation,
                Providers {
                    providers: [Provider {
                        id: PROVIDER_ID,
                        name: PROVIDER_NAME,
                    }],
                },
            ))),
            Operation::Terminals => self.list_terminals(input).map(Some),
            Operation::Certificates => self.list_certificates(input).map(Some),
            Operation::SignedXml => self.sign(input).map(|()| None),
        }
    }

    fn info(&mut self, input: Input) -> Result<String, Status> {
        let Some(Field::Text(session)) = input.sb_session else {
            return Err(Status::MissingField);
        };
        if !is_uuid(&session) || input.host.is_none() {
            return Err(Status::MissingField);
        }
        if self.id.as_ref() != Some(&session) {
            // The dialog and its signature belong to the old session.
            self.cancel();
            self.id = Some(session);
            self.provider_id = None;
            self.terminals.clear();
            self.terminal_id = None;
            self.certificate_id = None;
        }
        Ok(success(
            Operation::Info,
            Info {
                terminal_id: self.terminal_id,
                provider_id: self.provider_id,
                certificate_id: self.certificate_id.as_deref(),
            },
        ))
    }

    fn list_terminals(&mut self, input: Input) -> Result<String, Status> {
        let provider = number(input.provider_id)?;
        if provider < 0 {
            return Err(Status::UnavailableProvider);
        }
        self.provider_id = Some(provider);
        self.terminals = if provider == PROVIDER_ID {
            self.shared
                .backend
                .terminals()
                .map_err(|Failed| Status::Terminals)?
        } else {
            Vec::new()
        };
        let terminals = self
            .terminals
            .iter()
            .enumerate()
            .map(|(id, name)| Terminal { id, name })
            .collect();
        Ok(success(Operation::Terminals, Terminals { terminals }))
    }

    fn list_certificates(&mut self, input: Input) -> Result<String, Status> {
        let id = number(input.terminal_id)?;
        if id < 0 {
            return Err(Status::UnavailableTerminal);
        }
        self.terminal_id = Some(id);
        let terminal = self.chosen_terminal().ok_or(Status::Certificates)?;
        let certificates = self
            .certificates(terminal)
            .map_err(|Failed| Status::Certificates)?;
        Ok(success(
            Operation::Certificates,
            Certificates { certificates },
        ))
    }

    fn chosen_terminal(&self) -> Option<&String> {
        let index = usize::try_from(self.terminal_id?).ok()?;
        self.terminals.get(index)
    }

    /// The signature certificates that are valid now.
    fn certificates(&self, terminal: &str) -> Result<Vec<Certificate>, Failed> {
        let certificates = self.shared.backend.certificates(terminal)?;
        Ok(certificates
            .into_iter()
            .filter_map(|der| {
                let (_, parsed) = X509Certificate::from_der(&der).ok()?;
                if !parsed.validity().is_valid() {
                    return None;
                }
                let name = name::holder(parsed.subject());
                Some(Certificate {
                    alias: alias(&der),
                    name,
                    der,
                })
            })
            .collect())
    }

    fn sign(&mut self, input: Input) -> Result<(), Status> {
        let alias = input
            .certificate
            .and_then(|certificate| certificate.alias)
            .ok_or(Status::UnavailableCertificate)?
            .into_text()?;
        let xml = input.xml.ok_or(Status::MissingField)?.into_text()?;
        self.start_signature(&alias, &xml)
            .map_err(|Failed| Status::Sign)
    }

    fn start_signature(&mut self, alias: &str, xml: &str) -> Result<(), Failed> {
        let shared = self.shared;
        let turn = Turn::take(&shared.signing).ok_or(Failed)?;
        let document = Xml::parse(&xml::decode_base64(xml)?)?;
        let (purpose, shown) = document.describe()?;

        let terminals = match self.chosen_terminal() {
            Some(terminal) => vec![terminal.clone()],
            None => shared.backend.terminals()?,
        };
        let (terminal, certificate) = terminals
            .into_iter()
            .find_map(|terminal| {
                let certificates = self.certificates(&terminal).ok()?;
                let found = certificates.into_iter().find(|c| c.alias == alias)?;
                Some((terminal, found))
            })
            .ok_or(Failed)?;
        // Only now the alias is one that Steel made.
        self.certificate_id = Some(certificate.alias);
        let draft = document.prepare(&certificate.der)?;

        let (sender, answer) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let request = SignRequest {
            purpose,
            xml: shown,
            origin: self.origin.clone(),
            terminal,
            certificate: certificate.der,
            holder: certificate.name,
            digest: draft.digest,
        };
        self.pending = Some(Pending {
            draft,
            answer,
            cancelled: Arc::clone(&cancelled),
            _turn: turn,
        });
        shared.backend.sign(
            request,
            Reply {
                answer: sender,
                cancelled,
                stopped: Arc::clone(&shared.stop),
            },
        );
        Ok(())
    }

    /// Closes the dialog of a pending signature. A late answer has no effect.
    fn cancel(&mut self) {
        if let Some(pending) = self.pending.take() {
            pending.cancelled.store(true, Ordering::SeqCst);
            // The turn ends after this call. No new request can come before it.
            self.shared.backend.sign_cancelled();
        }
    }

    /// The reply to `GET_SIGNED_XML`, when the answer is there.
    pub(crate) fn poll(&mut self) -> Option<String> {
        let answer = match self.pending.as_ref()?.answer.try_recv() {
            Ok(answer) => answer,
            Err(TryRecvError::Empty) => return None,
            Err(TryRecvError::Disconnected) => Answer::Failed,
        };
        let Pending { draft, .. } = self.pending.take()?;
        let signed = match answer {
            Answer::Signed(signature) => draft.finish(&signature),
            Answer::Cancelled | Answer::Failed => Err(Failed),
        };
        Some(match signed {
            Ok(document) => success(
                Operation::SignedXml,
                SignedXml {
                    xml: xml::encode_base64(&document),
                },
            ),
            Err(Failed) => error(Operation::SignedXml.name(), Status::Sign),
        })
    }
}

/// Nobody waits for the signature of a connection that ends.
impl Drop for Session<'_> {
    fn drop(&mut self) {
        self.cancel();
    }
}

/// The name of a certificate for the page. It tells nothing about the holder.
fn alias(certificate: &[u8]) -> String {
    Sha256::digest(certificate)[..16]
        .iter()
        .fold(String::new(), |mut hex, byte| {
            // Writing to a String cannot fail.
            let _ = write!(hex, "{byte:02x}");
            hex
        })
}

fn is_uuid(text: &str) -> bool {
    text.len() == 36
        && text.bytes().enumerate().all(|(index, byte)| {
            if matches!(index, 8 | 13 | 18 | 23) {
                byte == b'-'
            } else {
                byte.is_ascii_hexdigit()
            }
        })
}

#[cfg(test)]
mod tests {
    use proptest::prelude::*;

    use super::*;
    use crate::Purpose;

    struct NoCards;

    impl Backend for NoCards {
        fn terminals(&self) -> Result<Vec<String>, Failed> {
            Ok(vec!["Reader".into()])
        }

        fn certificates(&self, _: &str) -> Result<Vec<Vec<u8>>, Failed> {
            Ok(vec![vec![0x30, 0]])
        }

        fn sign(&self, _: SignRequest, _: Reply) {
            panic!("there is no certificate to sign with");
        }

        fn sign_cancelled(&self) {}

        fn unknown_operation(&self, _: &str) {}
    }

    #[test]
    fn replies_are_escaped_as_gson_does() {
        let reply = encode(
            "X",
            0,
            Some(SignedXml {
                xml: "<a b='&='>\u{2028}ć".into(),
            }),
        );
        assert_eq!(
            reply,
            "{\"operation\":\"X\",\"status\":0,\"payload\":{\"xml\":\
             \"\\u003ca b\\u003d\\u0027\\u0026\\u003d\\u0027\\u003e\\u2028ć\"}}"
        );
    }

    #[test]
    fn a_session_id_is_a_uuid() {
        assert!(is_uuid("123e4567-E89B-12d3-a456-426614174000"));
        assert!(!is_uuid("123e4567e89b12d3a456426614174000"));
        assert!(!is_uuid("123e4567-e89b-12d3-a456-42661417400g"));
    }

    /// The request with the PIN must not be visible, in no form.
    #[test]
    fn a_request_has_no_text_for_debugging() {
        let request = SignRequest {
            purpose: Purpose::Unknown,
            xml: "<jmbg/>".into(),
            origin: "o".into(),
            terminal: "t".into(),
            certificate: vec![1],
            holder: "Milica".into(),
            digest: [0; 32],
        };
        let debug = format!("{request:?}");
        assert!(!debug.contains("jmbg") && !debug.contains("Milica"));
    }

    fn messages() -> impl Strategy<Value = String> {
        let operation = proptest::sample::select(vec![
            "GET_INFO",
            "GET_PROVIDERS",
            "GET_TERMINALS",
            "GET_CERTIFICATES",
            "GET_SIGNED_XML",
            "ON_OPEN_EVENT",
            "",
        ]);
        let value = prop_oneof![
            Just("null".to_owned()),
            Just("true".to_owned()),
            Just("{}".to_owned()),
            Just("[]".to_owned()),
            Just("\"123e4567-e89b-12d3-a456-426614174000\"".to_owned()),
            Just("{\"alias\":\"a\"}".to_owned()),
            Just("\"PGEvPg\"".to_owned()),
            any::<i64>().prop_map(|number| number.to_string()),
            "\\PC{0,12}".prop_map(|text| serde_json::Value::from(text).to_string()),
        ];
        let key = proptest::sample::select(vec![
            "sbSession",
            "host",
            "providerId",
            "terminalId",
            "certificate",
            "pin",
            "xml",
            "operation",
        ]);
        (operation, proptest::collection::vec((key, value), 0..6)).prop_map(
            |(operation, fields)| {
                let fields: Vec<String> = fields
                    .iter()
                    .map(|(key, value)| format!("\"{key}\":{value}"))
                    .collect();
                format!(
                    "{{\"operation\":\"{operation}\",\"input\":{{{}}}}}",
                    fields.join(",")
                )
            },
        )
    }

    proptest! {
        #[test]
        fn random_messages_never_panic(
            messages in proptest::collection::vec(prop_oneof![messages(), "\\PC{0,200}"], 1..8)
        ) {
            let shared = Shared::new(Arc::new(NoCards));
            let mut session = Session::new(&shared, "origin".into());
            session.handle(
                r#"{"operation":"GET_INFO","input":{"sbSession":"123e4567-e89b-12d3-a456-426614174000","host":""}}"#,
            );
            for message in &messages {
                if let Some(reply) = session.handle(message) {
                    prop_assert!(serde_json::from_str::<serde_json::Value>(&reply).is_ok());
                }
            }
        }
    }
}
