//! The WebSocket server on the loopback addresses.
//!
//! One thread accepts and each connection has one thread. A connection thread
//! wakes often, so that it can send the signature, see a disconnect during the
//! dialog and stop.

use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, TcpListener, TcpStream};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use tungstenite::handshake::server::{ErrorResponse, Request, Response};
use tungstenite::http::StatusCode;
use tungstenite::protocol::WebSocketConfig;
use tungstenite::{Error, Message, WebSocket};

use crate::Backend;
use crate::protocol::{self, Session, Shared};

/// The ports that the web page tries, in this order.
const PORTS: [u16; 3] = [17165, 20806, 65097];
const PRODUCTION_ORIGIN: &str = "https://eporezi.purs.gov.rs";
const TEST_ORIGIN: &str = "https://test.purs.gov.rs";

/// The page uses one connection. Browsers open a few more.
const MAX_CONNECTIONS: usize = 16;
/// The Base64 of the largest document, with the rest of the message.
const MAX_MESSAGE_BYTES: usize = 16 * 1024 * 1024;
const HANDSHAKE_TIMEOUT: Duration = Duration::from_secs(5);
const WRITE_TIMEOUT: Duration = Duration::from_secs(5);
const TICK: Duration = Duration::from_millis(50);

#[derive(Debug, Clone)]
pub struct Config {
    /// The server uses the first free port. 0 is any free port.
    pub ports: Vec<u16>,
    /// Permits the test portal of the tax administration.
    pub test_portal: bool,
}

impl Default for Config {
    fn default() -> Self {
        Self {
            ports: PORTS.to_vec(),
            test_portal: false,
        }
    }
}

/// A running bridge. It stops when the value is dropped.
#[derive(Debug)]
pub struct Server {
    port: u16,
    preferred: bool,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

impl Server {
    /// Listens on 127.0.0.1 and, when the computer has it, on `::1`.
    pub fn start(config: &Config, backend: Arc<dyn Backend>) -> io::Result<Self> {
        let (listeners, index) = bind(&config.ports)?;
        let port = listeners[0].local_addr()?.port();
        for listener in &listeners {
            listener.set_nonblocking(true)?;
        }
        let stop = Arc::new(AtomicBool::new(false));
        let context = Context {
            shared: Shared::new(backend),
            stop: Arc::clone(&stop),
            port,
            test_portal: config.test_portal,
        };
        let thread = thread::Builder::new()
            .name("steel-bridge".into())
            .spawn(move || accept(listeners, &context))?;
        log::debug!("the ePorezi bridge listens on port {port}");
        Ok(Self {
            port,
            preferred: index == 0,
            stop,
            thread: Some(thread),
        })
    }

    #[must_use]
    pub fn port(&self) -> u16 {
        self.port
    }

    /// False when another program has the first port of the list. The web page
    /// then reaches that program first.
    #[must_use]
    pub fn is_preferred_port(&self) -> bool {
        self.preferred
    }

    /// Ends all connections. The port is free when this returns.
    pub fn stop(self) {
        drop(self);
    }
}

impl Drop for Server {
    fn drop(&mut self) {
        self.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take()
            && thread.join().is_err()
        {
            log::error!("a thread of the ePorezi bridge failed");
        }
    }
}

/// The listeners and the position of their port in the list.
fn bind(ports: &[u16]) -> io::Result<(Vec<TcpListener>, usize)> {
    let mut failure = io::Error::new(ErrorKind::InvalidInput, "no port given");
    for (index, &port) in ports.iter().enumerate() {
        // The system can pick a port that another program uses on `::1`.
        let tries = if port == 0 { 8 } else { 1 };
        for _ in 0..tries {
            match bind_loopback(port) {
                Ok(listeners) => return Ok((listeners, index)),
                Err(error) => failure = error,
            }
        }
    }
    Err(failure)
}

fn bind_loopback(port: u16) -> io::Result<Vec<TcpListener>> {
    let v4 = TcpListener::bind((Ipv4Addr::LOCALHOST, port))?;
    let port = v4.local_addr()?.port();
    match TcpListener::bind((Ipv6Addr::LOCALHOST, port)) {
        Ok(v6) => Ok(vec![v4, v6]),
        // Another program would get the connections to `localhost`.
        Err(error) if error.kind() == ErrorKind::AddrInUse => Err(error),
        // No IPv6 on this computer.
        Err(_) => Ok(vec![v4]),
    }
}

struct Context {
    shared: Shared,
    stop: Arc<AtomicBool>,
    port: u16,
    test_portal: bool,
}

impl Context {
    /// The origin of a request that is permitted.
    fn origin(&self, request: &Request) -> Option<&'static str> {
        // A second header of the same name is never correct.
        let header = |name: &str| {
            let mut values = request.headers().get_all(name).iter();
            let value = values.next()?;
            values.next().is_none().then(|| value.to_str().ok())?
        };
        // Against DNS rebinding.
        let host = header("host")?;
        let port = self.port;
        let local = ["localhost", "127.0.0.1", "[::1]"]
            .iter()
            .any(|name| host.eq_ignore_ascii_case(&format!("{name}:{port}")));
        if !local {
            return None;
        }
        match header("origin")? {
            PRODUCTION_ORIGIN => Some(PRODUCTION_ORIGIN),
            TEST_ORIGIN if self.test_portal => Some(TEST_ORIGIN),
            _ => None,
        }
    }
}

