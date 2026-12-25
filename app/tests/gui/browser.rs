//! The browser support: the status row, its dialogs and the help page. Each
//! test has its own home directory in a temporary directory.

// The test modules take the helpers of their parent.
#![allow(clippy::wildcard_imports)]

use std::fs;

use steel::{BrowserStatus, BrowserSupport};

use super::*;

pub const TESTS: &[Test] = &[
    ("browser_row_states", row_states),
    ("browser_install_update_remove", install_update_remove),
    ("browser_replace_asks", replace_asks),
    ("browser_install_fails", install_fails),
    ("browser_euprava_asks", euprava_asks),
    ("browser_help", help),
    ("browser_service_restart", service_restart),
    ("browser_screenshots", screenshots),
];

const URL: &str = "https://euprava.gov.rs/prijava";

/// A home directory with the module of the build.
struct Home {
    root: PathBuf,
    support: BrowserSupport,
}

impl Home {
    fn new(name: &str) -> Self {
        let root = std::env::temp_dir().join(format!("steel-gui-{}-{name}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(&root).expect("a directory");
        let source = root.join("module");
        fs::write(&source, "module 1").expect("a module");
        let home = root.join("home");
        let support = BrowserSupport {
            data_home: home.join(".local/share"),
            config_home: home.join(".config"),
            home,
            source: Some(source),
        };
        Self { root, support }
    }

    /// A home in this state.
    fn in_state(status: BrowserStatus) -> Self {
        let mut home = Self::new(&format!("{status:?}"));
        match status {
            BrowserStatus::NotInstalled => {}
            BrowserStatus::Installed => home.install(),
            BrowserStatus::UpdateAvailable => {
                home.install();
                home.new_build();
            }
            BrowserStatus::NeedsAttention => home.foreign(),
            BrowserStatus::Unavailable => home.support.source = None,
        }
        assert_eq!(home.support.status(), status);
        home
    }

    fn install(&self) {
        self.support.install(false).expect("an installation");
    }

    fn new_build(&self) {
        let source = self.support.source.as_ref().expect("a module");
        fs::write(source, "module 2").expect("a module");
    }

    fn foreign(&self) {
        let config = self.support.config();
        fs::create_dir_all(config.parent().expect("a directory")).expect("a directory");
        fs::write(config, "module: /usr/lib64/other.so\n").expect("a file");
    }

    /// A window on the Sign In view.
    fn window(&self, application: &adw::Application, width: i32, height: i32) -> Window {
        let window = open(application, width, height);
        window.set_browser_support(self.support.clone());
        show(&window, &State::Card(normal()));
        view(&window, "sign-in");
        window
    }
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.root);
    }
}

fn act(window: &Window, action: &str, target: Option<&str>) {
    let target = target.map(ToVariant::to_variant);
    WidgetExt::activate_action(window, action, target.as_ref()).expect("the action exists");
    pump(Duration::from_millis(100));
}

fn install(window: &Window) {
    act(window, "win.install-browser-support", None);
}

fn open_euprava(window: &Window) {
    act(window, "win.open-portal", Some("euprava"));
}

fn dialog(window: &Window, heading: &str) -> adw::AlertDialog {
    let heading = translated(heading);
    let find = || {
        window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .filter(|d| d.heading().is_some_and(|h| h == heading))
    };
    wait_until(&format!("the dialog {heading}"), || find().is_some());
    pump(Duration::from_millis(100));
    find().expect("the dialog")
}

fn press(window: &Window, heading: &str, label: &str) {
    let dialog = dialog(window, heading);
    let label = translated(label);
    all::<gtk::Button>(&dialog)
        .into_iter()
        .find(|b| b.label().is_some_and(|l| l == label))
        .unwrap_or_else(|| panic!("no button {label}"))
        .emit_clicked();
    pump(Duration::from_millis(100));
}

fn no_dialog(window: &Window) {
    wait_until("no dialog", || window.visible_dialog().is_none());
}

/// The text of the button under the row, when it is on the screen.
fn row_button(window: &Window) -> Option<String> {
    all::<adw::ButtonRow>(window)
        .into_iter()
        .find(|row| {
            row.is_mapped() && row.action_name().as_deref() == Some("win.install-browser-support")
        })
        .map(|row| row.title().into())
}

fn has_menu(window: &Window) -> bool {
    let tooltip = translated("Browser Support Menu");
    all::<gtk::MenuButton>(window)
        .into_iter()
        .any(|b| b.is_mapped() && b.tooltip_text().is_some_and(|t| t == tooltip))
}

/// The addresses that Steel gave to the browser. `test-gui.sh` sets a fake
/// browser.
fn opened() -> Vec<String> {
    let file = std::env::var_os("STEEL_TEST_OPENED").expect("the test script sets it");
    let text = fs::read_to_string(file).unwrap_or_default();
    text.lines().map(str::to_owned).collect()
}

