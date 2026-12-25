//! The dialogs of an `ePorezi` signature.

use std::rc::Rc;

use adw::prelude::*;
use gettextrs::{gettext, ngettext};
use gtk::{gio, glib};
use steel_bridge::{Purpose, SignRequest};

/// A PIN has 4 to 8 digits.
const PIN_LENGTH: std::ops::RangeInclusive<u16> = 4..=8;
/// A long document would freeze the window, so only its start shows.
const SHOWN_BYTES: usize = 50_000;

/// The question of one signature. `attempts` is `None` when another program is
/// logged in to the card, which hides the counter.
#[must_use]
pub fn pin_dialog(
    request: &SignRequest,
    attempts: Option<u8>,
    xml: &Rc<str>,
) -> (adw::AlertDialog, gtk::Entry) {
    let unknown = request.purpose == Purpose::Unknown;
    let dialog = adw::AlertDialog::builder()
        .heading(heading(&request.purpose))
        .body(body(request))
        .body_use_markup(true)
        .close_response("cancel")
        .build();
    dialog.add_responses(&[("cancel", &gettext("_Cancel")), ("sign", &gettext("_Sign"))]);
    dialog.set_response_enabled("sign", false);
    if !unknown {
        suggest_sign(&dialog);
    }

    let content = gtk::Box::new(gtk::Orientation::Vertical, 12);
    if unknown {
        content.append(&warning());
    }
    let name = gettext("PIN");
    let entry = pin_entry(&name);
    entry.set_placeholder_text(Some(&name));
    // Weak: the entry is a part of the dialog. A strong reference would keep
    // the dialog, the document and the name in memory for all time.
    entry.connect_changed(glib::clone!(
        #[weak]
        dialog,
        move |entry| {
            dialog.set_response_enabled("sign", PIN_LENGTH.contains(&entry.text_length()));
        }
    ));
    content.append(&entry);
    content.append(&attempts_label(
        attempts,
        &gettext("Another program is logged in to the card. Steel ends that login when you sign."),
    ));
    let show = gtk::Button::builder()
        .label(gettext("Show _Document"))
        .use_underline(true)
        .halign(gtk::Align::Center)
        .css_classes(["pill"])
        .build();
    content.append(&show);
    dialog.set_extra_child(Some(&content));
    dialog.set_focus(Some(if unknown {
        show.upcast_ref::<gtk::Widget>()
    } else {
        entry.upcast_ref()
    }));

    let document: Rc<std::cell::RefCell<Option<adw::Dialog>>> = Rc::default();
    let xml = Rc::clone(xml);
    let opened = Rc::clone(&document);
    show.connect_clicked(glib::clone!(
        #[weak]
        dialog,
        move |button| {
            let Some(window) = button.root().and_downcast::<gtk::Window>() else {
                return;
            };
            let view = document_dialog(&xml);
            view.present(Some(&window));
            opened.replace(Some(view));
            // The user saw what they sign.
            suggest_sign(&dialog);
        }
    ));
    dialog.connect_closed(move |_| {
        if let Some(view) = document.take() {
            view.force_close();
        }
    });
    (dialog, entry)
}

fn suggest_sign(dialog: &adw::AlertDialog) {
    dialog.set_response_appearance("sign", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("sign"));
}

fn heading(purpose: &Purpose) -> String {
    match purpose {
        Purpose::Login => gettext("Sign In to ePorezi?"),
        Purpose::TaxForm { .. } => gettext("Sign Tax Form?"),
        Purpose::Unknown => gettext("Sign Unknown Document?"),
    }
}

/// Markup. All text from the page and from the card is escaped.
fn body(request: &SignRequest) -> String {
    let portal = if request.origin.starts_with("https://test.") {
        gettext("The ePorezi test portal")
    } else {
        "ePorezi".to_owned()
    };
    let text = match &request.purpose {
        Purpose::Login => gettext("{portal} asks you to sign in with the certificate of {name}."),
        Purpose::TaxForm { name } => {
            gettext("{portal} asks you to sign {form} with the certificate of {name}.").replace(
                "{form}",
                &format!("<b>{}</b>", glib::markup_escape_text(name)),
            )
        }
        Purpose::Unknown => {
            gettext("{portal} asks you to sign a document with the certificate of {name}.")
        }
    };
    text.replace("{portal}", &glib::markup_escape_text(&portal))
        .replace("{name}", &glib::markup_escape_text(&request.holder))
}

fn warning() -> gtk::Box {
    let warning = gtk::Box::builder()
        .spacing(12)
        .css_classes(["unknown-warning"])
        .build();
    let icon = gtk::Image::from_icon_name("dialog-warning-symbolic");
    icon.set_valign(gtk::Align::Start);
    warning.append(&icon);
    warning.append(
        &gtk::Label::builder()
            .label(gettext(
                "Steel does not know this document. Read it before you sign. Your signature can be as binding as your handwritten one.",
            ))
            .wrap(true)
            .xalign(0.0)
            .hexpand(true)
            .build(),
    );
    warning
}

