//! One signature, from the request of the page to the answer. The window shows
//! the dialogs and the worker does the card work. The PIN change uses the same
//! [`Flow`], close rule and warning, and only one of the two runs at a time.

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use steel_bridge::{Answer, Purpose, SignRequest};
use steel_card::{Error, LastAttempt, Pin};

use crate::Window;
use crate::bridge::PageReply;
use crate::pin_dialog;
use crate::signer::{CardEvent, Outcome, PinGate, Request, SignJob};
use crate::worker::{Insertion, Message};

const NOTIFICATION: &str = "sign-request";

/// The signature state of one window.
#[derive(Debug, Default)]
pub(crate) struct Signing {
    current: RefCell<Option<Rc<Flow>>>,
    /// The message about the last signature.
    message: RefCell<Option<adw::AlertDialog>>,
    /// The warning about a card that did not reset. While it is there, nothing
    /// signs and no PIN changes.
    not_reset: RefCell<Option<adw::AlertDialog>>,
    /// A message is open that the user must read, so no signature covers it.
    must_read: Cell<bool>,
    /// The user closed the window while the card worked with the PIN.
    close_after: Cell<bool>,
    unknown: RefCell<Option<adw::Toast>>,
}

impl Signing {
    /// True from the request of the page to the end of the signature.
    pub(crate) fn is_active(&self) -> bool {
        self.current.borrow().is_some()
    }
}

/// Why a signature ends before the PIN goes to the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Stop {
    PageGone,
    CardRemoved,
    /// Another card is on the screen.
    CardChanged,
    WindowClosed,
}

#[derive(Debug, Default)]
pub(crate) struct Flow {
    pub(crate) stopped: Cell<Option<Stop>>,
    /// The dialog that waits for the user.
    dialog: RefCell<Option<adw::AlertDialog>>,
    pub(crate) gate: PinGate,
    /// The PIN is with the worker, so the card leaving the screen changes no
    /// dialog.
    pub(crate) with_worker: Cell<bool>,
    /// The card work is over, and only its message can still be there.
    pub(crate) ended: Cell<bool>,
}

impl Flow {
    /// Stops the PIN, unless it is on its way to the card already.
    pub(crate) fn stop(&self, reason: Stop) {
        self.gate.stop();
        if self.stopped.get().is_none() {
            self.stopped.set(Some(reason));
        }
        if let Some(dialog) = self.dialog.take() {
            dialog.force_close();
        }
    }

    /// The response of the user. "cancel" when the dialog closes in another
    /// way.
    pub(crate) async fn ask(&self, dialog: &adw::AlertDialog, window: &Window) -> glib::GString {
        let (sender, responses) = async_channel::bounded::<glib::GString>(1);
        let send = sender.clone();
        dialog.connect_response(None, move |_, response| {
            let _ = send.try_send(response.into());
        });
        dialog.connect_closed(move |_| {
            // A button closes the dialog before it gives its response.
            let sender = sender.clone();
            glib::idle_add_local_once(move || {
                let _ = sender.try_send("cancel".into());
            });
        });
        self.dialog.replace(Some(dialog.clone()));
        dialog.present(Some(window));
        let response = responses.recv().await;
        self.dialog.take();
        response.unwrap_or_else(|_| "cancel".into())
    }
}

/// How a signature or a PIN change ends for the user.
pub(crate) enum Ending {
    Silent,
    Toast(String),
    Message(String, String),
    /// The card did not reset. The channel closes when the card leaves.
    NotReset {
        body: String,
        left: async_channel::Receiver<()>,
        /// The heading and the body of a message that the user must still read
        /// when the card is gone, because the warning closes then.
        after: Option<(String, String)>,
    },
}

