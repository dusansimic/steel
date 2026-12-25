//! The web portals of the Sign In view.

use std::path::Path;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

/// The address of the login page of a portal. `None` for an unknown name.
pub(crate) fn url(portal: &str, test_portal: bool) -> Option<&'static str> {
    match (portal, test_portal) {
        ("euprava", _) => Some("https://euprava.gov.rs/prijava"),
        ("eporezi", false) => Some("https://eporezi.purs.gov.rs/user/login.html"),
        ("eporezi", true) => Some("https://test.purs.gov.rs/user/login.html"),
        _ => None,
    }
}

/// Opens the address in the default browser.
pub(crate) fn open(window: &impl IsA<gtk::Window>, url: &str) {
    let parent = window.clone().upcast::<gtk::Window>();
    gtk::UriLauncher::new(url).launch(Some(window), gio::Cancellable::NONE, move |result| {
        if result.is_err() {
            let message = gettext("Could not open the browser").to_variant();
            // The window is there, because it opened the address.
            let _ = WidgetExt::activate_action(&parent, "win.toast", Some(&message));
        }
    });
}

/// How to sign in to `eUprava`. `module` is the installed module.
pub(crate) fn euprava_help(module: &Path) -> adw::Dialog {
    let page = adw::PreferencesPage::new();
    page.add(&group(
        &gettext("Sign In"),
        &[
            (
                gettext("Choose “Qualified certificate” on the Page"),
                gettext("Then choose your login certificate and type your PIN. Firefox asks for the PIN first and calls it a password."),
            ),
            (
                gettext("Restart the Browser"),
                gettext(
                    "Do this one time after the installation. Steel does not have to stay open.",
                ),
            ),
            (
                gettext("Remove the Card After the Login"),
                gettext("Until then, other programs can use your card without the PIN."),
            ),
            (
                gettext("The Browser Does Not Warn Before the Last PIN Attempt"),
                gettext("The Sign In view of Steel warns you when few attempts are left."),
            ),
        ],
    ));
    page.add(&group(
        &gettext("If It Does Not Work"),
        &[(
            gettext("Browsers From Flathub or the Snap Store"),
            gettext(
                "Firefox and Chrome from there cannot use the card. Use the browser package of your distribution.",
            ),
        )],
    ));
    page.add(&commands(module));
    dialog(&gettext("eUprava Help"), &page, 600)
}

/// How to sign in to `ePorezi`.
pub(crate) fn eporezi_help() -> adw::Dialog {
    let page = adw::PreferencesPage::new();
    page.add(&group(
        &gettext("Sign In"),
        &[
            (
                gettext("Keep Steel Open"),
                gettext("The page talks to Steel while its window is open."),
            ),
            (
                gettext("Choose “SmartBox” on the Page"),
                gettext("Leave the PIN field empty. Steel asks for your PIN."),
            ),
        ],
    ));
    page.add(&group(
        &gettext("If It Does Not Work"),
        &[
            (
                gettext("Chromium and Chrome"),
                gettext(
                    "The browser asks for permission to connect to the local network or to this device. Choose “Allow”.",
                ),
            ),
            (
                gettext("First Registration"),
                gettext("It can still need an old Java applet. Steel cannot do that."),
            ),
        ],
    ));
    dialog(&gettext("ePorezi Help"), &page, 520)
}

fn group(title: &str, rows: &[(String, String)]) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder().title(title).build();
    for (title, subtitle) in rows {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(title)
            .subtitle(subtitle)
            .build();
        group.add(&row);
    }
    group
}

/// The commands that add the module to a browser, for distributions that do
/// not load the modules of p11-kit.
fn commands(module: &Path) -> adw::PreferencesGroup {
    let group = adw::PreferencesGroup::builder()
        .title(gettext("Other Distributions Than Fedora"))
        .description(gettext(
            "If the browser shows no certificate, close it and run one command in a terminal. The program modutil is in the package nss-tools or libnss3-tools.",
        ))
        .build();
    let module = glib::shell_quote(module);
    let module = module.to_string_lossy();
    for (browser, script) in [
        (gettext("Chromium and Chrome"), CHROMIUM_COMMAND),
        ("Firefox".to_owned(), FIREFOX_COMMAND),
    ] {
        let command = format!("sh -c '{script}' sh {module}");
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&browser)
            .subtitle_selectable(true)
            .css_classes(["property", "command"])
            .build();
        // A command is not markup. In the builder, the text would be read
        // before the row knows that.
        row.set_subtitle(&command);
        let label = gettext("Copy Command");
        let button = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(&label)
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&label)]);
        button.connect_clicked(move |button| {
            button.clipboard().set_text(&command);
            let message = gettext("Command copied").to_variant();
            // The window shows the toast. The dialog is in it.
            let _ = button.activate_action("win.toast", Some(&message));
        });
        row.add_suffix(&button);
        group.add(&row);
    }
    group
}

/// Chromium keeps its certificates in `~/.pki/nssdb`, and a new installation in
/// the data directory of the user.
const CHROMIUM_COMMAND: &str = r#"db="$HOME/.pki/nssdb"; [ -d "$db" ] || db="${XDG_DATA_HOME:-$HOME/.local/share}/pki/nssdb"; modutil -force -dbdir "sql:$db" -add Steel -libfile "$1""#;

/// Each profile of Firefox has its own certificates. Firefox 147 and newer
/// makes new profiles in `~/.config`.
const FIREFOX_COMMAND: &str = r#"found=; failed=0; for db in "$HOME"/.mozilla/firefox/*/cert9.db "${XDG_CONFIG_HOME:-$HOME/.config}"/mozilla/firefox/*/cert9.db; do [ -f "$db" ] || continue; found=1; modutil -force -dbdir "sql:${db%/cert9.db}" -add Steel -libfile "$1" || failed=1; done; [ "$found" ] || { echo "No Firefox profile found" >&2; exit 1; }; exit "$failed""#;

fn dialog(title: &str, page: &adw::PreferencesPage, height: i32) -> adw::Dialog {
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(page));
    adw::Dialog::builder()
        .title(title)
        .content_width(460)
        .content_height(height)
        .child(&toolbar)
        .build()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_test_portal_has_its_own_page() {
        assert_eq!(
            url("eporezi", false),
            Some("https://eporezi.purs.gov.rs/user/login.html")
        );
        assert_eq!(
            url("eporezi", true),
            Some("https://test.purs.gov.rs/user/login.html")
        );
        assert_eq!(url("unknown", false), None);
        assert_eq!(url("euprava", true), url("euprava", false));
    }
}
