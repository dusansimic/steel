//! Interface tests with the virtual card. They need a display, so run them with
//! `mise run test:gui`. The language comes from the environment. An argument
//! selects the tests with this text in their name.
//!
//! GTK works on one thread only, so the tests run one after the other here.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gdk, gio, glib};
use steel::worker::{self, Message};
use steel::{CardData, Certificates, Failure, Photo, State, Window};
use steel_card::{DocumentKind, Error, ReaderEvent};
use steel_virtual_card::{Scenario, VirtualCard};

const READER: &str = "ACS ACR39U";

type Test = (&'static str, fn(&adw::Application));

const TESTS: &[Test] = &[
    ("each_state_shows_its_title", each_state_shows_its_title),
    ("card_shows_the_data", card_shows_the_data),
    ("certificate_variants", certificate_variants),
    ("copy_buttons", copy_buttons),
    ("removal_clears_the_data", removal_clears_the_data),
    ("try_again_reads_again", try_again_reads_again),
    (
        "a_waiting_card_is_read_on_request",
        a_waiting_card_is_read_on_request,
    ),
    (
        "long_names_stay_above_the_number",
        long_names_stay_above_the_number,
    ),
    ("breakpoints", breakpoints),
    ("keyboard", keyboard),
    ("reduced_motion", reduced_motion),
    ("light_follows_the_pointer", light_follows_the_pointer),
    ("window_size_is_kept", window_size_is_kept),
    ("screenshots", screenshots),
];

fn main() {
    steel::init();
    let application = steel::application(gio::ApplicationFlags::NON_UNIQUE, idle_worker);
    application
        .register(gio::Cancellable::NONE)
        .expect("the application registers");
    set_up_desktop();

    let filter = std::env::args().nth(1).unwrap_or_default();
    let language = language();
    for (name, test) in TESTS.iter().filter(|(name, _)| name.contains(&filter)) {
        test(&application);
        println!("test {name} [{language}] ... ok");
        for window in application.windows() {
            window.destroy();
        }
        pump(Duration::from_millis(20));
    }
}

fn settings() -> gtk::Settings {
    gtk::Settings::default().expect("there is a display")
}

/// The settings of a GNOME session, which the virtual X server does not have.
fn set_up_desktop() {
    let settings = settings();
    // No transitions, so that the widgets have their final state at once.
    settings.set_gtk_enable_animations(false);
    settings.set_gtk_font_name(Some("Adwaita Sans 11"));
    settings.set_gtk_decoration_layout(Some("appmenu:close"));
    // Without a compositor, GTK adds a frame to each window.
    let style = gtk::CssProvider::new();
    style.load_from_string(
        "window.csd, window.solid-csd {
            padding: 0; margin: 0; border: none; border-radius: 0; box-shadow: none;
        }",
    );
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("there is a display"),
        &style,
        gtk::STYLE_PROVIDER_PRIORITY_USER,
    );
}

fn language() -> String {
    std::env::var("LANGUAGE").unwrap_or_else(|_| "en".to_owned())
}

/// A worker that gets no events, for tests that set the state directly.
fn idle_worker() -> worker::Worker {
    worker::spawn(|_| Ok::<VirtualCard, _>(card(Scenario::Normal)))
}

fn card(scenario: Scenario) -> VirtualCard {
    VirtualCard::new(DocumentKind::IdentityCard, scenario)
}

fn inserted(reader: &str) -> Message {
    Message::Reader(ReaderEvent::CardInserted {
        reader: reader.to_owned(),
    })
}

/// The data of a card, as the worker reads it.
fn read(kind: DocumentKind, scenario: Scenario) -> CardData {
    let worker = worker::spawn(move |_| Ok(VirtualCard::new(kind, scenario)));
    worker.send(inserted(READER));
    loop {
        let update = worker.states.recv_blocking().expect("the worker runs");
        match update.state {
            State::Card(data) if !matches!(data.certificates, Certificates::Pending) => {
                return data;
            }
            State::Card(_) | State::Reading => {}
            other => panic!("no card data: {other:?}"),
        }
    }
}