/// The page asks for a signature. The bridge asks for one at a time.
pub(crate) fn start(window: &Window, request: SignRequest, reply: Box<dyn PageReply>) {
    // Only one dialog at a time. The page gets the answer at once.
    if window.pin_change().is_active() || window.signing().must_read.get() {
        reply.send(Answer::Failed);
        window.add_toast(plain_toast(&gettext(
            "Steel refused a signature during the PIN change. Start again on the web page.",
        )));
        return;
    }
    let signing = window.signing();
    if warns_again(window) {
        reply.send(Answer::Failed);
        window.present();
        return;
    }
    // The page of the last request left. Its PIN can be on the card right now.
    let old = signing.current.borrow().clone();
    if let Some(old) = old {
        old.stop(Stop::PageGone);
        if old.gate.is_sent() {
            reply.send(Answer::Failed);
            return;
        }
    }
    if let Some(message) = signing.message.take() {
        message.force_close();
    }
    let flow = Rc::new(Flow::default());
    signing.current.replace(Some(Rc::clone(&flow)));
    window.update_pin_change();
    // The browser is in front, so the user must learn about the question.
    let application = window.application();
    if !window.is_active()
        && let Some(application) = &application
    {
        notify(application);
    }
    window.present();
    glib::spawn_future_local(glib::clone!(
        #[weak]
        window,
        async move {
            let ending = run(&window, &flow, request, reply).await;
            let signing = window.signing();
            let mut current = signing.current.borrow_mut();
            if current.as_ref().is_some_and(|c| Rc::ptr_eq(c, &flow)) {
                current.take();
                if let Some(application) = &application {
                    application.withdraw_notification(NOTIFICATION);
                }
            }
            drop(current);
            let close = closes_now(&window, &ending);
            finish(&window, ending);
            window.update_pin_change();
            if close {
                window.close();
            }
        }
    ));
}

/// True while a card did not reset. Nothing signs and no PIN changes then, and
/// the warning shows again if the user could close it.
pub(crate) fn warns_again(window: &Window) -> bool {
    let warning = window.signing().not_reset.borrow().clone();
    let Some(warning) = warning else {
        return false;
    };
    if warning.root().is_none() {
        warning.present(Some(window));
    }
    true
}

/// The window wants to close. False keeps it open: the card has the PIN, and
/// the process must not end before the reset. The window then closes by itself.
pub(crate) fn may_close(window: &Window) -> bool {
    let signing = window.signing();
    let flow = signing.current.borrow().clone();
    let flow = flow.or_else(|| window.pin_change().flow());
    let Some(flow) = flow.filter(|flow| !flow.ended.get()) else {
        return true;
    };
    flow.stop(Stop::WindowClosed);
    let sent = flow.gate.is_sent();
    signing.close_after.set(sent);
    !sent
}

/// Call it when the card work ends. True when the window waited for it and
/// `ending` has nothing that the user must read there.
pub(crate) fn closes_now(window: &Window, ending: &Ending) -> bool {
    window.signing().close_after.take() && matches!(ending, Ending::Silent | Ending::Toast(_))
}

/// The page stopped to wait.
pub(crate) fn cancel(window: &Window) {
    let flow = window.signing().current.borrow().clone();
    if let Some(flow) = flow {
        flow.stop(Stop::PageGone);
    }
}

/// The page asked for something that Steel does not know.
pub(crate) fn unknown_operation(window: &Window, operation: &str) {
    let toast = plain_toast(
        &gettext("ePorezi asked for something that Steel does not know ({operation})")
            .replace("{operation}", operation),
    );
    if let Some(old) = window.signing().unknown.replace(Some(toast.clone())) {
        old.dismiss();
    }
    window.add_toast(toast);
}

/// A notification without personal data.
fn notify(application: &gtk::Application) {
    let notification = gio::Notification::new(&gettext("ePorezi asks for your signature"));
    notification.set_body(Some(&gettext("Enter your PIN in Steel.")));
    notification.set_priority(gio::NotificationPriority::High);
    notification.set_default_action("app.show");
    application.send_notification(Some(NOTIFICATION), &notification);
}

