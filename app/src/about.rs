//! The About dialog, with the licences of the projects that are in Steel.

use adw::prelude::*;
use gettextrs::gettext;

use crate::APP_ID;

const WEBSITE: &str = "https://github.com/dusansimic/steel";
/// The complete notices. `mise run licences` makes the file.
const NOTICES: &str = include_str!("../../data/licences.txt");
/// Not an address of the web: the dialog shows `NOTICES` itself.
const NOTICES_LINK: &str = "steel:licences";

pub(crate) fn about_dialog() -> adw::AboutDialog {
    let about = adw::AboutDialog::builder()
        .application_name("Steel")
        .application_icon(APP_ID)
        .version(env!("CARGO_PKG_VERSION"))
        .developer_name("Dušan Simić")
        .developers(["Dušan Simić"])
        // The names of the translators of the current language.
        .translator_credits(gettext("translator-credits"))
        .copyright("© 2026 Dušan Simić")
        // BSD 2-Clause.
        .license_type(gtk::License::Bsd)
        .website(WEBSITE)
        .issue_url(format!("{WEBSITE}/issues"))
        .build();
    about.add_link(&gettext("_Licences of Other Software"), NOTICES_LINK);
    about.connect_activate_link(|about, link| {
        if link != NOTICES_LINK {
            return false;
        }
        notices_dialog().present(Some(about));
        true
    });
    add_legal_sections(&about);
    about
}

/// The legal page names the main projects. All notices together are too long
/// for its labels, so a row under "Details" opens them in their own dialog. A
/// link in a label of GTK has no name for screen readers.
fn add_legal_sections(about: &adw::AboutDialog) {
    about.add_legal_section(
        &gettext("Code From Other Projects"),
        Some(
            "© 2023–2026 Nikola Ubavić (Baš Čelik)\n\
             © 2026 Vahid Zekic (Chitach)\n\
             © 2026 Vladimir Babić (eKarta)\n\
             © 2026 Semyon Ivanov (epoxy)",
        ),
        gtk::License::MitX11,
        None,
    );
    about.add_legal_section(
        "srb-id-pkcs11",
        None,
        gtk::License::Custom,
        Some(&gettext(
            "The browser module is in the public domain (the Unlicense).",
        )),
    );
    about.add_legal_section(
        "pcsc-z, base-z, Zig",
        Some("© Nana Kofi Ohene-Adu\n© Zig contributors"),
        gtk::License::MitX11,
        None,
    );
    about.add_legal_section(
        "PCSC lite",
        Some("© David Corcoran, Ludovic Rousseau"),
        gtk::License::Bsd3,
        None,
    );
    about.add_legal_section(
        &gettext("Rust Libraries"),
        None,
        gtk::License::Custom,
        Some(&gettext(
            "Steel contains the Rust standard library and libraries such as gtk-rs and tungstenite. Their licences and copyright notices are under “Details”.",
        )),
    );
}

/// A text view, because a label is slow with a text of this length.
fn notices_dialog() -> adw::Dialog {
    let title = gettext("Licences of Other Software");
    let text = gtk::TextView::builder()
        .editable(false)
        .cursor_visible(false)
        // Tab goes to the next control and does not stay in the text.
        .accepts_tab(false)
        .monospace(true)
        .wrap_mode(gtk::WrapMode::WordChar)
        .top_margin(12)
        .bottom_margin(12)
        .left_margin(12)
        .right_margin(12)
        .build();
    text.buffer().set_text(NOTICES);
    text.update_property(&[gtk::accessible::Property::Label(&title)]);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&text)
        .vexpand(true)
        .build();
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&scroll));
    let dialog = adw::Dialog::builder()
        .title(title)
        .content_width(640)
        .content_height(560)
        .child(&toolbar)
        .build();
    // The arrow keys scroll the text at once.
    dialog.set_focus(Some(&text));
    dialog
}
