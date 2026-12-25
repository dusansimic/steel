//! The application side of the `ePorezi` bridge. The bridge runs on its own
//! threads: card questions go to the worker and requests for the user go to
//! the window.

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::time::Duration;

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

/// How often a connection that waits for the worker looks if the bridge stops.
const TICK: Duration = Duration::from_millis(50);

/// The server, while it runs.
#[derive(Debug)]
pub(crate) struct Bridge {
    server: Server,
    stopping: Arc<AtomicBool>,
}

impl Bridge {
    pub(crate) fn port(&self) -> u16 {
        self.server.port()
    }
}

/// The drop of the server waits for the threads of the connections, on the
/// thread of the interface. So they must stop to wait for the worker first: it
/// can be blocked by another program that has the card.
impl Drop for Bridge {
    fn drop(&mut self) {
        // The server is a field, so it is dropped after this.
        self.stopping.store(true, Ordering::SeqCst);
    }
}

struct Cards {
    worker: Worker,
    page: async_channel::Sender<PageEvent>,
    stopping: Arc<AtomicBool>,
}

impl Cards {
    /// Waits for the answer of the worker, as long as the bridge runs.
    fn ask<T>(&self, request: impl FnOnce(Sender<T>) -> Request) -> Result<T, Failed> {
        let (answer, answered) = mpsc::channel();
        self.worker.send(Message::Sign(request(answer)));
        loop {
            match answered.recv_timeout(TICK) {
                Ok(answer) => return Ok(answer),
                Err(RecvTimeoutError::Timeout) if !self.stopping.load(Ordering::SeqCst) => {}
                Err(_) => return Err(Failed),
            }
        }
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
    Option<Bridge>,
    BridgeStatus,
    async_channel::Receiver<PageEvent>,
) {
    let (page, events) = async_channel::unbounded();
    let stopping = Arc::new(AtomicBool::new(false));
    let cards = Cards {
        worker,
        page,
        stopping: Arc::clone(&stopping),
    };
    let server = Server::start(config, Arc::new(cards));
    let status = match &server {
        Ok(server) if server.is_preferred_port() => BridgeStatus::Ready,
        Ok(_) => BridgeStatus::OtherPort,
        Err(error) => {
            gtk::glib::g_warning!("steel", "no ePorezi connection: {}", error.kind());
            BridgeStatus::Unavailable
        }
    };
    let bridge = server.ok().map(|server| Bridge { server, stopping });
    (bridge, status, events)
}