/// Counts a connection while it runs.
struct Permit<'a>(&'a AtomicUsize);

impl<'a> Permit<'a> {
    fn take(active: &'a AtomicUsize) -> Option<Self> {
        // Only the accept thread adds.
        if active.load(Ordering::SeqCst) >= MAX_CONNECTIONS {
            return None;
        }
        active.fetch_add(1, Ordering::SeqCst);
        Some(Self(active))
    }
}

impl Drop for Permit<'_> {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn accept(listeners: Vec<TcpListener>, context: &Context) {
    let active = AtomicUsize::new(0);
    thread::scope(|scope| {
        while !context.stop.load(Ordering::SeqCst) {
            let mut idle = true;
            for listener in &listeners {
                let Ok((stream, _)) = listener.accept() else {
                    continue;
                };
                idle = false;
                // Without a permit the connection closes at once.
                let Some(permit) = Permit::take(&active) else {
                    continue;
                };
                let spawned = thread::Builder::new().spawn_scoped(scope, move || {
                    let _permit = permit;
                    connection(stream, context);
                });
                if spawned.is_err() {
                    log::warn!("cannot start a thread for a connection");
                }
            }
            if idle {
                thread::sleep(TICK);
            }
        }
        // Free the port before the connections end.
        drop(listeners);
    });
}

fn is_timeout(error: &io::Error) -> bool {
    matches!(error.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut)
}

/// The TCP stream with a limit on the time of the whole handshake. A client
/// that sends byte by byte cannot extend it.
struct Wire<'a> {
    stream: TcpStream,
    /// `None` after the handshake.
    deadline: Option<Instant>,
    stop: &'a AtomicBool,
}

impl Read for Wire<'_> {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        let Some(deadline) = self.deadline else {
            return self.stream.read(buffer);
        };
        loop {
            if Instant::now() >= deadline || self.stop.load(Ordering::SeqCst) {
                return Err(ErrorKind::ConnectionAborted.into());
            }
            match self.stream.read(buffer) {
                Err(error) if is_timeout(&error) => {}
                result => return result,
            }
        }
    }
}

impl Write for Wire<'_> {
    fn write(&mut self, buffer: &[u8]) -> io::Result<usize> {
        self.stream.write(buffer)
    }

    fn flush(&mut self) -> io::Result<()> {
        self.stream.flush()
    }
}

/// `None` when the client is not the web page or sends no request. Browsers
/// open such connections in advance, so this is no error.
fn handshake(stream: TcpStream, context: &Context) -> Option<(WebSocket<Wire<'_>>, &'static str)> {
    stream.set_nonblocking(false).ok()?;
    stream.set_read_timeout(Some(TICK)).ok()?;
    stream.set_write_timeout(Some(WRITE_TIMEOUT)).ok()?;
    let wire = Wire {
        stream,
        deadline: Some(Instant::now() + HANDSHAKE_TIMEOUT),
        stop: &context.stop,
    };
    let config = WebSocketConfig::default()
        .max_message_size(Some(MAX_MESSAGE_BYTES))
        .max_frame_size(Some(MAX_MESSAGE_BYTES));
    let mut origin = None;
    // The type of tungstenite gives the size of the error.
    #[allow(clippy::result_large_err)]
    let check = |request: &Request, response: Response| {
        origin = context.origin(request);
        if origin.is_some() {
            return Ok(response);
        }
        log::warn!("refused a WebSocket connection: wrong Origin or Host");
        let mut refusal = ErrorResponse::new(None);
        *refusal.status_mut() = StatusCode::FORBIDDEN;
        Err(refusal)
    };
    let mut socket = tungstenite::accept_hdr_with_config(wire, check, Some(config)).ok()?;
    socket.get_mut().deadline = None;
    Some((socket, origin?))
}

fn connection(stream: TcpStream, context: &Context) {
    let Some((mut socket, origin)) = handshake(stream, context) else {
        return;
    };
    let mut session = Session::new(&context.shared, origin.to_owned());
    if socket.send(Message::text(protocol::greeting())).is_err() {
        return;
    }
    while !context.stop.load(Ordering::SeqCst) {
        if let Some(reply) = session.poll()
            && socket.send(Message::text(reply)).is_err()
        {
            return;
        }
        match socket.read() {
            Ok(Message::Text(text)) => {
                if let Some(reply) = session.handle(&text)
                    && socket.send(Message::text(reply)).is_err()
                {
                    return;
                }
            }
            Ok(Message::Close(_)) => break,
            Ok(_) => {}
            Err(Error::Io(error)) if is_timeout(&error) => {}
            Err(_) => break,
        }
    }
    // Ends the dialog before the page sees the end.
    drop(session);
    // The other side can be gone already.
    let _ = socket.close(None);
    let _ = socket.flush();
}
