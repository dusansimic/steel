//! One PIN change, from the row in the Sign In view to the result. The window
//! shows the dialogs and the worker does the card work. Each check of the PINs
//! is done before the card sees one of them.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use steel_card::{Error, LastAttempt, Pin};

use crate::signer::{CardEvent, ChangeJob, Request};
use crate::signing::{self, Ending, Flow, Stop};
use crate::worker::{Insertion, Message};
use crate::{Certificates, State, Window, pin_dialog};

/// The PIN change of one window, and its action `win.change-pin`.
#[derive(Debug)]
pub(crate) struct PinChange {
    action: gio::SimpleAction,
    /// A certificate (DER) of the card on the screen, when it has one. The card
    /// that gets the PINs must have it.
    card: RefCell<Option<Vec<u8>>>,
    current: RefCell<Option<Rc<Flow>>>,
}

impl Default for PinChange {
    fn default() -> Self {
        let action = gio::SimpleAction::new("change-pin", None);
        action.set_enabled(false);
        Self {
            action,
            card: RefCell::default(),
            current: RefCell::default(),
        }
    }
}

impl PinChange {
    pub(crate) fn add_actions(&self, window: &Window) {
        self.action.connect_activate(glib::clone!(
            #[weak]
            window,
            move |_, _| start(&window)
        ));
        window.add_action(&self.action);
    }

    pub(crate) fn show_state(&self, state: &State) {
        let certificate = match state {
            State::Card(data) => match &data.certificates {
                Certificates::Read { list, .. } => list.first().map(|c| c.der.clone()),
                Certificates::Pending | Certificates::Unreadable => None,
            },
            _ => None,
        };
        self.card.replace(certificate);
    }

    /// Only one change or signature at a time.
    pub(crate) fn update(&self, signing: bool) {
        self.action
            .set_enabled(self.card.borrow().is_some() && !signing && !self.is_active());
    }

    /// True from the click to the end of the last dialog.
    pub(crate) fn is_active(&self) -> bool {
        self.current.borrow().is_some()
    }

    pub(crate) fn flow(&self) -> Option<Rc<Flow>> {
        self.current.borrow().clone()
    }
}

fn start(window: &Window) {
    if signing::warns_again(window) {
        return;
    }
    // What the user sees now is what the change is about.
    let Some(certificate) = window.pin_change().card.borrow().clone() else {
        return;
    };
    let insertion = window.insertion();
    let flow = Rc::new(Flow::default());
    window.pin_change().current.replace(Some(Rc::clone(&flow)));
    window.update_pin_change();
    glib::spawn_future_local(glib::clone!(
        #[weak]
        window,
        async move {
            let ending = run(&window, &flow, insertion, certificate).await;
            flow.ended.set(true);
            let close = signing::closes_now(&window, &ending);
            match ending {
                // The change is active while its message is open, so no
                // signature covers it.
                Ending::Message(heading, body) => {
                    let message = pin_dialog::message(&heading, &body);
                    flow.ask(&message, &window).await;
                }
                ending => signing::finish(&window, ending),
            }
            window.pin_change().current.take();
            window.update_pin_change();
            if close {
                window.close();
            }
        }
    ));
}

async fn run(
    window: &Window,
    flow: &Rc<Flow>,
    insertion: Insertion,
    certificate: Vec<u8>,
) -> Ending {
    let (events, card) = async_channel::unbounded();
    window.ask_worker(Message::Sign(Request::ChangeAttempts { insertion, events }));
    let event = card.recv().await;
    if let Some(stop) = flow.stopped.get() {
        return stopped(stop);
    }
    let Ok(CardEvent::Attempts(_, attempts)) = event else {
        return removed();
    };
    let attempts = match attempts {
        Ok(0) => return signing::locked(),
        Ok(attempts) => Some(attempts),
        // A login, for example of the browser, hides the number.
        Err(Error::AlreadyVerified) => None,
        Err(error) => return failure(&error),
    };
    signing::watch_card(flow, card);

    let mut last = LastAttempt::Refuse;
    if attempts == Some(1) {
        let response = flow.ask(&pin_dialog::last_attempt(), window).await;
        if let Some(stop) = flow.stopped.get() {
            return stopped(stop);
        }
        if response != "continue" {
            return Ending::Silent;
        }
        last = LastAttempt::Confirmed;
    }

    let form = Form::new(attempts);
    let response = flow.ask(&form.dialog, window).await;
    let pins = (response == "change").then(|| form.check());
    // The PINs leave the entries in all cases.
    form.clear();
    if let Some(stop) = flow.stopped.get() {
        return stopped(stop);
    }
    // The button is off while the check fails.
    let Some(Ok((old, new))) = pins else {
        return Ending::Silent;
    };

    give_to_card(window, flow, insertion, certificate, old, new, last).await
}

