//! The PIN change, the warning about the PIN attempts and the certificate
//! details, with the virtual card.

// The test modules take the helpers of their parent.
#![allow(clippy::wildcard_imports)]

use std::sync::atomic::Ordering;

use steel_bridge::Answer;
use steel_card::{Card, End, LastAttempt, Pin, Transport};
use steel_virtual_card::PIN;

use super::sign::{
    Desk, another_program, answer, button, close_message, closed, dialog, translated_attempts,
};
use super::*;

pub const TESTS: &[Test] = &[
    ("pin_change_row", row_states),
    ("pin_change", changes_the_pin),
    ("pin_change_entries", entries),
    ("pin_change_wrong_pin", wrong_pin),
    ("pin_change_last_attempt", last_attempt),
    ("pin_change_locked_card", locked_card),
    ("pin_change_card_removed", card_removed),
    ("pin_change_and_the_page", one_dialog_at_a_time),
    ("pin_change_unclear_end", unclear_end),
    ("pin_change_without_reset", no_reset),
    ("pin_change_unknown_without_reset", unknown_and_no_reset),
    ("pin_change_after_a_signature_without_reset", shared_warning),
    ("pin_change_warning_after_the_service_stops", service_stops),
    ("pin_change_replaced_card", replaced_card),
    ("pin_change_close_waits_for_the_reset", close_waits),
    ("pin_change_close_before_the_pin", close_before_the_pin),
    ("pin_attempts_warning", attempts_warning),
    ("pin_certificate_details", certificate_details),
    ("pin_screenshots", screenshots),
];

const NEW_PIN: &str = "87654321";
const WARNING: &str = "The browser does not warn you about this. Type your PIN with care.";
const LAST_WARNING: &str = "If you type a wrong PIN, also in the browser, the card locks and only the police (MUP) can unlock it. The browser does not warn you.";

fn row_of_change(window: &Window) -> Option<adw::ButtonRow> {
    let title = translated("_Change PIN…");
    all::<adw::ButtonRow>(window)
        .into_iter()
        .find(|row| row.title() == title && row.is_mapped())
}

/// A window on the Sign In view, when it has the certificates.
fn desk(application: &adw::Application, scenario: Scenario, width: i32, height: i32) -> Desk {
    on_sign_in(Desk::new(application, scenario, width, height))
}

fn on_sign_in(desk: Desk) -> Desk {
    view(&desk.window, "sign-in");
    wait_until("the certificates", || row_of_change(&desk.window).is_some());
    desk
}

/// Presses the row and waits for the dialog.
fn open_change(window: &Window) -> adw::AlertDialog {
    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    dialog(window, "Change PIN")
}

fn entries_of(dialog: &adw::AlertDialog) -> [gtk::Entry; 3] {
    all::<gtk::Entry>(dialog).try_into().expect("three entries")
}

fn fill(dialog: &adw::AlertDialog, pins: [&str; 3]) {
    for (entry, pin) in entries_of(dialog).iter().zip(pins) {
        entry.set_text(pin);
    }
}

fn submit(window: &Window, old: &str, new: &str) -> [gtk::Entry; 3] {
    let dialog = open_change(window);
    let entries = entries_of(&dialog);
    fill(&dialog, [old, new, new]);
    button(&dialog, "C_hange").emit_clicked();
    entries
}

fn message(window: &Window, heading: &str) -> String {
    dialog(window, heading).body().to_string()
}

/// True when the card accepts this PIN.
fn accepts(desk: &Desk, pin: &str) -> bool {
    let mut card = desk.card.lock().expect("no panic with the card");
    let pin = Pin::new(pin).expect("a PIN");
    Card::new(&mut *card)
        .verify_pin(&pin, LastAttempt::Refuse)
        .is_ok()
}

/// The title and the text of the warning row, when it shows.
fn warning(window: &Window) -> Option<(String, String)> {
    all::<adw::ActionRow>(window)
        .into_iter()
        .find(|row| {
            row.is_mapped()
                && (row.has_css_class("low-attempts") || row.has_css_class("last-attempt"))
        })
        .map(|row| {
            (
                row.title().to_string(),
                row.subtitle().unwrap_or_default().to_string(),
            )
        })
}

