//! Steel shows the data of a Serbian ID card.
//!
//! One worker thread owns the card. It sends a [`State`] for each change, and
//! the window is a function of the last state.
//!
//! The window also serves the `ePorezi` bridge while it is open. The bridge asks
//! the worker about the cards and the user about each signature.
//!
//! For eUprava the browser loads a PKCS#11 module. Steel only installs it.

// The `imp` modules of gtk-rs take the imports of their parent.
#![allow(clippy::wildcard_imports)]

mod about;
mod application;
mod bridge;
mod browser;
mod browser_support;
mod card_page;
mod card_picture;
mod certificate_dialog;
#[cfg(feature = "demo")]
pub mod demo;
mod export;
mod menu_names;
pub mod photo;
mod pin_change;
mod pin_dialog;
mod portals;
mod present;
mod reader_art;
mod sheet;
mod sign_in_page;
mod signer;
mod signing;
mod state;
mod window;
mod window_state;
pub mod worker;

pub use application::{APP_ID, application, init, run};
pub use bridge::{BridgeStatus, PageReply};
pub use browser_support::{BrowserSupport, Status as BrowserStatus};
/// For the interface tests, which check that a closed dialog leaves the memory.
#[doc(hidden)]
pub use pin_dialog::pin_dialog;
pub use sheet::Sheet;
pub use state::{CardData, Certificates, Failure, Photo, State};
pub use window::Window;

use std::cell::Cell;
use std::rc::Rc;

use gtk::glib;
use gtk::prelude::*;

/// Tells a screen reader `text`. GTK drops an announcement of a widget that is
/// not on the screen, so the window says it.
fn announce(
    widget: &impl IsA<gtk::Widget>,
    text: &str,
    priority: gtk::AccessibleAnnouncementPriority,
) {
    let Some(window) = widget.root() else {
        return;
    };
    if window.is_mapped() {
        window.announce(text, priority);
        return;
    }
    // A change before the window shows, such as a busy port at the start.
    let handler = Rc::new(Cell::new(None));
    let once = Rc::clone(&handler);
    let text = text.to_owned();
    handler.set(Some(window.connect_map(move |window| {
        if let Some(handler) = once.take() {
            window.disconnect(handler);
            let text = text.clone();
            glib::idle_add_local_once(glib::clone!(
                #[weak]
                window,
                move || window.announce(&text, priority)
            ));
        }
    })));
}

/// False when the user asks for less motion.
fn motion_allowed(widget: &impl IsA<gtk::Widget>) -> bool {
    let settings = widget.settings();
    settings.is_gtk_enable_animations()
        && settings.gtk_interface_reduced_motion() != gtk::ReducedMotion::Reduce
}