async fn run(
    window: &Window,
    flow: &Rc<Flow>,
    mut request: SignRequest,
    reply: Box<dyn PageReply>,
) -> Ending {
    let (events, card) = async_channel::unbounded();
    window.ask_worker(Message::Sign(Request::Attempts {
        reader: request.terminal.clone(),
        certificate: request.certificate.clone(),
        events,
    }));
    let event = card.recv().await;
    if let Some(stop) = flow.stopped.get() {
        return stopped(stop, reply);
    }
    let Ok(CardEvent::Attempts(insertion, attempts)) = event else {
        return stopped(Stop::CardRemoved, reply);
    };
    let attempts = match attempts {
        Ok(0) => {
            reply.send(Answer::Failed);
            return locked();
        }
        Ok(attempts) => Some(attempts),
        // A login, for example of the browser, hides the number.
        Err(Error::AlreadyVerified) => None,
        Err(error) => {
            reply.send(Answer::Failed);
            return failure(&error);
        }
    };
    watch_card(flow, card);

    let mut last = LastAttempt::Refuse;
    if attempts == Some(1) {
        let response = flow.ask(&pin_dialog::last_attempt(), window).await;
        if let Some(stop) = flow.stopped.get() {
            return stopped(stop, reply);
        }
        if response != "continue" {
            reply.send(Answer::Cancelled);
            return Ending::Silent;
        }
        last = LastAttempt::Confirmed;
    }

    let xml: Rc<str> = std::mem::take(&mut request.xml).into();
    let (dialog, entry) = pin_dialog::pin_dialog(&request, attempts, &xml);
    let response = flow.ask(&dialog, window).await;
    let pin = (response == "sign").then(|| Pin::new(&entry.text()));
    // The PIN leaves the entry in all cases.
    entry.set_text("");
    if let Some(stop) = flow.stopped.get() {
        return stopped(stop, reply);
    }
    let pin = match pin {
        None => {
            reply.send(Answer::Cancelled);
            return Ending::Silent;
        }
        Some(Err(error)) => {
            reply.send(Answer::Failed);
            return failure(&error);
        }
        Some(Ok(pin)) => pin,
    };

    give_to_card(window, flow, request, insertion, pin, last, reply).await
}

/// Stops `flow` when its card leaves the screen before the PIN is with the
/// worker.
pub(crate) fn watch_card(flow: &Rc<Flow>, events: async_channel::Receiver<CardEvent>) {
    let flow = Rc::clone(flow);
    glib::spawn_future_local(async move {
        while let Ok(event) = events.recv().await {
            if let CardEvent::Left(error) = event
                && !flow.with_worker.get()
            {
                flow.stop(match error {
                    Error::AnotherCard => Stop::CardChanged,
                    _ => Stop::CardRemoved,
                });
            }
        }
    });
}

/// Gives the PIN to the worker and waits until the card work is done.
async fn give_to_card(
    window: &Window,
    flow: &Flow,
    request: SignRequest,
    insertion: Insertion,
    pin: Pin,
    last: LastAttempt,
    reply: Box<dyn PageReply>,
) -> Ending {
    let (done, outcome) = async_channel::bounded(1);
    let (unreset, left) = async_channel::bounded(1);
    flow.with_worker.set(true);
    window.ask_worker(Message::Sign(Request::Sign(Box::new(SignJob {
        insertion,
        certificate: request.certificate,
        digest: request.digest,
        pin,
        last,
        reply,
        gate: flow.gate.clone(),
        done,
        unreset,
    }))));
    let progress = plain_toast(&gettext("Signing…"));
    progress.set_timeout(0);
    window.add_toast(progress.clone());
    let outcome = outcome.recv().await;
    progress.dismiss();
    match outcome {
        Ok(Outcome {
            result: Ok(()),
            delivered: true,
        }) => Ending::Toast(signed(&request.purpose)),
        Ok(Outcome {
            result: Ok(()),
            delivered: false,
        }) => Ending::Toast(gettext("The web page closed before it got the signature.")),
        Ok(Outcome {
            result: Err(Error::Pcsc(pcsc::Error::Cancelled)),
            ..
        }) => Ending::Toast(page_stopped()),
        Ok(Outcome {
            result: Err(Error::ResetFailed(cause)),
            ..
        }) => Ending::NotReset {
            body: not_reset(cause.as_deref()),
            left,
            after: None,
        },
        Ok(Outcome {
            result: Err(error), ..
        }) => failure(&error),
        // The worker ended without an answer, so nothing is known.
        Err(_) => no_answer(),
    }
}

/// Ends a signature that the PIN never reached. The reply has no effect when
/// the page is gone.
fn stopped(stop: Stop, reply: Box<dyn PageReply>) -> Ending {
    reply.send(Answer::Failed);
    match stop {
        Stop::PageGone => Ending::Toast(page_stopped()),
        Stop::CardRemoved => removed(),
        Stop::CardChanged => changed(),
        Stop::WindowClosed => Ending::Silent,
    }
}

fn page_stopped() -> String {
    gettext("The web page stopped the request. Nothing was signed.")
}

fn signed(purpose: &Purpose) -> String {
    match purpose {
        // Steel does not see if the portal accepts the signature.
        Purpose::Login => gettext("Login signed. Continue on the web page."),
        Purpose::TaxForm { name } => gettext("Signed: {name}").replace("{name}", name),
        Purpose::Unknown => gettext("Document signed"),
    }
}