fn change_row_is_usable(window: &Window) -> bool {
    let enabled = window
        .lookup_action("change-pin")
        .expect("the action")
        .is_enabled();
    assert_eq!(
        row_of_change(window).expect("the row").is_sensitive(),
        enabled
    );
    enabled
}

fn row_states(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    assert!(change_row_is_usable(window));

    // Not while a signature runs.
    let answers = desk.login();
    let question = dialog(window, "Sign In to ePorezi?");
    assert!(!change_row_is_usable(window));
    button(&question, "_Cancel").emit_clicked();
    assert_eq!(answer(&answers), Answer::Cancelled);
    closed(window);
    assert!(change_row_is_usable(window));

    // Not without a card with certificates.
    let identity = |scenario| State::Card(read(DocumentKind::IdentityCard, scenario));
    for state in [
        State::NoReader,
        identity(Scenario::NoCertificates),
        State::Card(with_certificates(Certificates::Pending)),
        State::Card(with_certificates(Certificates::Unreadable)),
    ] {
        show(window, &state);
        assert!(row_of_change(window).is_none(), "{state:?}");
        assert!(
            !window
                .lookup_action("change-pin")
                .expect("the action")
                .is_enabled(),
            "{state:?}"
        );
    }
}

fn changes_the_pin(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let entries = submit(window, PIN, NEW_PIN);
    let changed = translated("PIN changed");
    wait_until("the toast", || shows(window, &changed));
    closed(window);
    for entry in entries {
        assert_eq!(entry.text_length(), 0, "a PIN stays in an entry");
    }
    // One VERIFY and one CHANGE, then a reset.
    assert_eq!(desk.pins(), 2);
    assert!(!desk.card.lock().expect("the card").is_verified());
    wait_until("the row", || change_row_is_usable(window));
    assert_eq!(warning(window), None);
    assert!(!accepts(&desk, PIN), "the old PIN works");
    assert!(accepts(&desk, NEW_PIN), "the new PIN does not work");
}

fn entries(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let dialog = open_change(window);
    let [current, new, again] = entries_of(&dialog);
    for entry in [&current, &new, &again] {
        assert!(!entry.property::<bool>("visibility"));
        assert_eq!(entry.input_purpose(), gtk::InputPurpose::Pin);
        let mut position = 0;
        entry.insert_text("12a4", &mut position);
        assert_eq!(entry.text_length(), 0, "a letter came in");
    }
    assert!(shows(window, &translated_attempts(3)));
    let short = translated("Each PIN needs at least 4 digits");
    let not_same = translated("The new PINs are not the same");
    let unchanged = translated("The new PIN is the same as the current PIN");
    let enabled = || dialog.is_response_enabled("change");
    let says = || [&short, &not_same, &unchanged].map(|text| shows(window, text));
    for (pins, expected) in [
        (["", "", ""], [false, false, false]),
        (["1234", "5678", ""], [false, false, false]),
        (["123", "5678", "5678"], [true, false, false]),
        (["1234", "567", "567"], [true, false, false]),
        (["1234", "5678", "8765"], [false, true, false]),
        (["1234", "1234", "1234"], [false, false, true]),
    ] {
        fill(&dialog, pins);
        pump(Duration::from_millis(60));
        assert!(!enabled());
        assert_eq!(says(), expected);
    }
    fill(&dialog, ["1234", "56789", "56789"]);
    pump(Duration::from_millis(60));
    assert!(enabled());
    assert_eq!(says(), [false, false, false]);
    button(&dialog, "_Cancel").emit_clicked();
    closed(window);
    wait_until("the row", || change_row_is_usable(window));
    for entry in [current, new, again] {
        assert_eq!(entry.text_length(), 0, "a PIN stays in an entry");
    }
    assert_eq!(desk.pins(), 0);
}

fn wrong_pin(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    submit(window, "0000", NEW_PIN);
    let expected = gettextrs::ngettext(
        "{n} attempt left before the card locks. The PIN did not change.",
        "{n} attempts left before the card locks. The PIN did not change.",
        2,
    );
    assert_eq!(message(window, "Wrong PIN"), expected.replace("{n}", "2"));
    // The page shows the new number, also behind the message.
    let row = (translated_attempts(2), translated(WARNING));
    wait_until("the warning", || warning(window) == Some(row.clone()));
    close_message(window, "Wrong PIN");
    pump(Duration::from_millis(300));
    assert_eq!(desk.pins(), 1, "not exactly one attempt");
    assert!(accepts(&desk, PIN), "the PIN changed");
}