fn normal() -> CardData {
    read(DocumentKind::IdentityCard, Scenario::Normal)
}

fn with_certificates(certificates: Certificates) -> CardData {
    CardData {
        certificates,
        ..normal()
    }
}

/// One certificate of the normal card. The other one is damaged.
fn damaged() -> CardData {
    let mut data = normal();
    let Certificates::Read { list, .. } = &data.certificates else {
        panic!("no certificates");
    };
    data.certificates = Certificates::Read {
        list: list[..1].into(),
        damaged: true,
    };
    data
}

/// The certificates of the normal card, with an end long ago. The virtual card
/// has no expired certificate.
fn expired() -> Vec<steel_card::Certificate> {
    let Certificates::Read { list, .. } = normal().certificates else {
        panic!("no certificates");
    };
    let mut list = list.to_vec();
    for certificate in &mut list {
        certificate.not_after -= steel_card::time::Duration::days(20_000);
    }
    list
}

// Widgets and the main loop.

fn pump(time: Duration) {
    let context = glib::MainContext::default();
    let start = Instant::now();
    while start.elapsed() < time {
        while context.iteration(false) {}
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn wait_until(what: &str, mut condition: impl FnMut() -> bool) {
    let start = Instant::now();
    while !condition() {
        assert!(start.elapsed() < Duration::from_secs(20), "timeout: {what}");
        pump(Duration::from_millis(10));
    }
}

fn all<T: IsA<gtk::Widget>>(root: &impl IsA<gtk::Widget>) -> Vec<T> {
    fn walk<T: IsA<gtk::Widget>>(widget: &gtk::Widget, found: &mut Vec<T>) {
        if let Some(wanted) = widget.downcast_ref::<T>() {
            found.push(wanted.clone());
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            walk(&widget, found);
            child = widget.next_sibling();
        }
    }
    let mut found = Vec::new();
    walk(root.upcast_ref(), &mut found);
    found
}

/// The text of each label that is on the screen.
fn visible_texts(window: &Window) -> Vec<String> {
    all::<gtk::Label>(window)
        .iter()
        .filter(|label| label.is_mapped())
        .map(|label| label.text().to_string())
        .collect()
}

fn shows(window: &Window, text: &str) -> bool {
    visible_texts(window).iter().any(|shown| shown == text)
}

/// True when a label, visible or not, contains the text.
fn holds(window: &Window, text: &str) -> bool {
    all::<gtk::Label>(window)
        .iter()
        .any(|label| label.text().contains(text))
}

fn widget<T: IsA<gtk::Widget>>(window: &Window, name: &str) -> T {
    all::<T>(window)
        .into_iter()
        .next()
        .unwrap_or_else(|| panic!("no {name}"))
}

fn open(application: &adw::Application, width: i32, height: i32) -> Window {
    let window = Window::new(application, idle_worker());
    window.set_default_size(width, height);
    window.present();
    let start = Instant::now();
    while window.width() != width {
        assert!(
            start.elapsed() < Duration::from_secs(5),
            "the window is {}x{}, not {width}x{height}",
            window.width(),
            window.height(),
        );
        pump(Duration::from_millis(10));
    }
    window
}

fn show(window: &Window, state: &State) {
    window.show_state(state);
    pump(Duration::from_millis(60));
}

fn view(window: &Window, name: &str) {
    WidgetExt::activate_action(window, "win.show-view", Some(&name.to_variant()))
        .expect("the action exists");
    pump(Duration::from_millis(60));
}

/// The text in the language of the test. It must be a translation.
fn translated(message: &str) -> String {
    let text = gettext(message);
    if language() != "en" {
        assert!(text != message, "not translated: {message}");
    }
    text
}

// Tests.

fn states_without_data() -> Vec<(&'static str, State, &'static str)> {
    vec![
        (
            "service",
            State::ServiceUnavailable,
            "Smart Card Service Is Not Running",
        ),
        ("no-reader", State::NoReader, "Connect a Card Reader"),
        (
            "no-card",
            State::NoCard {
                reader: READER.to_owned(),
            },
            "Insert Your ID Card",
        ),
        ("reading", State::Reading, "Reading Card…"),
        (
            "card-waiting",
            State::CardWaiting {
                reader: READER.to_owned(),
            },
            "Card Not Read Yet",
        ),
        (
            "not-recognised",
            State::NotRecognised {
                atr: vec![0x3B, 0x80, 0x80, 0x01, 0x01],
            },
            "Card Not Recognised",
        ),
        ("in-use", State::Failed(Failure::InUse), "Card Is in Use"),
        (
            "read-failed",
            State::Failed(Failure::Other),
            "Could Not Read the Card",
        ),
    ]
}

fn each_state_shows_its_title(application: &adw::Application) {
    let window = open(application, 480, 720);
    for (name, state, title) in states_without_data() {
        show(&window, &state);
        assert!(shows(&window, &translated(title)), "{name}");
    }
    show(
        &window,
        &State::NoCard {
            reader: READER.to_owned(),
        },
    );
    assert!(shows(&window, READER));
    show(&window, &State::ServiceUnavailable);
    assert!(shows(&window, "sudo systemctl enable --now pcscd.socket"));
    show(&window, &State::NotRecognised { atr: vec![0x3B, 0] });
    assert!(holds(&window, "3B 00"));
}

fn card_shows_the_data(application: &adw::Application) {
    let window = open(application, 480, 720);
    for kind in DocumentKind::ALL {
        let data = read(kind, Scenario::Normal);
        show(&window, &State::Card(data.clone()));
        let person = &data.identity.person;
        for (name, value) in [
            ("JMBG", &person.personal_number),
            ("surname", &person.surname),
            ("document number", &data.identity.document.number),
        ] {
            assert!(shows(&window, value), "{name} of {kind:?}");
        }
        assert!(shows(&window, &data.identity.address.text()), "address");
        assert!(shows(&window, "15.06.2021."), "date of address change");
        for title in ["Person", "Document", "Address", "Personal number (JMBG)"] {
            assert!(shows(&window, &translated(title)), "{title}");
        }
        // Only the foreigner and the resident have a nationality.
        assert_eq!(
            shows(&window, &gettext("Nationality")),
            kind != DocumentKind::IdentityCard,
            "{kind:?}"
        );
        let photos = all::<gtk::Picture>(&window);
        assert!(
            photos
                .iter()
                .any(|p| p.is_mapped() && p.paintable().is_some()),
            "no photo"
        );
    }

    // The text comes first, then the photo.
    let mut data = normal();
    data.photo = Photo::Pending;
    data.certificates = Certificates::Pending;
    show(&window, &State::Card(data.clone()));
    assert!(shows(&window, &data.identity.person.surname));
    assert!(widget::<adw::Spinner>(&window, "spinner").is_mapped());
    data.photo = Photo::Unreadable;
    show(&window, &State::Card(data));
    assert!(!widget::<adw::Spinner>(&window, "spinner").is_mapped());

    // The certificates come after the photo. They keep the same image.
    let data = normal();
    let mut first = data.clone();
    first.certificates = Certificates::Pending;
    let photo = || {
        all::<gtk::Picture>(&window)
            .into_iter()
            .find_map(|p| p.paintable())
            .expect("a photo")
    };
    show(&window, &State::Card(first));
    let before = photo();
    show(&window, &State::Card(data));
    assert_eq!(photo(), before);
}

fn certificate_variants(application: &adw::Application) {
    let window = open(application, 480, 720);
    let identity = |scenario| State::Card(read(DocumentKind::IdentityCard, scenario));
    let banner = || widget::<adw::Banner>(&window, "banner").is_revealed();

    show(&window, &identity(Scenario::Normal));
    assert!(!banner());
    view(&window, "sign-in");
    for text in ["Certificates", "Login", "Signature", "Valid"] {
        assert!(shows(&window, &translated(text)), "{text}");
    }
    assert!(!shows(&window, &gettext("Expires soon")));

    show(&window, &identity(Scenario::CertificateExpiresSoon));
    assert!(shows(&window, &translated("Expires soon")));
    assert!(
        visible_texts(&window).iter().any(|t| t.contains("21")),
        "days left"
    );

    let list = expired();
    let mut data = with_certificates(Certificates::Read {
        list: list.clone().into(),
        damaged: false,
    });
    show(&window, &State::Card(data.clone()));
    assert!(shows(&window, &translated("Expired")));
    let note = "A certificate on this card is damaged and does not show.";
    assert!(!shows(&window, &gettext(note)));

    data.certificates = Certificates::Read {
        list: list[..1].into(),
        damaged: true,
    };
    show(&window, &State::Card(data.clone()));
    assert!(shows(&window, &translated(note)));

    data.certificates = Certificates::Pending;
    show(&window, &State::Card(data.clone()));
    assert!(shows(&window, &translated("Reading Certificates…")));
    data.certificates = Certificates::Unreadable;
    show(&window, &State::Card(data));
    assert!(shows(
        &window,
        &translated("Certificates Could Not Be Read")
    ));

    show(&window, &identity(Scenario::NoCertificates));
    assert!(shows(&window, &translated("No Certificates")));
    view(&window, "card");
    assert!(banner());
    assert!(shows(
        &window,
        &translated(
            "This card has no certificate for login. The police (MUP) adds it free of charge."
        )
    ));

    show(&window, &State::NoReader);
    assert!(!banner());
    view(&window, "sign-in");
    assert!(shows(&window, &translated("No Card")));
}

fn copy_buttons(application: &adw::Application) {
    let window = open(application, 480, 720);
    let data = normal();
    show(&window, &State::Card(data.clone()));
    for (tooltip, message, value) in [
        (
            "Copy Personal Number",
            "Personal number copied",
            data.identity.person.personal_number.clone(),
        ),
        (
            "Copy Document Number",
            "Document number copied",
            data.identity.document.number.clone(),
        ),
        (
            "Copy Address",
            "Address copied",
            data.identity.address.text(),
        ),
    ] {
        let tooltip = translated(tooltip);
        let button = all::<gtk::Button>(&window)
            .into_iter()
            .find(|b| b.tooltip_text().is_some_and(|t| t == tooltip))
            .expect("the copy button");
        button.emit_clicked();
        let copied = glib::MainContext::default()
            .block_on(window.clipboard().read_text_future())
            .expect("the clipboard has text");
        assert!(copied.is_some_and(|text| text == value), "{tooltip}");
        let message = translated(message);
        wait_until("the toast", || shows(&window, &message));
        widget::<adw::ToastOverlay>(&window, "overlay").dismiss_all();
        wait_until("no toast", || !shows(&window, &message));
    }

    // The command for the service.
    show(&window, &State::ServiceUnavailable);
    let tooltip = translated("Copy Command");
    all::<gtk::Button>(&window)
        .into_iter()
        .find(|b| b.tooltip_text().is_some_and(|t| t == tooltip))
        .expect("the copy button")
        .emit_clicked();
    let copied = glib::MainContext::default()
        .block_on(window.clipboard().read_text_future())
        .expect("the clipboard has text");
    assert_eq!(
        copied.as_deref(),
        Some("sudo systemctl enable --now pcscd.socket")
    );
}

fn removal_clears_the_data(application: &adw::Application) {
    let window = open(application, 480, 720);
    let data = normal();
    let identity = &data.identity;
    let secrets = [
        identity.person.personal_number.clone(),
        identity.person.surname.clone(),
        identity.person.given_name.clone(),
        identity.document.number.clone(),
        identity.address.street.clone(),
    ];
    let removed = State::NoCard {
        reader: READER.to_owned(),
    };
    let waiting = State::CardWaiting {
        reader: READER.to_owned(),
    };
    for state in [removed, State::NoReader, State::Reading, waiting] {
        show(&window, &State::Card(data.clone()));
        view(&window, "sign-in");
        view(&window, "card");
        assert!(secrets.iter().all(|secret| holds(&window, secret)));
        show(&window, &state);
        for (number, secret) in secrets.iter().enumerate() {
            assert!(!holds(&window, secret), "value {number} stays in {state:?}");
        }
        assert!(
            all::<gtk::Picture>(&window)
                .iter()
                .all(|p| p.paintable().is_none()),
            "the photo stays"
        );
    }
}

fn try_again_reads_again(application: &adw::Application) {
    let connects = Rc::new(Cell::new(0));
    let (sender, receiver) = std::sync::mpsc::channel();
    let mut first = true;
    let worker = worker::spawn(move |_| {
        sender.send(()).expect("the test waits");
        if std::mem::take(&mut first) {
            Err(Error::CardReset)
        } else {
            Ok(card(Scenario::Normal))
        }
    });
    worker.send(inserted(READER));
    let window = Window::new(application, worker);
    window.present();
    let title = translated("Card Is in Use");
    wait_until("the error", || shows(&window, &title));
    connects.set(receiver.try_iter().count());
    assert_eq!(connects.get(), 1);
    // Without an action of the user, the card is not read again.
    pump(Duration::from_millis(300));
    assert_eq!(receiver.try_iter().count(), 0);

    let label = translated("_Try Again");
    let button = all::<gtk::Button>(&window)
        .into_iter()
        .find(|b| b.label().is_some_and(|l| l == label))
        .expect("the button");
    assert!(button.is_mapped());
    button.emit_clicked();
    let person = translated("Person");
    wait_until("the card", || shows(&window, &person));
    assert_eq!(receiver.try_iter().count(), 1);
}

fn a_waiting_card_is_read_on_request(application: &adw::Application) {
    let (sender, receiver) = std::sync::mpsc::channel();
    let worker = worker::spawn(move |reader| {
        sender.send(reader.to_owned()).expect("the test waits");
        Ok(card(Scenario::Normal))
    });
    let events = worker.clone();
    let window = Window::new(application, worker);
    window.present();
    let person = translated("Person");
    for reader in ["First Reader", "Second Reader"] {
        events.send(inserted(reader));
        assert_eq!(
            receiver.recv_timeout(Duration::from_secs(20)).as_deref(),
            Ok(reader)
        );
    }
    wait_until("the card", || shows(&window, &person));

    events.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: "Second Reader".to_owned(),
    }));
    let title = translated("Card Not Read Yet");
    wait_until("the waiting card", || shows(&window, &title));
    assert!(shows(&window, "First Reader"));
    assert!(!shows(&window, &person));
    pump(Duration::from_millis(300));
    assert_eq!(receiver.try_iter().count(), 0, "read without the user");

    let label = translated("_Read Card");
    all::<gtk::Button>(&window)
        .into_iter()
        .find(|b| b.is_mapped() && b.label().is_some_and(|l| l == label))
        .expect("the button")
        .emit_clicked();
    wait_until("the card", || shows(&window, &person));
    assert_eq!(receiver.try_iter().collect::<Vec<_>>(), ["First Reader"]);
}

