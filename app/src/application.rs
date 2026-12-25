//! The application: translations, resources, actions and start.

use std::cell::Cell;
use std::ops::ControlFlow;
use std::path::Path;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};
use steel_bridge::Config;

use crate::worker::{self, Worker};
use crate::{BrowserSupport, Window};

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
    application.add_main_option(
        "test-portal",
        glib::Char::from(0),
        glib::OptionFlags::NONE,
        glib::OptionArg::None,
        &gettext("Accept the test portal of the tax administration"),
        None,
    );
    let test_portal = Rc::new(Cell::new(false));
    let option = Rc::clone(&test_portal);
    application.connect_handle_local_options(move |_, options| {
        option.set(options.contains("test-portal"));
        ControlFlow::Continue(())
    });
    application.connect_activate(move |application| {
        if let Some(window) = application.active_window() {
            window.present();
            return;
        }
        let window = Window::new(application, start());
        window.set_browser_support(BrowserSupport::of_the_user());
        if in_flatpak() {
            window.require_restart_for_service();
        }
        window.start_bridge(Config {
            test_portal: test_portal.get(),
            ..Config::default()
        });
        window.present();
    });
    application
}

/// The sandbox gets the socket of the card service only at its start. When the
/// service starts later or again, it has a new socket, and Steel needs a new
/// sandbox.
fn in_flatpak() -> bool {
    Path::new("/.flatpak-info").exists()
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
    // The default action of the notification about a signature.
    let show = gio::ActionEntry::builder("show")
        .activate(|application: &adw::Application, _, _| application.activate())
        .build();
    application.add_action_entries([quit, about, show]);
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
    // The warnings of the bridge. Never more: a debug log could show what the
    // page sends.
    static LOGGER: glib::GlibLogger = glib::GlibLogger::new(
        glib::GlibLoggerFormat::Plain,
        glib::GlibLoggerDomain::CrateTarget,
    );
    if log::set_logger(&LOGGER).is_ok() {
        log::set_max_level(log::LevelFilter::Warn);
    }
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