pub(crate) fn locked() -> Ending {
    Ending::Message(
        gettext("The Card Is Locked"),
        gettext("There are no PIN attempts left. Only the police (MUP) can unlock the card."),
    )
}

fn removed() -> Ending {
    Ending::Message(
        gettext("The Card Was Removed"),
        gettext("Nothing was signed. Insert the card and start again on the web page."),
    )
}

fn changed() -> Ending {
    Ending::Message(
        gettext("The Card Was Changed"),
        gettext("Nothing was signed. Start again on the web page."),
    )
}

fn could_not_sign() -> Ending {
    Ending::Message(
        gettext("Could Not Sign"),
        gettext(
            "Nothing was signed. Remove the card, insert it again and start again on the web page.",
        ),
    )
}

fn no_answer() -> Ending {
    Ending::Message(
        gettext("Remove the Card"),
        gettext("Steel does not know if the card signed. Check on the web page."),
    )
}

/// The message for an error of the card. No signature left the card.
fn failure(error: &Error) -> Ending {
    let (heading, body) = match error {
        Error::Locked | Error::WrongPin { attempts_left: 0 } => return locked(),
        Error::CardRemoved | Error::NoCard | Error::NoReader => return removed(),
        Error::AnotherCard => return changed(),
        Error::WrongPin { attempts_left } => (
            gettext("Wrong PIN"),
            ngettext(
                "{n} attempt left before the card locks. Nothing was signed. To try again, start again on the web page.",
                "{n} attempts left before the card locks. Nothing was signed. To try again, start again on the web page.",
                (*attempts_left).into(),
            )
            .replace("{n}", &attempts_left.to_string()),
        ),
        Error::LastAttempt => (
            gettext("One PIN Attempt Left"),
            gettext("Nothing was signed. Start again on the web page to confirm the last attempt."),
        ),
        Error::CardReset
        | Error::AlreadyVerified
        | Error::Pcsc(pcsc::Error::SharingViolation) => (
            gettext("The Card Is in Use"),
            gettext("Nothing was signed. Close the other program and start again on the web page."),
        ),
        _ => return could_not_sign(),
    };
    Ending::Message(heading, body)
}

/// The card stayed logged in. `cause` is the error before that, if any.
fn not_reset(cause: Option<&Error>) -> String {
    let what = match cause {
        None => gettext("The card signed, but Steel did not send the signature to ePorezi."),
        Some(Error::WrongPin { attempts_left }) => {
            let wrong = gettext("The PIN was wrong and nothing was signed.");
            format!("{wrong} {}.", pin_dialog::attempts_text(*attempts_left))
        }
        Some(_) => gettext("Nothing was signed."),
    };
    still_logged_in(&what)
}

/// `what` happened, and what a card that did not reset means.
pub(crate) fn still_logged_in(what: &str) -> String {
    let advice = gettext(
        "The card did not reset. Until you remove it, other programs might sign without your PIN.",
    );
    format!("{what} {advice}")
}

pub(crate) fn plain_toast(title: &str) -> adw::Toast {
    adw::Toast::builder().title(title).use_markup(false).build()
}

pub(crate) fn finish(window: &Window, ending: Ending) {
    match ending {
        Ending::Silent => {}
        Ending::Toast(text) => window.add_toast(plain_toast(&text)),
        Ending::Message(heading, body) => {
            let message = pin_dialog::message(&heading, &body);
            window.signing().message.replace(Some(message.clone()));
            message.present(Some(window));
        }
        Ending::NotReset { body, left, after } => {
            let warning = pin_dialog::warning_until_removed(&gettext("Remove the Card Now"), &body);
            window.signing().not_reset.replace(Some(warning.clone()));
            warning.present(Some(window));
            glib::spawn_future_local(glib::clone!(
                #[weak]
                window,
                async move {
                    // The worker drops the other end when the card leaves. When
                    // the service stops, nobody sees this, so the user must be
                    // able to close the window.
                    while left.recv().await.is_ok() {
                        warning.set_can_close(true);
                    }
                    warning.force_close();
                    window.signing().not_reset.take();
                    if let Some((heading, body)) = after {
                        let message = pin_dialog::message(&heading, &body);
                        window.signing().must_read.set(true);
                        Flow::default().ask(&message, &window).await;
                        window.signing().must_read.set(false);
                    }
                }
            ));
        }
    }
}
