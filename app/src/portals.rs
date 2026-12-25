//! The web portals of the Sign In view. `eUprava` comes later.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;

/// The address of the login page of a portal. `None` for an unknown name.
pub(crate) fn url(portal: &str, test_portal: bool) -> Option<&'static str> {
    match (portal, test_portal) {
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

/// How to sign in to `ePorezi`.
pub(crate) fn eporezi_help() -> adw::Dialog {
    let page = adw::PreferencesPage::new();
    let group = |title: &str, rows: &[(String, String)]| {
        let group = adw::PreferencesGroup::builder().title(title).build();
        for (title, subtitle) in rows {
            let row = adw::ActionRow::builder()
                .title(title)
                .subtitle(subtitle)
                .use_markup(false)
                .build();
            group.add(&row);
        }
        page.add(&group);
    };
    group(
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
    );
    group(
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
    );
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&page));
    adw::Dialog::builder()
        .title(gettext("ePorezi Help"))
        .content_width(460)
        .content_height(520)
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
    }
}