fn last_attempt(application: &adw::Application) {
    let desk = desk(application, Scenario::OneAttemptLeft, 480, 720);
    let window = &desk.window;
    let row = (translated_attempts(1), translated(LAST_WARNING));
    assert_eq!(warning(window), Some(row));

    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    let question = dialog(window, "Last PIN Attempt");
    assert!(all::<gtk::Entry>(&question).is_empty());
    button(&question, "_Cancel").emit_clicked();
    closed(window);
    wait_until("the row", || change_row_is_usable(window));
    assert_eq!(desk.pins(), 0);

    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    button(&dialog(window, "Last PIN Attempt"), "C_ontinue").emit_clicked();
    let question = dialog(window, "Change PIN");
    assert!(shows(window, &translated_attempts(1)));
    assert_eq!(desk.pins(), 0);
    fill(&question, [PIN, NEW_PIN, NEW_PIN]);
    button(&question, "C_hange").emit_clicked();
    let changed = translated("PIN changed");
    wait_until("the toast", || shows(window, &changed));
    assert_eq!(desk.pins(), 2);
    // A correct PIN gives all attempts back.
    wait_until("no warning", || warning(window).is_none());
}

fn locked_card(application: &adw::Application) {
    let desk = desk(application, Scenario::Locked, 480, 720);
    let window = &desk.window;
    assert_eq!(
        warning(window).map(|row| row.0),
        Some(translated("The Card Is Locked"))
    );
    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    assert_eq!(
        message(window, "The Card Is Locked"),
        translated("There are no PIN attempts left. Only the police (MUP) can unlock the card.")
    );
    assert!(all::<gtk::Entry>(window).is_empty());
    close_message(window, "The Card Is Locked");
    assert_eq!(desk.pins(), 0);
}

fn card_removed(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let question = open_change(window);
    let entries = entries_of(&question);
    fill(&question, [PIN, NEW_PIN, NEW_PIN]);
    // Another card comes into the same reader.
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    desk.worker.send(inserted(READER));
    assert_eq!(
        message(window, "The Card Was Removed"),
        translated("The PIN did not change. Insert the card and try again.")
    );
    for entry in entries {
        assert_eq!(entry.text_length(), 0, "a PIN stays in an entry");
    }
    close_message(window, "The Card Was Removed");
    assert_eq!(desk.pins(), 0);
}

fn one_dialog_at_a_time(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let refused =
        translated("Steel refused a signature during the PIN change. Start again on the web page.");
    // Before the dialog is there, and while it is open.
    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    let early = desk.login();
    assert_eq!(early.try_recv(), Ok(Answer::Failed));
    let question = dialog(window, "Change PIN");
    fill(&question, [PIN, NEW_PIN, NEW_PIN]);
    let late = desk.login();
    assert_eq!(late.try_recv(), Ok(Answer::Failed));
    pump(Duration::from_millis(200));
    assert!(shows(window, &refused));
    assert_eq!(
        window.visible_dialog().and_downcast::<adw::AlertDialog>(),
        Some(question.clone()),
        "another dialog came"
    );
    assert_eq!(desk.pins(), 0);
    // The change goes on.
    button(&question, "C_hange").emit_clicked();
    wait_until("the PIN", || desk.pins() == 2);
    closed(window);
}

fn unclear_end(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    desk.hooks.lost_change.store(true, Ordering::SeqCst);
    let window = &desk.window;
    submit(window, PIN, NEW_PIN);
    assert_eq!(
        message(window, "PIN Change Not Confirmed"),
        translated(
            "The connection to the card broke during the change. Steel does not know which PIN is valid now. Next time, try the new PIN first. If it is wrong, use the old PIN."
        )
    );
    // Also a new request of the page does not cover the message.
    let answers = desk.login();
    assert_eq!(answers.try_recv(), Ok(Answer::Failed));
    close_message(window, "PIN Change Not Confirmed");
    pump(Duration::from_millis(300));
    assert_eq!(desk.pins(), 2, "a PIN command was sent again");
}