/// Digits only. The text is in locked memory, does not show and cannot be
/// copied. A screen reader gets `name`.
pub(crate) fn pin_entry(name: &str) -> gtk::Entry {
    let entry = gtk::Entry::builder()
        .buffer(&gtk::PasswordEntryBuffer::new())
        .visibility(false)
        .input_purpose(gtk::InputPurpose::Pin)
        .activates_default(true)
        .build();
    entry.update_property(&[gtk::accessible::Property::Label(name)]);
    // The text widget inside the entry takes the input.
    if let Some(text) = entry.delegate() {
        let length = entry.downgrade();
        text.connect_insert_text(move |text, new, _| {
            let used = length.upgrade().map_or(0, |entry| entry.text_length());
            let fits = usize::from(used) + new.len() <= usize::from(*PIN_LENGTH.end());
            if !fits || !new.bytes().all(|b| b.is_ascii_digit()) {
                text.stop_signal_emission_by_name("insert-text");
            }
        });
    }
    entry
}

/// `hidden` is the text for when another program is logged in to the card.
pub(crate) fn attempts_label(attempts: Option<u8>, hidden: &str) -> gtk::Label {
    let (text, style) = match attempts {
        Some(attempts) => {
            let style = match attempts {
                1 => "error",
                2 => "warning",
                _ => "dim-label",
            };
            (attempts_text(attempts), style)
        }
        None => (hidden.to_owned(), "warning"),
    };
    gtk::Label::builder()
        .label(text)
        .wrap(true)
        .justify(gtk::Justification::Center)
        .css_classes([style])
        .build()
}

pub(crate) fn attempts_text(attempts: u8) -> String {
    ngettext(
        "{n} attempt left before the card locks",
        "{n} attempts left before the card locks",
        attempts.into(),
    )
    .replace("{n}", &attempts.to_string())
}

/// The warning before the last attempt.
pub(crate) fn last_attempt() -> adw::AlertDialog {
    let dialog = adw::AlertDialog::builder()
        .heading(gettext("Last PIN Attempt"))
        .body(gettext(
            "If you enter a wrong PIN now, the card locks. Only the police (MUP) can unlock it.",
        ))
        .close_response("cancel")
        .default_response("cancel")
        .build();
    dialog.add_responses(&[
        ("cancel", &gettext("_Cancel")),
        ("continue", &gettext("C_ontinue")),
    ]);
    dialog.set_response_appearance("continue", adw::ResponseAppearance::Destructive);
    dialog
}

/// A warning that only the removal of the card ends.
pub(crate) fn warning_until_removed(heading: &str, body: &str) -> adw::AlertDialog {
    adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .can_close(false)
        .build()
}

/// A message that the user only closes.
pub(crate) fn message(heading: &str, body: &str) -> adw::AlertDialog {
    let dialog = adw::AlertDialog::builder()
        .heading(heading)
        .body(body)
        .close_response("close")
        .default_response("close")
        .build();
    dialog.add_response("close", &gettext("_Close"));
    dialog
}

/// The document that the signature covers, read only.
fn document_dialog(xml: &Rc<str>) -> adw::Dialog {
    let shown = &xml[..xml.floor_char_boundary(SHOWN_BYTES)];
    let text = gtk::TextView::builder()
        .editable(false)
        // Tab goes to the next control and does not stay in the text.
        .accepts_tab(false)
        .monospace(true)
        // A document can be one long line.
        .wrap_mode(gtk::WrapMode::Char)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    let buffer = text.buffer();
    buffer.set_text(shown);
    // A hyphen at the end of a line would look like a part of the document.
    let exact = gtk::TextTag::builder().insert_hyphens(false).build();
    buffer.tag_table().add(&exact);
    buffer.apply_tag(&exact, &buffer.start_iter(), &buffer.end_iter());
    text.update_property(&[gtk::accessible::Property::Label(&gettext("Document"))]);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&text)
        .vexpand(true)
        .build();
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&scroll));

    let save = gtk::Button::builder()
        .label(gettext("_Save…"))
        .use_underline(true)
        .build();
    save.connect_clicked(glib::clone!(
        #[strong]
        xml,
        #[weak]
        toasts,
        move |button| save_document(button, Rc::clone(&xml), toasts)
    ));
    let header = adw::HeaderBar::new();
    header.pack_start(&save);
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&header);
    if shown.len() < xml.len() {
        let note = adw::Banner::new(&gettext(
            "Only the start of the document shows. Save it to read all of it.",
        ));
        note.set_revealed(true);
        toolbar.add_top_bar(&note);
    }
    toolbar.set_content(Some(&toasts));
    adw::Dialog::builder()
        .title(gettext("Document"))
        .content_width(640)
        .content_height(560)
        .child(&toolbar)
        .build()
}

fn save_document(button: &gtk::Button, xml: Rc<str>, toasts: adw::ToastOverlay) {
    let window = button.root().and_downcast::<gtk::Window>();
    let chooser = gtk::FileDialog::builder()
        .initial_name("document.xml")
        .build();
    glib::spawn_future_local(async move {
        // An error here is the user who closed the file dialog.
        let Ok(file) = chooser.save_future(window.as_ref()).await else {
            return;
        };
        // The document has personal data, so only the user can read the file.
        let saved = file
            .replace_contents_future(
                xml.as_bytes().to_vec(),
                None,
                false,
                gio::FileCreateFlags::PRIVATE | gio::FileCreateFlags::REPLACE_DESTINATION,
            )
            .await;
        let message = match saved {
            Ok(_) => gettext("Document saved"),
            Err(_) => gettext("Could not save the document"),
        };
        toasts.add_toast(adw::Toast::new(&message));
    });
}
