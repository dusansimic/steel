//! What the bridge asks from the application.

use std::fmt;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::Sender;

/// The cards and the user. The bridge calls these methods on its own threads.
///
/// [`Server::stop`](crate::Server::stop) waits for a running call. Thus a call
/// must not wait for the thread that stops the server.
///
/// [`Backend::terminals`] and [`Backend::certificates`] can take time. The
/// bridge does not call them for a page that waits for a signature. The other
/// methods must return at once, because the bridge watches the page on the same
/// thread.
pub trait Backend: Send + Sync {
    /// The names of the readers that hold a supported card.
    fn terminals(&self) -> Result<Vec<String>, Failed>;

    /// The signature certificates (DER) of the card in this reader.
    fn certificates(&self, terminal: &str) -> Result<Vec<Vec<u8>>, Failed>;

    /// Starts one signature. The answer goes to `reply`.
    ///
    /// Each call needs its own PIN. There is never a second call before the
    /// first one has an answer or is cancelled.
    fn sign(&self, request: SignRequest, reply: Reply);

    /// The page disconnected or started a new session, or the server stops.
    /// Close the dialog of the last [`Backend::sign`] and do not sign.
    fn sign_cancelled(&self);

    /// The page asked for an operation that Steel does not know. The name has
    /// only ASCII letters and `_`.
    fn unknown_operation(&self, operation: &str);
}

/// The backend could not do the work. The application shows the reason.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Failed;

/// What Steel knows about the document. It comes from the bytes that the
/// signature covers. [`SignRequest::xml`] has all of them.
#[derive(Clone, PartialEq, Eq)]
pub enum Purpose {
    /// The login to the portal.
    Login,
    /// A tax form. `name` is the exact text of the document and safe to show:
    /// short, and only letters, digits, spaces and simple punctuation.
    TaxForm { name: String },
    /// Another document. The user must read it.
    Unknown,
}

/// The page writes the name of a form, so it can contain personal data.
impl fmt::Debug for Purpose {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Self::Login => "Login",
            Self::TaxForm { .. } => "TaxForm",
            Self::Unknown => "Unknown",
        })
    }
}

/// One signature that the user must confirm.
#[derive(Clone)]
pub struct SignRequest {
    pub purpose: Purpose,
    /// The canonical form of the document, which is what the signature covers.
    /// Control and direction characters show as character references. It can
    /// contain personal data.
    pub xml: String,
    /// The web page that asks: one of the allowed origins.
    pub origin: String,
    /// The reader, as [`Backend::terminals`] named it.
    pub terminal: String,
    /// The certificate (DER) whose private key must sign.
    pub certificate: Vec<u8>,
    /// The name of the holder from the certificate.
    pub holder: String,
    /// The SHA-256 digest to sign with RSA PKCS#1 v1.5.
    pub digest: [u8; 32],
}

/// The document, the certificate and the holder are personal data.
impl fmt::Debug for SignRequest {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SignRequest")
            .field("purpose", &self.purpose)
            .field("origin", &self.origin)
            .finish_non_exhaustive()
    }
}

/// The result of one [`Backend::sign`] call.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Answer {
    /// The RSA signature over [`SignRequest::digest`].
    Signed(Vec<u8>),
    Cancelled,
    Failed,
}

/// The way back for one signature. A dropped value counts as [`Answer::Failed`].
#[derive(Debug)]
pub struct Reply {
    pub(crate) answer: Sender<Answer>,
    pub(crate) cancelled: Arc<AtomicBool>,
    pub(crate) stopped: Arc<AtomicBool>,
}

impl Reply {
    /// True when nobody waits for the signature. Check it before the PIN goes
    /// to the card.
    ///
    /// It is true as soon as [`Server::stop`](crate::Server::stop) starts, and
    /// before the bridge answers a new session. A closed connection shows
    /// normally within 50 ms. A page that keeps the connection and does not
    /// read a reply loses it after 5 s.
    #[must_use]
    pub fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst) || self.stopped.load(Ordering::SeqCst)
    }

    /// Sends the answer. An answer after a cancel has no effect.
    pub fn send(self, answer: Answer) {
        // The connection can be gone already.
        let _ = self.answer.send(answer);
    }
}
