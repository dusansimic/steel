//! The application side of the `ePorezi` bridge. The bridge runs on its own
//! threads: card questions go to the worker and requests for the user go to
//! the window.

use std::sync::Arc;
use std::sync::mpsc::{self, Sender};

use steel_bridge::{Answer, Backend, Config, Failed, Reply, Server, SignRequest};

use crate::signer::Request;
use crate::worker::{Message, Worker};

/// The way back to the page for one signature: the [`Reply`] of the bridge.
pub trait PageReply: Send {
    /// True when the page does not wait for the signature any more.
    fn is_cancelled(&self) -> bool;
    fn send(self: Box<Self>, answer: Answer);
}

impl PageReply for Reply {
    fn is_cancelled(&self) -> bool {
        Reply::is_cancelled(self)
    }

    fn send(self: Box<Self>, answer: Answer) {
        Reply::send(*self, answer);
    }
}

/// What the web page wants from the user.
pub(crate) enum PageEvent {
    Sign(Box<SignRequest>, Box<dyn PageReply>),
    Cancelled,
    Unknown(String),
}

/// What the Sign In view says about the connection.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BridgeStatus {
    Ready,
    /// Another program has the first port, so the page reaches it first.
    OtherPort,
    /// All ports are in use.
    Unavailable,
}

struct Cards {
    worker: Worker,
    page: async_channel::Sender<PageEvent>,
}

impl Cards {
    /// Waits for the answer of the worker.
    fn ask<T>(&self, request: impl FnOnce(Sender<T>) -> Request) -> Result<T, Failed> {
        let (answer, answered) = mpsc::channel();
        self.worker.send(Message::Sign(request(answer)));
        answered.recv().map_err(|_| Failed)
    }

    fn tell(&self, event: PageEvent) {
        // The window is gone only when the server stops too.
        let _ = self.page.send_blocking(event);
    }
}

impl Backend for Cards {
    fn terminals(&self) -> Result<Vec<String>, Failed> {
        self.ask(Request::Terminals)
    }

    fn certificates(&self, terminal: &str) -> Result<Vec<Vec<u8>>, Failed> {
        let reader = terminal.to_owned();
        self.ask(|answer| Request::Certificates { reader, answer })?
            .ok_or(Failed)
    }

    fn sign(&self, request: SignRequest, reply: Reply) {
        self.tell(PageEvent::Sign(Box::new(request), Box::new(reply)));
    }

    fn sign_cancelled(&self) {
        self.tell(PageEvent::Cancelled);
    }

    fn unknown_operation(&self, operation: &str) {
        self.tell(PageEvent::Unknown(operation.to_owned()));
    }
}

/// Starts the server. `None` when all ports are in use. The events end when
/// the server stops.
pub(crate) fn start(
    config: &Config,
    worker: Worker,
) -> (
    Option<Server>,
    BridgeStatus,
    async_channel::Receiver<PageEvent>,
) {
    let (page, events) = async_channel::unbounded();
    let server = Server::start(config, Arc::new(Cards { worker, page }));
    let status = match &server {
        Ok(server) if server.is_preferred_port() => BridgeStatus::Ready,
        Ok(_) => BridgeStatus::OtherPort,
        Err(error) => {
            gtk::glib::g_warning!("steel", "no ePorezi connection: {}", error.kind());
            BridgeStatus::Unavailable
        }
    };
    (server.ok(), status, events)
}