/// The names on the card picture never reach the document number.
fn long_names_stay_above_the_number(application: &adw::Application) {
    let window = open(application, 480, 720);
    let number_area = |given_name: &str, surname: &str| {
        let mut data = normal();
        let mut identity = (*data.identity).clone();
        identity.person.given_name = given_name.to_owned();
        identity.person.surname = surname.to_owned();
        data.identity = Arc::new(identity);
        show(&window, &State::Card(data));
        let picture = all::<gtk::Widget>(&window)
            .into_iter()
            .find(|w| w.type_().name() == "SteelCardPicture")
            .expect("the card");
        let pixels = pixels(&window, &picture);
        let width = usize::try_from(picture.width()).expect("positive");
        let height = usize::try_from(picture.height()).expect("positive");
        // Right of the photo, the lowest part: the number and its label.
        (height * 80 / 100..height)
            .flat_map(|y| {
                let row = &pixels[y * width * 4..(y + 1) * width * 4];
                row[width * 42 / 100 * 4..].to_vec()
            })
            .collect::<Vec<u8>>()
    };
    let short = number_area("Ana", "Ilić");
    let long = "Константин-Александар ".repeat(12);
    assert!(number_area(&long, &long) == short, "long names");
    let lines = "Ана\n".repeat(12);
    assert!(
        number_area(&lines, &lines) == short,
        "names with line breaks"
    );
}