/// Gives the PINs to the worker and waits until the card work is done.
async fn give_to_card(
    window: &Window,
    flow: &Flow,
    insertion: Insertion,
    certificate: Vec<u8>,
    old: Pin,
    new: Pin,
    last: LastAttempt,
) -> Ending {
    let (done, result) = async_channel::bounded(1);
    let (unreset, left) = async_channel::bounded(1);
    flow.with_worker.set(true);
    window.ask_worker(Message::Sign(Request::Change(Box::new(ChangeJob {
        insertion,
        certificate,
        old,
        new,
        last,
        gate: flow.gate.clone(),
        done,
        unreset,
    }))));
    let progress = signing::plain_toast(&gettext("Changing the PIN…"));
    progress.set_timeout(0);
    window.add_toast(progress.clone());
    let result = result.recv().await;
    progress.dismiss();
    match result {
        Ok(Ok(())) => Ending::Toast(gettext("PIN changed")),
        // The window closed before the PIN left.
        Ok(Err(Error::Pcsc(pcsc::Error::Cancelled))) => Ending::Silent,
        Ok(Err(Error::ResetFailed(cause))) => Ending::NotReset {
            body: not_reset(cause.as_deref()),
            left,
            after: matches!(cause.as_deref(), Some(Error::ChangeUnknown(_))).then(not_confirmed),
        },
        Ok(Err(error)) => failure(&error),
        // The worker ended without an answer, so nothing is known.
        Err(_) => Ending::Message(gettext("Remove the Card"), unknown()),
    }
}

/// Ends a change that the PINs never reached.
fn stopped(stop: Stop) -> Ending {
    match stop {
        Stop::CardChanged => changed(),
        Stop::WindowClosed => Ending::Silent,
        // A change has no page.
        Stop::CardRemoved | Stop::PageGone => removed(),
    }
}

/// Why the three entries cannot go to the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Problem {
    /// An entry is empty.
    Incomplete,
    Format,
    NotSame,
    Unchanged,
}

impl Problem {
    /// The message under the entries, and its style.
    fn message(self) -> (String, &'static str) {
        match self {
            Self::Incomplete => (String::new(), "dim-label"),
            Self::Format => (gettext("Each PIN needs at least 4 digits"), "dim-label"),
            Self::NotSame => (gettext("The new PINs are not the same"), "error"),
            Self::Unchanged => (
                gettext("The new PIN is the same as the current PIN"),
                "error",
            ),
        }
    }
}

/// The current and the new PIN, when the card can get them.
fn check(current: &str, new: &str, again: &str) -> Result<(Pin, Pin), Problem> {
    if current.is_empty() || new.is_empty() || again.is_empty() {
        return Err(Problem::Incomplete);
    }
    let pin = |text| Pin::new(text).map_err(|_| Problem::Format);
    let pins = (pin(current)?, pin(new)?);
    pin(again)?;
    if new != again {
        Err(Problem::NotSame)
    } else if new == current {
        Err(Problem::Unchanged)
    } else {
        Ok(pins)
    }
}

/// The dialog with the three entries.
struct Form {
    dialog: adw::AlertDialog,
    entries: [gtk::Entry; 3],
}

impl Form {
    fn new(attempts: Option<u8>) -> Self {
        let dialog = adw::AlertDialog::builder()
            .heading(gettext("Change PIN"))
            .body(gettext("A PIN has 4 to 8 digits."))
            .close_response("cancel")
            .default_response("change")
            .build();
        dialog.add_responses(&[
            ("cancel", &gettext("_Cancel")),
            ("change", &gettext("C_hange")),
        ]);
        dialog.set_response_appearance("change", adw::ResponseAppearance::Suggested);
        dialog.set_response_enabled("change", false);

        let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
        let entries = [
            gettext("Current PIN"),
            gettext("New PIN"),
            gettext("New PIN again"),
        ]
        .map(|name| {
            let entry = pin_dialog::pin_entry(&name);
            let label = gtk::Label::builder()
                .label(&name)
                .xalign(0.0)
                .wrap(true)
                .build();
            let field = gtk::Box::new(gtk::Orientation::Vertical, 6);
            field.append(&label);
            field.append(&entry);
            content.append(&field);
            entry
        });
        // It has its place also when it is empty, so the dialog does not jump.
        let message = gtk::Label::builder()
            .wrap(true)
            .justify(gtk::Justification::Center)
            .build();
        content.append(&message);
        content.append(&pin_dialog::attempts_label(
            attempts,
            &gettext(
                "Another program is logged in to the card. Steel ends that login when you change the PIN.",
            ),
        ));
        dialog.set_extra_child(Some(&content));
        dialog.set_focus(Some(&entries[0]));

        let form = Self { dialog, entries };
        // A screen reader gets an error one time.
        let told = Rc::new(Cell::new(false));
        for entry in &form.entries {
            // Weak: the dialog owns the entries, and they own the closure.
            let entries = form.entries.each_ref().map(gtk::Entry::downgrade);
            let dialog = form.dialog.downgrade();
            let message = message.clone();
            let told = Rc::clone(&told);
            entry.connect_changed(move |_| {
                let [Some(current), Some(new), Some(again)] =
                    entries.each_ref().map(glib::WeakRef::upgrade)
                else {
                    return;
                };
                let problem = check(&current.text(), &new.text(), &again.text()).err();
                let (text, style) = problem.unwrap_or(Problem::Incomplete).message();
                // The other messages only explain why the button is off. A
                // part of the new PIN is not an error while the user types.
                let typing = again.text().len() < new.text().len()
                    && new.text().starts_with(again.text().as_str());
                let error = style == "error" && !typing;
                if error && (!told.get() || message.label() != text) {
                    message.announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
                }
                told.set(error);
                message.set_label(&text);
                message.set_css_classes(&[style]);
                if let Some(dialog) = dialog.upgrade() {
                    dialog.set_response_enabled("change", problem.is_none());
                }
            });
        }
        form
    }