fn forget_opened() {
    let file = std::env::var_os("STEEL_TEST_OPENED").expect("the test script sets it");
    let _ = fs::remove_file(file);
}

fn row_states(application: &adw::Application) {
    for (status, text, button, menu) in [
        (BrowserStatus::Installed, "Installed", None, true),
        (
            BrowserStatus::NotInstalled,
            "Not Installed",
            Some("_Install"),
            false,
        ),
        (
            BrowserStatus::UpdateAvailable,
            "Update Available",
            Some("_Update"),
            true,
        ),
        (
            BrowserStatus::NeedsAttention,
            "Needs Attention",
            Some("_Replace…"),
            false,
        ),
        (BrowserStatus::Unavailable, "Not Available", None, false),
    ] {
        let home = Home::in_state(status);
        let window = home.window(application, 480, 720);
        assert!(shows(&window, "eUprava"));
        assert!(shows(&window, &translated("Browser support")));
        assert!(shows(&window, &translated(text)), "{status:?}");
        assert_eq!(row_button(&window), button.map(translated), "{status:?}");
        assert_eq!(has_menu(&window), menu, "{status:?}");
        window.destroy();
    }
}

fn install_update_remove(application: &adw::Application) {
    let home = Home::new("flow");
    let support = &home.support;
    let window = home.window(application, 480, 720);
    install(&window);
    press(&window, "Restart Your Browser", "_OK");
    no_dialog(&window);
    assert_eq!(support.status(), BrowserStatus::Installed);
    assert!(shows(&window, &translated("Installed")));

    home.new_build();
    // The row changes when the window comes to the front, and at a new start.
    window.set_browser_support(support.clone());
    pump(Duration::from_millis(100));
    assert!(shows(&window, &translated("Update Available")));
    install(&window);
    press(&window, "Restart Your Browser", "_OK");
    assert_eq!(support.status(), BrowserStatus::Installed);
    assert_eq!(fs::read(support.library()).expect("a module"), b"module 2");

    act(&window, "win.remove-browser-support", None);
    let removed = translated("Browser support removed");
    wait_until("the toast", || shows(&window, &removed));
    assert!(!support.library().exists() && !support.config().exists());
    assert!(shows(&window, &translated("Not Installed")));
    assert!(!has_menu(&window));
}

fn replace_asks(application: &adw::Application) {
    let home = Home::new("replace");
    home.foreign();
    let support = &home.support;
    let text = || fs::read_to_string(support.config()).expect("the file");
    let before = text();
    let window = home.window(application, 480, 720);
    install(&window);
    let question = dialog(&window, "Replace the File?");
    assert_eq!(question.default_response().as_deref(), Some("cancel"));
    press(&window, "Replace the File?", "_Cancel");
    no_dialog(&window);
    assert_eq!(text(), before);
    assert!(!support.library().exists());

    install(&window);
    press(&window, "Replace the File?", "_Replace");
    press(&window, "Restart Your Browser", "_OK");
    assert_eq!(support.status(), BrowserStatus::Installed);
}

fn install_fails(application: &adw::Application) {
    let home = Home::new("fails");
    let directory = home.support.data_home.join("steel");
    fs::create_dir_all(&home.support.data_home).expect("a directory");
    fs::write(&directory, "not a directory").expect("a file");
    let window = home.window(application, 480, 720);
    install(&window);
    let message = dialog(&window, "Could Not Install Browser Support");
    let body = message.body();
    assert!(body.contains("~/.local/share/steel"), "{body}");
    press(&window, "Could Not Install Browser Support", "_OK");
    assert!(shows(&window, &translated("Not Installed")));
    assert!(!home.support.config().exists());
}

fn euprava_asks(application: &adw::Application) {
    forget_opened();
    let home = Home::new("ask");
    let support = &home.support;
    let window = home.window(application, 480, 720);
    open_euprava(&window);
    let question = dialog(&window, "Install Browser Support?");
    for path in [
        "~/.local/share/steel/libsrb-id-pkcs11.so",
        "~/.config/pkcs11/modules/steel.module",
    ] {
        let shown = all::<gtk::Label>(&question)
            .iter()
            .any(|label| label.text() == path);
        assert!(shown, "{path}");
    }
    press(&window, "Install Browser Support?", "_Cancel");
    no_dialog(&window);
    assert!(opened().is_empty());
    assert_eq!(support.status(), BrowserStatus::NotInstalled);

    // Cancel is not an answer, so Steel asks again.
    open_euprava(&window);
    press(&window, "Install Browser Support?", "Open _Without It");
    wait_until("the browser", || opened() == [URL]);
    no_dialog(&window);
    assert_eq!(support.status(), BrowserStatus::NotInstalled);
    open_euprava(&window);
    wait_until("the browser", || opened() == [URL, URL]);
    assert!(window.visible_dialog().is_none(), "Steel asks two times");
    window.destroy();

    forget_opened();
    let window = home.window(application, 480, 720);
    open_euprava(&window);
    press(&window, "Install Browser Support?", "_Install and Open");
    wait_until("the browser", || opened() == [URL]);
    press(&window, "Restart Your Browser", "_OK");
    assert_eq!(support.status(), BrowserStatus::Installed);
    no_dialog(&window);
    open_euprava(&window);
    wait_until("the browser", || opened() == [URL, URL]);
    assert!(window.visible_dialog().is_none());
}

