//! One signature, from the request of the page to the answer. The window shows
//! the dialogs and the worker does the card work.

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
use crate::signer::{CardEvent, Outcome, Request, SignJob};
use crate::worker::Message;

const NOTIFICATION: &str = "sign-request";

/// The signature state of one window.
#[derive(Debug, Default)]
pub(crate) struct Signing {
    current: RefCell<Option<Rc<Flow>>>,
    /// The message about the last signature.
    message: RefCell<Option<adw::AlertDialog>>,
    unknown: RefCell<Option<adw::Toast>>,
}

/// Why a signature ends before the PIN goes to the card.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stop {
    PageGone,
    CardRemoved,
}

#[derive(Debug, Default)]
struct Flow {
    stopped: Cell<Option<Stop>>,
    /// The dialog that waits for the user.
    dialog: RefCell<Option<adw::AlertDialog>>,
    /// The PIN is with the worker, so a dialog cannot stop the signature.
    signing: Cell<bool>,
}

impl Flow {
    fn stop(&self, reason: Stop) {
        if self.stopped.get().is_none() {
            self.stopped.set(Some(reason));
        }
        if let Some(dialog) = self.dialog.take() {
            dialog.force_close();
        }
    }

    /// The response of the user. "cancel" when the dialog closes in another
    /// way.
    async fn ask(&self, dialog: &adw::AlertDialog, window: &Window) -> glib::GString {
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

/// How a signature ends for the user.
enum Ending {
    Silent,
    Toast(String),
    Message(String, String),
}

/// The page asks for a signature. The bridge asks for one at a time.
pub(crate) fn start(window: &Window, request: SignRequest, reply: Box<dyn PageReply>) {
    let signing = window.signing();
    if let Some(message) = signing.message.take() {
        message.force_close();
    }
    let flow = Rc::new(Flow::default());
    if let Some(old) = signing.current.replace(Some(Rc::clone(&flow))) {
        old.stop(Stop::PageGone);
    }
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
            finish(&window, ending);
        }
    ));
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
    let watched = Rc::clone(flow);
    glib::spawn_future_local(async move {
        while let Ok(event) = card.recv().await {
            if matches!(event, CardEvent::Removed) && !watched.signing.get() {
                watched.stop(Stop::CardRemoved);
            }
        }
    });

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

    let (done, outcome) = async_channel::bounded(1);
    flow.signing.set(true);
    window.ask_worker(Message::Sign(Request::Sign(Box::new(SignJob {
        insertion,
        certificate: std::mem::take(&mut request.certificate),
        digest: request.digest,
        pin,
        last,
        reply,
        done,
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
            result: Err(error), ..
        }) => failure(&error),
        Err(_) => failure(&Error::CardRemoved),
    }
}

/// Ends a signature that the PIN never reached. The reply has no effect when
/// the page is gone.
fn stopped(stop: Stop, reply: Box<dyn PageReply>) -> Ending {
    reply.send(Answer::Failed);
    match stop {
        Stop::PageGone => Ending::Toast(page_stopped()),
        Stop::CardRemoved => removed(),
    }
}

fn page_stopped() -> String {
    gettext("The web page stopped the request. Nothing was signed.")
}

fn signed(purpose: &Purpose) -> String {
    match purpose {
        Purpose::Login => gettext("Signed in to ePorezi"),
        Purpose::TaxForm { name } => gettext("Signed: {name}").replace("{name}", name),
        Purpose::Unknown => gettext("Document signed"),
    }
}

fn locked() -> Ending {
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

/// The message for an error of the card.
fn failure(error: &Error) -> Ending {
    let (heading, body) = match error {
        Error::Locked | Error::WrongPin { attempts_left: 0 } => return locked(),
        Error::CardRemoved | Error::NoCard | Error::NoReader => return removed(),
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
        Error::ResetFailed(cause) => (
            gettext("Remove the Card Now"),
            not_reset(cause.as_deref()),
        ),
        _ => (
            gettext("Could Not Sign"),
            gettext(
                "Nothing was signed. Remove the card, insert it again and start again on the web page.",
            ),
        ),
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
    let advice = gettext(
        "The card did not reset. Until you remove it, other programs can sign without your PIN.",
    );
    format!("{what} {advice}")
}

fn plain_toast(title: &str) -> adw::Toast {
    adw::Toast::builder().title(title).use_markup(false).build()
}

fn finish(window: &Window, ending: Ending) {
    match ending {
        Ending::Silent => {}
        Ending::Toast(text) => window.add_toast(plain_toast(&text)),
        Ending::Message(heading, body) => {
            let message = pin_dialog::message(&heading, &body);
            window.signing().message.replace(Some(message.clone()));
            message.present(Some(window));
        }
    }
}