fn breakpoints(application: &adw::Application) {
    let data = State::Card(normal());
    for (width, bottom_switcher, wide) in [
        (360, true, false),
        (540, true, false),
        (700, false, false),
        (1000, false, true),
    ] {
        let window = open(application, width, 720);
        show(&window, &data);
        let layouts = widget::<adw::MultiLayoutView>(&window, "layouts");
        let header = widget::<adw::HeaderBar>(&window, "header");
        let switcher = widget::<adw::ViewSwitcherBar>(&window, "switcher bar");
        assert_eq!(switcher.reveals(), bottom_switcher, "{width}");
        assert_eq!(header.title_widget().is_none(), bottom_switcher, "{width}");
        assert_eq!(
            layouts.layout_name().is_some_and(|name| name == "wide"),
            wide,
            "{width}"
        );
        assert_eq!(window.width(), width, "content is wider than the window");
        window.destroy();
    }
}

fn keyboard(application: &adw::Application) {
    for (action, accelerator) in [
        ("app.quit", "<Control>q"),
        ("window.close", "<Control>w"),
        ("app.shortcuts", "<Control>question"),
        ("win.show-view::card", "<Alt>1"),
        ("win.show-view::sign-in", "<Alt>2"),
    ] {
        assert_eq!(
            application.accels_for_action(action),
            [accelerator],
            "{action}"
        );
    }
    let window = open(application, 480, 720);
    // F10 opens the primary menu.
    assert!(widget::<gtk::MenuButton>(&window, "menu button").is_primary());

    // Tab reaches each button.
    show(&window, &State::Card(normal()));
    let mut reached = Vec::new();
    for _ in 0..80 {
        window.child_focus(gtk::DirectionType::TabForward);
        if let Some(tooltip) = gtk::prelude::GtkWindowExt::focus(&window)
            .and_then(|focus| focus.tooltip_text().or(focus.parent()?.tooltip_text()))
        {
            reached.push(tooltip.to_string());
        }
    }
    for tooltip in [
        "Main Menu",
        "Copy Personal Number",
        "Copy Document Number",
        "Copy Address",
    ] {
        assert!(reached.contains(&gettext(tooltip)), "{tooltip}");
    }

    // The dialogs open.
    for action in ["about", "shortcuts"] {
        application.activate_action(action, None);
        wait_until("the dialog", || window.visible_dialog().is_some());
        window.visible_dialog().expect("a dialog").force_close();
        wait_until("no dialog", || window.visible_dialog().is_none());
    }
}