/// The warning is there, it cannot be closed and nothing reaches the card.
/// Then the card leaves, and the next card gets a PIN change again.
fn only_the_removal_ends(desk: &Desk, warning: &adw::AlertDialog) {
    let window = &desk.window;
    assert!(!warning.close(), "the warning closes");
    window.close();
    assert!(window.is_visible(), "the window closed with the warning");
    let commands = desk.card.lock().expect("the card").received().len();
    let answers = desk.login();
    assert_eq!(answers.try_recv(), Ok(Answer::Failed));
    WidgetExt::activate_action(window, "win.change-pin", None).expect("the action is on");
    pump(Duration::from_millis(300));
    assert_eq!(window.visible_dialog().as_ref(), Some(warning.upcast_ref()));
    assert_eq!(
        desk.card.lock().expect("the card").received().len(),
        commands
    );

    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    closed(window);
    desk.hooks.no_reset.store(false, Ordering::SeqCst);
    desk.worker.send(inserted(READER));
    view(window, "sign-in");
    wait_until("the row", || {
        row_of_change(window).is_some_and(|row| row.is_sensitive())
    });
}

fn no_reset(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    let window = &desk.window;
    let slow = desk.hooks.slow.lock().expect("no panic with the lock");
    submit(window, PIN, NEW_PIN);
    wait_until("the change", || desk.hooks.working.load(Ordering::SeqCst));
    // The user closes the window, and then the reset fails.
    window.close();
    drop(slow);
    let warning = dialog(window, "Remove the Card Now");
    assert!(window.is_visible(), "the window closed with the warning");
    assert!(warning.body().starts_with(&translated("The PIN changed.")));
    assert!(warning.body().contains(&translated(
        "The card did not reset. Until you remove it, other programs might sign without your PIN."
    )));
    assert_eq!(desk.pins(), 2);
    only_the_removal_ends(&desk, &warning);
}

/// The warning goes away with the card, but not the news that both PINs are
/// possible.
fn unknown_and_no_reset(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    desk.hooks.lost_change.store(true, Ordering::SeqCst);
    let window = &desk.window;
    submit(window, PIN, NEW_PIN);
    dialog(window, "Remove the Card Now");
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    let message = dialog(window, "PIN Change Not Confirmed");
    // A page cannot take it away.
    desk.hooks.no_reset.store(false, Ordering::SeqCst);
    desk.hooks.lost_change.store(false, Ordering::SeqCst);
    desk.worker.send(inserted(READER));
    wait_until("the row", || {
        row_of_change(window).is_some_and(|row| row.is_sensitive())
    });
    assert_eq!(desk.login().try_recv(), Ok(Answer::Failed));
    pump(Duration::from_millis(300));
    assert_eq!(window.visible_dialog().as_ref(), Some(message.upcast_ref()));
    assert!(message.close());
    closed(window);
    pump(Duration::from_millis(300));
    // Then the next login works.
    let _answers = desk.login();
    dialog(window, "Sign In to ePorezi?");
}

/// One warning for both: after a signature, the PIN change waits too.
fn shared_warning(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    let window = &desk.window;
    let answers = desk.login();
    let question = dialog(window, "Sign In to ePorezi?");
    all::<gtk::Entry>(&question)[0].set_text(PIN);
    button(&question, "_Sign").emit_clicked();
    assert_eq!(answer(&answers), Answer::Failed);
    let warning = dialog(window, "Remove the Card Now");
    assert_eq!(desk.pins(), 1);
    only_the_removal_ends(&desk, &warning);
}