fn help(application: &adw::Application) {
    let home = Home::in_state(BrowserStatus::Installed);
    let window = home.window(application, 480, 720);
    act(&window, "win.euprava-help", None);
    wait_until("the help", || window.visible_dialog().is_some());
    pump(Duration::from_millis(200));
    let help = window.visible_dialog().expect("the help");
    let module = home.support.library().display().to_string();
    let commands: Vec<String> = all::<adw::ActionRow>(&help)
        .into_iter()
        .filter_map(|row| row.subtitle())
        .filter(|text| text.starts_with("sh -c '"))
        .map(Into::into)
        .collect();
    assert_eq!(commands.len(), 2);
    for command in &commands {
        assert!(command.contains("modutil -force -dbdir"), "{command}");
        assert!(command.ends_with(&format!("sh '{module}'")), "{command}");
    }
    let label = translated("Copy Command");
    all::<gtk::Button>(&help)
        .into_iter()
        .find(|b| b.tooltip_text().is_some_and(|t| t == label))
        .expect("a copy button")
        .emit_clicked();
    let copied = translated("Command copied");
    wait_until("the toast", || shows(&window, &copied));
    let text = glib::MainContext::default()
        .block_on(window.clipboard().read_text_future())
        .expect("the clipboard");
    assert_eq!(text.expect("a text"), commands[0]);
}

fn service_restart(application: &adw::Application) {
    let close = translated("_Close Steel");
    let shown = |window: &Window| {
        all::<gtk::Button>(window)
            .into_iter()
            .any(|b| b.is_mapped() && b.label().is_some_and(|l| l == close))
    };
    let window = open(application, 480, 720);
    show(&window, &State::ServiceUnavailable);
    assert!(!shown(&window));
    window.require_restart_for_service();
    pump(Duration::from_millis(60));
    assert!(shown(&window));
    assert!(shows(
        &window,
        &translated("Run this command in a terminal. Then close Steel and start it again.")
    ));
    button(&window, "_Close Steel").emit_clicked();
    wait_until("the window closes", || !window.is_visible());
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
            let shot = |window: &Window, name: &str| {
                screenshot(window, &output.join(format!("{name}-{theme}-{width}.png")));
            };
            for (name, status) in [
                ("browser-installed", BrowserStatus::Installed),
                ("browser-not-installed", BrowserStatus::NotInstalled),
                ("browser-update", BrowserStatus::UpdateAvailable),
                ("browser-attention", BrowserStatus::NeedsAttention),
                ("browser-unavailable", BrowserStatus::Unavailable),
            ] {
                let home = Home::in_state(status);
                let window = home.window(application, width, height);
                window.show_bridge(steel::BridgeStatus::Ready);
                pump(Duration::from_millis(60));
                shot(&window, name);
                window.destroy();
            }

            let home = Home::new("shots");
            let window = home.window(application, width, height);
            open_euprava(&window);
            dialog(&window, "Install Browser Support?");
            shot(&window, "browser-ask");
            window.visible_dialog().expect("a dialog").force_close();
            no_dialog(&window);
            install(&window);
            dialog(&window, "Restart Your Browser");
            shot(&window, "browser-restart");
            window.destroy();

            let home = Home::in_state(BrowserStatus::NeedsAttention);
            let window = home.window(application, width, height);
            install(&window);
            dialog(&window, "Replace the File?");
            shot(&window, "browser-replace");
            window.destroy();

            let home = Home::in_state(BrowserStatus::Installed);
            // All of the help, and the part that one screen shows.
            for (name, height) in [("euprava-help", height), ("euprava-help-full", 1200)] {
                let window = home.window(application, width, height);
                act(&window, "win.euprava-help", None);
                wait_until("the help", || window.visible_dialog().is_some());
                let help = window.visible_dialog().expect("the help");
                help.set_content_height(height);
                pump(Duration::from_millis(200));
                shot(&window, name);
                window.destroy();
            }

            let window = open(application, width, height);
            show(&window, &State::ServiceUnavailable);
            window.require_restart_for_service();
            pump(Duration::from_millis(60));
            shot(&window, "service-restart");
            window.destroy();
        }
    }
    style.set_color_scheme(adw::ColorScheme::Default);
}