fn reduced_motion(application: &adw::Application) {
    let settings = settings();
    settings.set_gtk_enable_animations(true);
    let window = open(application, 480, 720);
    show(
        &window,
        &State::NoCard {
            reader: READER.to_owned(),
        },
    );
    let art = all::<gtk::Widget>(&window)
        .into_iter()
        .find(|w| w.type_().name() == "SteelReaderArt")
        .expect("the drawing");
    // The drawing has no public type, so check the frames that it asks for.
    let frame = || {
        let paintable = gtk::WidgetPaintable::new(Some(&art));
        let changes = Rc::new(Cell::new(0));
        let count = Rc::clone(&changes);
        paintable.connect_invalidate_contents(move |_| count.set(count.get() + 1));
        pump(Duration::from_millis(400));
        changes.get()
    };
    assert!(frame() > 5, "the card does not move");
    settings.set_gtk_interface_reduced_motion(gtk::ReducedMotion::Reduce);
    pump(Duration::from_millis(200));
    assert!(frame() <= 1, "the card moves with reduced motion");
    settings.set_gtk_interface_reduced_motion(gtk::ReducedMotion::NoPreference);
    pump(Duration::from_millis(200));
    assert!(frame() > 5, "the card does not move again");
    settings.set_gtk_enable_animations(false);
    pump(Duration::from_millis(200));
    assert!(frame() <= 1, "the card moves without animations");
}

