//! The application: translations, resources, actions and start.

use std::path::Path;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::Window;
use crate::worker::{self, Worker};

pub const APP_ID: &str = "me.dusansimic.Steel";

const TEXT_DOMAIN: &str = "steel";
const WEBSITE: &str = "https://github.com/dusansimic/steel";

/// Loads the translations and the resources. Call it before the first widget.
/// GTK sets the locale of the user when it starts.
pub fn init() {
    // Meson sets the directory of the installation.
    let directory = option_env!("STEEL_LOCALEDIR").unwrap_or(env!("STEEL_BUILD_LOCALEDIR"));
    if let Err(error) = gettextrs::bindtextdomain(TEXT_DOMAIN, Path::new(directory))
        .and_then(|_| gettextrs::bind_textdomain_codeset(TEXT_DOMAIN, "UTF-8"))
        .and_then(|_| gettextrs::textdomain(TEXT_DOMAIN))
    {
        glib::g_warning!("steel", "no translations: {}", error.kind());
    }
    gio::resources_register_include!("steel.gresource")
        .expect("the build makes a correct resource file");
}

/// The application. `start` makes the worker for the first window.
#[must_use]
pub fn application(
    flags: gio::ApplicationFlags,
    start: impl Fn() -> Worker + 'static,
) -> adw::Application {
    let application = adw::Application::builder()
        .application_id(APP_ID)
        .resource_base_path("/me/dusansimic/Steel")
        .flags(flags)
        .build();
    application.connect_startup(|application| {
        glib::set_application_name("Steel");
        gtk::Window::set_default_icon_name(APP_ID);
        add_actions(application);
    });
    application.connect_activate(move |application| match application.active_window() {
        Some(window) => window.present(),
        None => Window::new(application, start()).present(),
    });
    application
}

fn add_actions(application: &adw::Application) {
    // Close the windows and do not only stop, so that they save their size.
    let quit = gio::ActionEntry::builder("quit")
        .activate(|application: &adw::Application, _, _| {
            for window in application.windows() {
                window.close();
            }
        })
        .build();
    let about = gio::ActionEntry::builder("about")
        .activate(|application: &adw::Application, _, _| {
            about_dialog().present(application.active_window().as_ref());
        })
        .build();
    application.add_action_entries([quit, about]);
    // libadwaita adds `app.shortcuts` with Ctrl+? from the resources.
    for (action, accelerator) in [
        ("app.quit", "<Control>q"),
        ("window.close", "<Control>w"),
        ("win.show-view::card", "<Alt>1"),
        ("win.show-view::sign-in", "<Alt>2"),
        ("win.save-pdf", "<Control>s"),
        ("win.print", "<Control>p"),
    ] {
        application.set_accels_for_action(action, &[accelerator]);
    }
}

fn about_dialog() -> adw::AboutDialog {
    adw::AboutDialog::builder()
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
        .build()
}

/// Starts the application with the arguments of the process.
#[must_use]
pub fn run(arguments: &[String]) -> glib::ExitCode {
    init();
    #[cfg(feature = "demo")]
    if let Some((scenario, rest)) = crate::demo::arguments(arguments) {
        let Some(scenario) = scenario else {
            eprintln!("{}", crate::demo::USAGE);
            return glib::ExitCode::FAILURE;
        };
        // Do not join a running Steel that shows a real card.
        return application(gio::ApplicationFlags::NON_UNIQUE, move || {
            crate::demo::worker(scenario)
        })
        .run_with_args(&rest);
    }
    application(gio::ApplicationFlags::default(), worker::pcsc).run_with_args(arguments)
}
