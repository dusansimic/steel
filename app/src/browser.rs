//! The row "Browser support": its actions and its dialogs. The files are in
//! `browser_support.rs`.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::Path;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::browser_support::{BrowserSupport, InstallError, Status};
use crate::{Window, portals};

#[derive(Debug, Default)]
pub(crate) struct Browser {
    /// `None` until the application gives the paths.
    support: RefCell<Option<BrowserSupport>>,
    /// The user opened `eUprava` without the support, so Steel does not ask
    /// again.
    declined: Cell<bool>,
}

pub(crate) fn add_actions(window: &Window) {
    let action = |name, run: fn(&Window)| {
        gio::ActionEntry::builder(name)
            .activate(move |window: &Window, _, _| run(window))
            .build()
    };
    window.add_action_entries([
        action("install-browser-support", |window| {
            if install(window, false) {
                restart_browser(window);
            }
        }),
        action("remove-browser-support", remove),
        action("euprava-help", help),
    ]);
    // Another program can change the files while Steel is not in front.
    window.connect_is_active_notify(|window| {
        if window.is_active() {
            refresh(window);
        }
    });
}

pub(crate) fn set(window: &Window, support: BrowserSupport) {
    window.browser().support.replace(Some(support));
    refresh(window);
}

fn support(window: &Window) -> Option<BrowserSupport> {
    window.browser().support.borrow().clone()
}

fn refresh(window: &Window) {
    if let Some(support) = support(window) {
        window.show_browser(support.status(), support.can_remove());
    }
}

/// Opens the login page. Without the browser support, asks first.
pub(crate) fn open_euprava(window: &Window, url: &'static str) {
    let missing = support(window).filter(|s| s.status() == Status::NotInstalled);
    let Some(support) = missing.filter(|_| !window.browser().declined.get()) else {
        portals::open(window, url);
        return;
    };
    let dialog = adw::AlertDialog::new(
        Some(&gettext("Install Browser Support?")),
        Some(&gettext(
            "The browser needs it to use your card for eUprava. Steel writes two files in your home folder. An administrator password is not necessary.",
        )),
    );
    dialog.set_extra_child(Some(&files(&support)));
    dialog.add_responses(&[
        ("cancel", &gettext("_Cancel")),
        ("open", &gettext("Open _Without It")),
        ("install", &gettext("_Install and Open")),
    ]);
    dialog.set_response_appearance("install", adw::ResponseAppearance::Suggested);
    dialog.set_default_response(Some("install"));
    dialog.set_close_response("cancel");
    dialog.connect_response(
        None,
        glib::clone!(
            #[weak]
            window,
            move |_, response| match response {
                "install" if install(&window, false) => {
                    portals::open(&window, url);
                    restart_browser(&window);
                }
                "open" => {
                    window.browser().declined.set(true);
                    portals::open(&window, url);
                }
                _ => {}
            }
        ),
    );
    dialog.present(Some(window));
}

/// The two files, with the reason for each one.
fn files(support: &BrowserSupport) -> gtk::ListBox {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for (reason, path) in [
        (gettext("Reads your card"), support.library()),
        (gettext("Tells the browser about it"), support.config()),
    ] {
        let row = adw::ActionRow::builder()
            .use_markup(false)
            .title(&reason)
            .css_classes(["property"])
            .build();
        // A path is not markup. In the builder, the text would be read before
        // the row knows that.
        row.set_subtitle(&support.short(&path));
        list.append(&row);
    }
    list
}

/// Installs or updates the files. False when Steel did not write them.
fn install(window: &Window, replace_foreign: bool) -> bool {
    let Some(support) = support(window) else {
        return false;
    };
    let result = support.install(replace_foreign);
    refresh(window);
    match result {
        Ok(()) => true,
        Err(InstallError::Foreign) => {
            ask_to_replace(window, &support);
            false
        }
        Err(InstallError::Io(path, error)) => {
            failed(
                window,
                &gettext("Could Not Install Browser Support"),
                &support.short(&path),
                &error,
            );
            false
        }
    }
}

fn ask_to_replace(window: &Window, support: &BrowserSupport) {
    let body = gettext(
        "Steel did not write {file}, or someone changed it. If you replace the file, its settings are lost.",
    )
    .replace("{file}", &support.short(&support.config()));
    let dialog = adw::AlertDialog::new(Some(&gettext("Replace the File?")), Some(&body));
    dialog.add_responses(&[
        ("cancel", &gettext("_Cancel")),
        ("replace", &gettext("_Replace")),
    ]);
    dialog.set_response_appearance("replace", adw::ResponseAppearance::Destructive);
    dialog.set_default_response(Some("cancel"));
    dialog.set_close_response("cancel");
    dialog.connect_response(
        Some("replace"),
        glib::clone!(
            #[weak]
            window,
            move |_, _| {
                if install(&window, true) {
                    restart_browser(&window);
                }
            }
        ),
    );
    dialog.present(Some(window));
}

/// A browser loads the module only when it starts.
fn restart_browser(window: &Window) {
    message(
        window,
        &gettext("Restart Your Browser"),
        &gettext(
            "Browser support is installed. If your browser is open, close all its windows and open it again.",
        ),
    );
}

fn remove(window: &Window) {
    let Some(support) = support(window) else {
        return;
    };
    let result = support.remove();
    refresh(window);
    match result {
        Ok(()) => window.add_toast(adw::Toast::new(&gettext("Browser support removed"))),
        Err((path, error)) => failed(
            window,
            &gettext("Could Not Remove Browser Support"),
            &support.short(&path),
            &error,
        ),
    }
}

fn failed(window: &Window, heading: &str, file: &str, error: &io::Error) {
    let body = gettext("Steel cannot change {file}: {error}")
        .replace("{file}", file)
        .replace("{error}", &error.to_string());
    message(window, heading, &body);
}

fn message(window: &Window, heading: &str, body: &str) {
    let dialog = adw::AlertDialog::new(Some(heading), Some(body));
    dialog.add_response("ok", &gettext("_OK"));
    dialog.set_default_response(Some("ok"));
    dialog.set_close_response("ok");
    dialog.present(Some(window));
}

fn help(window: &Window) {
    let module = support(window).map(|s| s.library());
    let module = module.as_deref().unwrap_or(Path::new(""));
    portals::euprava_help(module).present(Some(window));
}