/// The pixels of a widget as it is on the screen.
fn pixels(window: &Window, widget: &gtk::Widget) -> Vec<u8> {
    let texture = render(window, widget);
    let stride = usize::try_from(texture.width()).expect("a positive width") * 4;
    let mut pixels = vec![0; stride * usize::try_from(texture.height()).expect("positive")];
    texture.download(&mut pixels, stride);
    pixels
}

/// Moves the pointer of the X server.
fn move_pointer(x: i32, y: i32) {
    let status = std::process::Command::new("xdotool")
        .args(["mousemove", &x.to_string(), &y.to_string()])
        .status()
        .expect("xdotool runs");
    assert!(status.success());
    pump(Duration::from_millis(300));
}

fn light_follows_the_pointer(application: &adw::Application) {
    let settings = settings();
    let window = open(application, 480, 720);
    show(&window, &State::Card(normal()));
    let picture = all::<gtk::Widget>(&window)
        .into_iter()
        .find(|w| w.type_().name() == "SteelCardPicture")
        .expect("the card");
    move_pointer(1200, 1700);
    let without = pixels(&window, &picture);
    move_pointer(120, 160);
    assert!(
        pixels(&window, &picture) == without,
        "light with no animations"
    );
    settings.set_gtk_enable_animations(true);
    move_pointer(130, 170);
    assert!(pixels(&window, &picture) != without, "no light");
    settings.set_gtk_interface_reduced_motion(gtk::ReducedMotion::Reduce);
    move_pointer(140, 180);
    assert!(
        pixels(&window, &picture) == without,
        "light with reduced motion"
    );
    settings.set_gtk_interface_reduced_motion(gtk::ReducedMotion::NoPreference);
    settings.set_gtk_enable_animations(false);
    move_pointer(1200, 1700);
}