    fn check(&self) -> Result<(Pin, Pin), Problem> {
        let [current, new, again] = self.entries.each_ref().map(gtk::Entry::text);
        check(&current, &new, &again)
    }

    fn clear(&self) {
        for entry in &self.entries {
            entry.set_text("");
        }
    }
}

fn removed() -> Ending {
    Ending::Message(
        gettext("The Card Was Removed"),
        gettext("The PIN did not change. Insert the card and try again."),
    )
}

fn changed() -> Ending {
    Ending::Message(
        gettext("The Card Was Changed"),
        gettext("The PIN of no card changed. Try again."),
    )
}

fn unknown() -> String {
    gettext(
        "The connection to the card broke during the change. Steel does not know which PIN is valid now. Next time, try the new PIN first. If it is wrong, use the old PIN.",
    )
}

fn not_confirmed() -> (String, String) {
    (gettext("PIN Change Not Confirmed"), unknown())
}

/// The message for an error of the card.
fn failure(error: &Error) -> Ending {
    let (heading, body) = match error {
        Error::Locked | Error::WrongPin { attempts_left: 0 } => return signing::locked(),
        Error::CardRemoved | Error::NoCard | Error::NoReader => return removed(),
        Error::AnotherCard => return changed(),
        Error::WrongPin { attempts_left } => (
            gettext("Wrong PIN"),
            ngettext(
                "{n} attempt left before the card locks. The PIN did not change.",
                "{n} attempts left before the card locks. The PIN did not change.",
                (*attempts_left).into(),
            )
            .replace("{n}", &attempts_left.to_string()),
        ),
        Error::LastAttempt => (
            gettext("One PIN Attempt Left"),
            gettext("The PIN did not change. Try again to confirm the last attempt."),
        ),
        Error::CardReset | Error::AlreadyVerified | Error::Pcsc(pcsc::Error::SharingViolation) => (
            gettext("The Card Is in Use"),
            gettext("The PIN did not change. Close the other program and try again."),
        ),
        Error::ChangeUnknown(_) => not_confirmed(),
        _ => (
            gettext("Could Not Change the PIN"),
            gettext("The PIN did not change. Remove the card, insert it again and try again."),
        ),
    };
    Ending::Message(heading, body)
}

/// The card stayed logged in. `cause` is the error before that, if any.
fn not_reset(cause: Option<&Error>) -> String {
    let what = match cause {
        None => gettext("The PIN changed."),
        Some(Error::ChangeUnknown(_)) => unknown(),
        Some(Error::WrongPin { attempts_left }) => {
            let wrong = gettext("The PIN was wrong and did not change.");
            format!("{wrong} {}.", pin_dialog::attempts_text(*attempts_left))
        }
        Some(_) => gettext("The PIN did not change."),
    };
    signing::still_logged_in(&what)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_three_good_entries_reach_the_card() {
        let problem = |current, new, again| check(current, new, again).err();
        assert_eq!(problem("1234", "87654321", "87654321"), None);
        for (current, new, again, expected) in [
            ("", "5678", "5678", Problem::Incomplete),
            ("1234", "5678", "", Problem::Incomplete),
            ("123", "5678", "5678", Problem::Format),
            ("1234", "567", "567", Problem::Format),
            ("1234", "567a", "567a", Problem::Format),
            ("1234", "123456789", "123456789", Problem::Format),
            ("1234", "5678", "56", Problem::Format),
            ("1234", "5678", "8765", Problem::NotSame),
            ("1234", "5678", "56789", Problem::NotSame),
            ("1234", "1234", "1234", Problem::Unchanged),
        ] {
            assert_eq!(problem(current, new, again), Some(expected));
        }
    }

    #[test]
    fn only_an_unclear_end_says_that_the_new_pin_can_be_valid() {
        let body = |error| match failure(&error) {
            Ending::Message(_, body) => body,
            _ => panic!("no message"),
        };
        let lost = || Error::ChangeUnknown(Box::new(Error::CardRemoved));
        assert!(body(lost()).contains("new PIN first"));
        assert!(not_reset(Some(&lost())).contains("new PIN first"));
        assert!(not_reset(None).starts_with("The PIN changed."));
        assert!(not_reset(Some(&Error::AnotherCard)).starts_with("The PIN did not change."));
        for error in [
            Error::CardRemoved,
            Error::CardReset,
            Error::Malformed("x"),
            Error::WrongPin { attempts_left: 2 },
            Error::LastAttempt,
        ] {
            assert!(body(error).contains("did not change"));
        }
        assert!(body(Error::AnotherCard).contains("no card changed"));
    }
}