/// The warning can be closed when the card service stops, and a click on the
/// row brings it back.
fn service_stops(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    let window = &desk.window;
    submit(window, PIN, NEW_PIN);
    let warning = dialog(window, "Remove the Card Now");
    desk.worker
        .send(Message::Reader(ReaderEvent::ServiceUnavailable));
    wait_until("the warning can close", || warning.can_close());
    assert!(warning.close());
    closed(window);
    // The service starts again, with the same card in the reader.
    desk.worker.send(inserted(READER));
    view(window, "sign-in");
    wait_until("the row", || {
        row_of_change(window).is_some_and(|row| row.is_sensitive())
    });
    let commands = desk.card.lock().expect("the card").received().len();
    assert!(WidgetExt::activate(
        &row_of_change(window).expect("the row")
    ));
    assert_eq!(dialog(window, "Remove the Card Now"), warning);
    assert!(all::<gtk::Entry>(&warning).is_empty());
    assert_eq!(
        desk.card.lock().expect("the card").received().len(),
        commands
    );
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    closed(window);
}

/// The card changed, and the window does not know it yet.
fn replaced_card(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let question = open_change(window);
    fill(&question, [PIN, NEW_PIN, NEW_PIN]);
    *desk.card.lock().expect("the card") = card(Scenario::Normal);
    button(&question, "C_hange").emit_clicked();
    assert_eq!(
        message(window, "The Card Was Changed"),
        translated("The PIN of no card changed. Try again.")
    );
    close_message(window, "The Card Was Changed");
    assert_eq!(desk.pins(), 0);
    assert!(accepts(&desk, PIN));
}

fn close_waits(application: &adw::Application) {
    // Quit and close wait for the reset, then the window closes by itself.
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let slow = desk.hooks.slow.lock().expect("no panic with the lock");
    submit(window, PIN, NEW_PIN);
    wait_until("the change", || desk.hooks.working.load(Ordering::SeqCst));
    application.activate_action("quit", None);
    window.close();
    pump(Duration::from_millis(300));
    assert!(window.is_visible(), "the window closed before the reset");
    drop(slow);
    wait_until("the window closes", || !window.is_visible());
    assert_eq!(desk.pins(), 2);
    assert!(!desk.card.lock().expect("the card").is_verified());

    // With a result that the user must read, the window stays.
    let desk = self::desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let slow = desk.hooks.slow.lock().expect("no panic with the lock");
    submit(window, PIN, NEW_PIN);
    wait_until("the change", || desk.hooks.working.load(Ordering::SeqCst));
    desk.hooks.lost_change.store(true, Ordering::SeqCst);
    window.close();
    drop(slow);
    dialog(window, "PIN Change Not Confirmed");
    assert!(window.is_visible(), "the window closed with the message");
    close_message(window, "PIN Change Not Confirmed");
    // Nothing of the change holds the window now.
    window.close();
    assert!(!window.is_visible(), "the window stays after the change");
}

fn close_before_the_pin(application: &adw::Application) {
    // The PINs wait for the card, which another program has.
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let question = open_change(window);
    fill(&question, [PIN, NEW_PIN, NEW_PIN]);
    let release = another_program(&desk.hooks.busy);
    button(&question, "C_hange").emit_clicked();
    pump(Duration::from_millis(200));
    window.close();
    assert!(!window.is_visible(), "close waits for the card");
    drop(release);
    pump(Duration::from_millis(500));
    assert_eq!(desk.pins(), 0);
    assert!(accepts(&desk, PIN));
}

/// A card with this number of wrong PINs behind it.
fn with_wrong_pins(number: u8) -> VirtualCard {
    let mut card = card(Scenario::Normal);
    for _ in 0..number {
        let pin = Pin::new("0000").expect("a PIN");
        let result = Card::new(&mut card).verify_pin(&pin, LastAttempt::Refuse);
        assert!(matches!(result, Err(Error::WrongPin { .. })));
    }
    card
}

fn attempts_warning(application: &adw::Application) {
    for (wrong, expected) in [
        (0, None),
        (1, Some((translated_attempts(2), WARNING, "low-attempts"))),
        (
            2,
            Some((translated_attempts(1), LAST_WARNING, "last-attempt")),
        ),
    ] {
        let desk = on_sign_in(Desk::with(application, with_wrong_pins(wrong), 480, 720));
        let window = &desk.window;
        let shown = expected
            .clone()
            .map(|(title, text, _)| (title, translated(text)));
        assert_eq!(warning(window), shown, "{wrong} wrong");
        if let Some((_, _, style)) = expected {
            assert!(
                all::<adw::ActionRow>(window)
                    .iter()
                    .any(|row| row.has_css_class(style))
            );
        }
        // The card goes away, and the warning with it.
        show(window, &State::NoReader);
        assert_eq!(warning(window), None);
        window.destroy();
    }
}