fn window_size_is_kept(application: &adw::Application) {
    let window = open(application, 612, 644);
    let size = window.default_size();
    window.close();
    pump(Duration::from_millis(100));
    let window = Window::new(application, idle_worker());
    assert_eq!(window.default_size(), size);
}

// Screenshots.

fn render(window: &Window, widget: &gtk::Widget) -> gdk::Texture {
    let paintable = gtk::WidgetPaintable::new(Some(widget));
    pump(Duration::from_millis(150));
    let (width, height) = (widget.width(), widget.height());
    let snapshot = gtk::Snapshot::new();
    paintable.snapshot(&snapshot, f64::from(width), f64::from(height));
    let node = snapshot.to_node().expect("the widget draws");
    let renderer = window
        .native()
        .and_then(|native| native.renderer())
        .expect("a realized window");
    #[allow(clippy::cast_precision_loss)]
    let area = gtk::graphene::Rect::new(0.0, 0.0, width as f32, height as f32);
    renderer.render_texture(node, Some(&area))
}

fn screenshot(window: &Window, file: &PathBuf) {
    // A dialog needs some frames after its start.
    pump(Duration::from_millis(100));
    render(window, window.upcast_ref())
        .save_to_png(file)
        .expect("the file is writable");
}

fn screenshots(application: &adw::Application) {
    let output = PathBuf::from(
        std::env::var_os("STEEL_SCREENSHOTS").unwrap_or_else(|| "screenshots".into()),
    )
    .join(language());
    std::fs::create_dir_all(&output).expect("the directory is writable");

    let card = State::Card(normal());
    let mut states: Vec<(&str, &str, State)> = states_without_data()
        .into_iter()
        .map(|(name, state, _)| (name, "card", state))
        .collect();
    let identity = |scenario| State::Card(read(DocumentKind::IdentityCard, scenario));
    let mut loading = normal();
    loading.photo = Photo::Pending;
    loading.certificates = Certificates::Pending;
    states.extend([
        ("card", "card", card.clone()),
        ("card-loading", "card", State::Card(loading)),
        ("card-expired", "card", identity(Scenario::ExpiredDocument)),
        (
            "card-no-certificates",
            "card",
            identity(Scenario::NoCertificates),
        ),
        (
            "card-residence-permit",
            "card",
            State::Card(read(DocumentKind::ResidencePermit, Scenario::Normal)),
        ),
        ("sign-in", "sign-in", card.clone()),
        (
            "sign-in-expires-soon",
            "sign-in",
            identity(Scenario::CertificateExpiresSoon),
        ),
        ("sign-in-no-card", "sign-in", State::NoReader),
        (
            "sign-in-no-certificates",
            "sign-in",
            identity(Scenario::NoCertificates),
        ),
        (
            "sign-in-expired",
            "sign-in",
            State::Card(with_certificates(Certificates::Read {
                list: expired().into(),
                damaged: false,
            })),
        ),
        ("sign-in-damaged", "sign-in", State::Card(damaged())),
        (
            "sign-in-pending",
            "sign-in",
            State::Card(with_certificates(Certificates::Pending)),
        ),
        (
            "sign-in-unreadable",
            "sign-in",
            State::Card(with_certificates(Certificates::Unreadable)),
        ),
    ]);

    let style = adw::StyleManager::default();
    for (theme, scheme) in [
        ("light", adw::ColorScheme::ForceLight),
        ("dark", adw::ColorScheme::ForceDark),
    ] {
        style.set_color_scheme(scheme);
        for (width, height) in [(360, 720), (1000, 700)] {
            for (name, page, state) in &states {
                let window = open(application, width, height);
                show(&window, state);
                view(&window, page);
                screenshot(&window, &output.join(format!("{name}-{theme}-{width}.png")));
                window.destroy();
            }
        }
        // All rows of the data, the smallest window, the start of the wide
        // layout and a large window.
        for (name, width, height) in [
            ("card-full", 360, 1700),
            ("card-full", 1000, 1150),
            ("card-small", 360, 294),
            ("card-wide", 900, 600),
            ("card-large", 1280, 800),
        ] {
            let window = open(application, width, height);
            show(&window, &card);
            screenshot(&window, &output.join(format!("{name}-{theme}-{width}.png")));
            window.destroy();
        }
        for (action, width, height) in [
            ("about", 360, 720),
            ("shortcuts", 360, 720),
            ("about", 1000, 700),
            ("shortcuts", 1000, 700),
        ] {
            let window = open(application, width, height);
            show(&window, &card);
            application.activate_action(action, None);
            wait_until("the dialog", || window.visible_dialog().is_some());
            screenshot(
                &window,
                &output.join(format!("{action}-{theme}-{width}.png")),
            );
            window.destroy();
        }
    }
    style.set_color_scheme(adw::ColorScheme::Default);
}
