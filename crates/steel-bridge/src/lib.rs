//! The ePorezi bridge: a local WebSocket server that does the work of the
//! `SmartBox` app, and the XML signature that the tax server accepts.
//!
//! The crate has no user interface and no card code. The caller gives a
//! [`Backend`] that lists the cards and signs.
//!
//! The PIN that the web page sends is dropped by the parser. No type of this
//! crate can hold it.

mod backend;
mod name;
mod protocol;
mod server;
mod xml;

pub use backend::{Answer, Backend, Failed, Purpose, Reply, SignRequest};
pub use server::{Config, Server};