fn certificate_row(window: &Window, name: &str) -> adw::ActionRow {
    let title = translated(name);
    all::<adw::ActionRow>(window)
        .into_iter()
        .find(|row| row.is_mapped() && row.is_activatable() && row.title() == title)
        .unwrap_or_else(|| panic!("no row {name}"))
}

fn open_details(window: &Window, name: &str) -> adw::Dialog {
    assert!(WidgetExt::activate(&certificate_row(window, name)));
    wait_until("the details", || window.visible_dialog().is_some());
    pump(Duration::from_millis(100));
    window.visible_dialog().expect("the details")
}

fn certificate_details(application: &adw::Application) {
    let desk = desk(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    for (name, serial) in [("Login", "03 E9"), ("Signature", "03 EA")] {
        let details = open_details(window, name);
        assert_eq!(details.title(), translated("Certificate"));
        let rows: Vec<(String, String)> = all::<adw::ActionRow>(&details)
            .iter()
            .map(|row| {
                (
                    row.title().to_string(),
                    row.subtitle().unwrap_or_default().to_string(),
                )
            })
            .collect();
        let value = |label: &str| {
            let label = translated(label);
            rows.iter()
                .find(|row| row.0 == label)
                .unwrap_or_else(|| panic!("no {label}"))
                .1
                .clone()
        };
        assert!(value("Owner") == "Милица Петровић");
        assert!(value("Issuer") == "Милица Петровић");
        assert_eq!(value("Serial number"), serial);
        assert_eq!(value("Use"), translated(name));
        for label in ["Valid from", "Valid until"] {
            assert!(value(label).ends_with('.'), "{label}");
        }
        let fingerprint = value("SHA-256 fingerprint");
        assert_eq!(fingerprint.split(' ').count(), 32);
        for (tooltip, copied, text) in [
            ("Copy Serial Number", "Serial number copied", serial),
            ("Copy Fingerprint", "Fingerprint copied", &fingerprint),
        ] {
            let tooltip = translated(tooltip);
            all::<gtk::Button>(&details)
                .into_iter()
                .find(|b| b.tooltip_text().is_some_and(|t| t == tooltip))
                .expect("the copy button")
                .emit_clicked();
            let clipboard = glib::MainContext::default()
                .block_on(window.clipboard().read_text_future())
                .expect("the clipboard has text");
            assert!(clipboard.is_some_and(|c| c == text), "{tooltip}");
            // The toast is in the dialog, not behind it.
            let copied = translated(copied);
            wait_until("the toast", || {
                all::<gtk::Label>(&details)
                    .iter()
                    .any(|label| label.is_mapped() && label.text() == copied)
            });
        }
        details.force_close();
        closed(window);
    }

    // The details go away with the card.
    open_details(window, "Signature");
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    closed(window);
    assert!(!holds(window, "Милица"));
    assert_eq!(desk.pins(), 0);
}

/// The screenshots of one style and size.
struct Shots<'a> {
    application: &'a adw::Application,
    output: &'a Path,
    theme: &'static str,
    width: i32,
    height: i32,
}

impl Shots<'_> {
    fn desk(&self, card: VirtualCard) -> Desk {
        on_sign_in(Desk::with(self.application, card, self.width, self.height))
    }

    fn take(&self, window: &Window, name: &str) {
        let file = format!("{name}-{}-{}.png", self.theme, self.width);
        screenshot(window, &self.output.join(file));
    }

    /// The Sign In view, the details and the dialog with its entries.
    fn views(&self) {
        let desk = self.desk(card(Scenario::Normal));
        self.take(&desk.window, "sign-in-certificates");
        open_details(&desk.window, "Signature");
        self.take(&desk.window, "certificate-details");
        desk.window.destroy();

        let desk = self.desk(card(Scenario::Normal));
        let question = open_change(&desk.window);
        self.take(&desk.window, "change-empty");
        for (name, pins) in [
            ("change-short", ["1234", "567", "567"]),
            ("change-not-same", ["1234", "5678", "8765"]),
            ("change-unchanged", ["1234", "1234", "1234"]),
            ("change-ready", ["1234", "567890", "567890"]),
        ] {
            fill(&question, pins);
            self.take(&desk.window, name);
        }
        // Another card state comes, so the dialog closes.
        desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
            reader: READER.to_owned(),
        }));
        dialog(&desk.window, "The Card Was Removed");
        self.take(&desk.window, "change-removed");
        desk.window.destroy();

        let desk = self.desk(card(Scenario::LoginSurvivesSelection));
        {
            let mut card = desk.card.lock().expect("the card");
            card.transaction(End::Leave, &mut |channel| {
                let select = b"\x00\xA4\x04\x00\x0B\xA0\x00\x00\x00\x63PKCS-15";
                channel.transmit(select).expect("select");
                let verify = b"\x00\x20\x00\x80\x081234\0\0\0\0";
                channel.transmit(verify).expect("verify");
            })
            .expect("a transaction");
        }
        open_change(&desk.window);
        self.take(&desk.window, "change-other-program");
        desk.window.destroy();

        for (name, wrong) in [("sign-in-two-attempts", 1), ("sign-in-one-attempt", 2)] {
            let desk = self.desk(with_wrong_pins(wrong));
            self.take(&desk.window, name);
            desk.window.destroy();
        }

        let desk = self.desk(card(Scenario::OneAttemptLeft));
        assert!(WidgetExt::activate(
            &row_of_change(&desk.window).expect("the row")
        ));
        let question = dialog(&desk.window, "Last PIN Attempt");
        self.take(&desk.window, "change-last");
        button(&question, "C_ontinue").emit_clicked();
        dialog(&desk.window, "Change PIN");
        self.take(&desk.window, "change-last-entry");
        desk.window.destroy();
    }

    /// The messages.
    fn results(&self) {
        let desk = self.desk(card(Scenario::Locked));
        self.take(&desk.window, "sign-in-locked");
        assert!(WidgetExt::activate(
            &row_of_change(&desk.window).expect("the row")
        ));
        dialog(&desk.window, "The Card Is Locked");
        self.take(&desk.window, "change-locked");
        desk.window.destroy();

        for (name, old, heading) in [
            ("change-wrong", "0000", "Wrong PIN"),
            ("change-unconfirmed", PIN, "PIN Change Not Confirmed"),
            ("change-no-reset", PIN, "Remove the Card Now"),
            ("change-replaced", PIN, "The Card Was Changed"),
        ] {
            let desk = self.desk(card(Scenario::Normal));
            let lost = name == "change-unconfirmed";
            desk.hooks.lost_change.store(lost, Ordering::SeqCst);
            let no_reset = name == "change-no-reset";
            desk.hooks.no_reset.store(no_reset, Ordering::SeqCst);
            if name == "change-replaced" {
                *desk.card.lock().expect("the card") = card(Scenario::Normal);
            }
            submit(&desk.window, old, NEW_PIN);
            dialog(&desk.window, heading);
            self.take(&desk.window, name);
            desk.window.destroy();
        }

        let desk = self.desk(card(Scenario::Normal));
        submit(&desk.window, PIN, NEW_PIN);
        let changed = translated("PIN changed");
        wait_until("the toast", || shows(&desk.window, &changed));
        closed(&desk.window);
        self.take(&desk.window, "change-done");
        desk.window.destroy();
    }
}

fn screenshots(application: &adw::Application) {
    let output = PathBuf::from(
        std::env::var_os("STEEL_SCREENSHOTS").unwrap_or_else(|| "screenshots".into()),
    )
    .join(language());
    std::fs::create_dir_all(&output).expect("the directory is writable");
    let style = adw::StyleManager::default();
    for (theme, scheme) in [
        ("light", adw::ColorScheme::ForceLight),
        ("dark", adw::ColorScheme::ForceDark),
    ] {
        style.set_color_scheme(scheme);
        for (width, height) in [(360, 720), (1000, 700)] {
            let shots = Shots {
                application,
                output: &output,
                theme,
                width,
                height,
            };
            shots.views();
            shots.results();
        }
    }
    style.set_color_scheme(adw::ColorScheme::Default);
}
