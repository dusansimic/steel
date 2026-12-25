//! The `ePorezi` signature: the PIN dialog and the Sign In view, with the
//! virtual card and a page that the test plays.

// The test modules take the helpers of their parent.
#![allow(clippy::wildcard_imports)]

use std::net::{Ipv4Addr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};

use steel::{BridgeStatus, PageReply};
use steel_bridge::{Answer, Config, Purpose, SignRequest};
use steel_card::{Card, Channel, End, Role, Transport};
use steel_virtual_card::PIN;

use tungstenite::WebSocket;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;

use super::*;

pub const TESTS: &[Test] = &[
    (
        "sign_dialog_tells_what_is_signed",
        dialog_tells_what_is_signed,
    ),
    ("sign_pin_has_digits_only", pin_has_digits_only),
    (
        "sign_with_the_pin_of_the_dialog",
        signs_with_the_pin_of_the_dialog,
    ),
    ("sign_wrong_pin", wrong_pin),
    ("sign_cancel", cancel),
    ("sign_last_attempt", last_attempt),
    ("sign_locked_card", locked_card),
    ("sign_other_program", another_program_is_logged_in),
    ("sign_card_removed", card_removed),
    ("sign_page_gone", page_gone),
    ("sign_unknown_document", unknown_document),
    ("sign_unknown_operation", unknown_operation),
    ("sign_bridge_status", bridge_status),
    (
        "sign_bridge_stops_while_the_card_is_busy",
        bridge_stops_while_the_card_is_busy,
    ),
    ("sign_quit_waits_for_the_reset", quit_waits_for_the_reset),
    (
        "sign_close_does_not_wait_for_a_busy_card",
        close_does_not_wait_for_a_busy_card,
    ),
    ("sign_card_that_did_not_reset", card_that_did_not_reset),
    ("sign_worker_that_dies", worker_that_dies),
    ("sign_dialog_leaves_the_memory", dialog_leaves_the_memory),
    ("sign_screenshots", screenshots),
];

const PRODUCTION: &str = "https://eporezi.purs.gov.rs";
const LOGIN: &str = "<envelopaEPrijave><timestamp>1798196400</timestamp></envelopaEPrijave>";

/// What a test does to the card while the window uses it.
#[derive(Default)]
pub(crate) struct Hooks {
    /// Held by a test: a transaction waits before it starts, as when another
    /// program has the card.
    pub(crate) busy: Arc<Mutex<()>>,
    /// Held by a test: the command that signs or changes the PIN waits. The
    /// card has a PIN then.
    pub(crate) slow: Mutex<()>,
    /// The worker is at that command.
    pub(crate) working: AtomicBool,
    /// The card does not reset at the end of an operation.
    pub(crate) no_reset: AtomicBool,
    /// The card changes the PIN, but its answer does not arrive.
    pub(crate) lost_change: AtomicBool,
    /// The worker dies at the signature command.
    crash: AtomicBool,
}

/// A connection to the card that the test keeps.
struct Shared(Arc<Mutex<VirtualCard>>, Arc<Hooks>);

impl Transport for Shared {
    fn atr(&mut self) -> Result<Vec<u8>, Error> {
        Transport::atr(&mut *self.0.lock().unwrap())
    }

    fn transaction(
        &mut self,
        end: End,
        operation: &mut dyn FnMut(&mut dyn Channel),
    ) -> Result<(), Error> {
        let hooks = &self.1;
        drop(hooks.busy.lock().unwrap());
        self.0.lock().unwrap().transaction(end, &mut |channel| {
            operation(&mut Slow { channel, hooks });
        })?;
        if end == End::Reset && hooks.no_reset.load(Ordering::SeqCst) {
            return Err(Error::ResetFailed(None));
        }
        Ok(())
    }
}

struct Slow<'a> {
    channel: &'a mut dyn Channel,
    hooks: &'a Hooks,
}

impl Channel for Slow<'_> {
    fn transmit(&mut self, command: &[u8]) -> Result<Vec<u8>, Error> {
        let instruction = command.get(1).copied();
        let change = instruction == Some(0x24);
        if change || instruction == Some(0x2A) {
            self.hooks.working.store(true, Ordering::SeqCst);
            drop(self.hooks.slow.lock().unwrap());
            assert!(!self.hooks.crash.load(Ordering::SeqCst), "a planned crash");
        }
        let answer = self.channel.transmit(command);
        if change && self.hooks.lost_change.load(Ordering::SeqCst) {
            return Err(Error::CardRemoved);
        }
        answer
    }

    fn reset(&mut self) -> Result<(), Error> {
        self.channel.reset()
    }
}

/// The page that waits for one signature.
struct Page {
    cancelled: Arc<AtomicBool>,
    answers: Sender<Answer>,
}

impl PageReply for Page {
    fn is_cancelled(&self) -> bool {
        self.cancelled.load(Ordering::SeqCst)
    }

    fn send(self: Box<Self>, answer: Answer) {
        let _ = self.answers.send(answer);
    }
}

/// A window with a card in its reader.
pub(crate) struct Desk {
    pub(crate) window: Window,
    pub(crate) card: Arc<Mutex<VirtualCard>>,
    pub(crate) hooks: Arc<Hooks>,
    pub(crate) worker: worker::Worker,
    certificate: Vec<u8>,
}

impl Desk {
    pub(crate) fn new(
        application: &adw::Application,
        scenario: Scenario,
        width: i32,
        height: i32,
    ) -> Self {
        Self::with(application, card(scenario), width, height)
    }

    pub(crate) fn with(
        application: &adw::Application,
        mut card: VirtualCard,
        width: i32,
        height: i32,
    ) -> Self {
        let certificate = Card::new(&mut card)
            .certificates()
            .expect("the certificates")
            .list
            .into_iter()
            .find(|c| c.role == Role::Signature)
            .expect("a signature certificate")
            .der;
        let card = Arc::new(Mutex::new(card));
        let hooks = Arc::new(Hooks::default());
        let (shared, seen) = (Arc::clone(&card), Arc::clone(&hooks));
        let worker = worker::spawn(move |_| Ok(Shared(Arc::clone(&shared), Arc::clone(&seen))));
        worker.send(inserted(READER));
        let window = Window::new(application, worker.clone());
        window.set_default_size(width, height);
        window.present();
        let person = translated("Person");
        wait_until("the card", || holds(&window, &person));
        Self {
            window,
            card,
            hooks,
            worker,
            certificate,
        }
    }

    fn request(&self, purpose: Purpose, xml: &str) -> SignRequest {
        SignRequest {
            purpose,
            xml: xml.to_owned(),
            origin: PRODUCTION.to_owned(),
            terminal: READER.to_owned(),
            certificate: self.certificate.clone(),
            holder: "Милица Петровић".to_owned(),
            digest: [7; 32],
        }
    }

    /// Gives the request to the window and returns the answer channel.
    fn ask(&self, request: SignRequest) -> (Receiver<Answer>, Arc<AtomicBool>) {
        let (answers, answer) = mpsc::channel();
        let cancelled = Arc::new(AtomicBool::new(false));
        let page = Page {
            cancelled: Arc::clone(&cancelled),
            answers,
        };
        self.window.ask_to_sign(request, Box::new(page));
        (answer, cancelled)
    }

    pub(crate) fn login(&self) -> Receiver<Answer> {
        self.ask(self.request(Purpose::Login, LOGIN)).0
    }

    /// The number of commands with a PIN that the card got.
    pub(crate) fn pins(&self) -> usize {
        let card = self.card.lock().unwrap();
        card.received().iter().filter(|c| c.carries_pin()).count()
    }
}

/// The dialog on the screen with this heading.
pub(crate) fn dialog(window: &Window, heading: &str) -> adw::AlertDialog {
    let heading = translated(heading);
    let find = || {
        window
            .visible_dialog()
            .and_downcast::<adw::AlertDialog>()
            .filter(|d| d.heading().is_some_and(|h| h == heading))
    };
    wait_until(&format!("the dialog {heading}"), || find().is_some());
    // The widgets of a new dialog need some frames.
    pump(Duration::from_millis(100));
    find().expect("the dialog")
}

pub(crate) fn button(root: &impl IsA<gtk::Widget>, label: &str) -> gtk::Button {
    let label = translated(label);
    all::<gtk::Button>(root)
        .into_iter()
        .find(|b| b.label().is_some_and(|l| l == label))
        .unwrap_or_else(|| panic!("no button {label}"))
}

fn entry(dialog: &adw::AlertDialog) -> gtk::Entry {
    all::<gtk::Entry>(dialog).remove(0)
}

pub(crate) fn answer(answers: &Receiver<Answer>) -> Answer {
    let mut answer = None;
    wait_until("the answer", || {
        answer = answers.try_recv().ok();
        answer.is_some()
    });
    pump(Duration::from_millis(100));
    answer.expect("an answer")
}

pub(crate) fn closed(window: &Window) {
    wait_until("no dialog", || window.visible_dialog().is_none());
}

/// Types the PIN and presses Sign.
fn sign(window: &Window, pin: &str) {
    let dialog = dialog(window, "Sign In to ePorezi?");
    entry(&dialog).set_text(pin);
    button(&dialog, "_Sign").emit_clicked();
}

pub(crate) fn close_message(window: &Window, heading: &str) {
    button(&dialog(window, heading), "_Close").emit_clicked();
    closed(window);
}

fn dialog_tells_what_is_signed(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let form = Purpose::TaxForm {
        name: "PP-OPO <test>".to_owned(),
    };
    for (purpose, origin, heading, body) in [
        (
            Purpose::Login,
            PRODUCTION,
            "Sign In to ePorezi?",
            "{portal} asks you to sign in with the certificate of {name}.",
        ),
        (
            form.clone(),
            PRODUCTION,
            "Sign Tax Form?",
            "{portal} asks you to sign {form} with the certificate of {name}.",
        ),
        (
            Purpose::Unknown,
            "https://test.purs.gov.rs",
            "Sign Unknown Document?",
            "{portal} asks you to sign a document with the certificate of {name}.",
        ),
    ] {
        let mut request = desk.request(purpose.clone(), LOGIN);
        origin.clone_into(&mut request.origin);
        let (answers, _) = desk.ask(request);
        let dialog = dialog(window, heading);
        let portal = if origin == PRODUCTION {
            "ePorezi".to_owned()
        } else {
            translated("The ePorezi test portal")
        };
        // A name from the page is text, not markup.
        let expected = translated(body)
            .replace("{portal}", &portal)
            .replace("{form}", "<b>PP-OPO &lt;test&gt;</b>")
            .replace("{name}", "Милица Петровић");
        assert_eq!(dialog.body(), expected);
        assert!(shows(window, &translated_attempts(3)));
        let warning = translated(
            "Steel does not know this document. Read it before you sign. Your signature can be as binding as your handwritten one.",
        );
        assert_eq!(shows(window, &warning), purpose == Purpose::Unknown);
        button(&dialog, "_Cancel").emit_clicked();
        assert_eq!(answer(&answers), Answer::Cancelled);
        closed(window);
    }
    assert_eq!(desk.pins(), 0);
}

pub(crate) fn translated_attempts(number: u32) -> String {
    let text = gettextrs::ngettext(
        "{n} attempt left before the card locks",
        "{n} attempts left before the card locks",
        number,
    );
    text.replace("{n}", &number.to_string())
}

fn pin_has_digits_only(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    let dialog = dialog(window, "Sign In to ePorezi?");
    let entry = entry(&dialog);
    // The PIN does not show and a screen reader gets no digit of it.
    assert!(!entry.property::<bool>("visibility"));
    assert_eq!(entry.input_purpose(), gtk::InputPurpose::Pin);
    let enabled = || dialog.is_response_enabled("sign");
    let insert = |text: &str| {
        let mut position = -1;
        entry.insert_text(text, &mut position);
    };
    assert!(!enabled());
    for wrong in ["12a4", " 1234", "１２３４", "-123"] {
        insert(wrong);
        assert_eq!(entry.text_length(), 0, "{wrong} came in");
    }
    insert("123");
    assert!(!enabled(), "3 digits");
    insert("4");
    assert!(enabled(), "4 digits");
    insert("5678");
    assert!(enabled(), "8 digits");
    insert("9");
    assert_eq!(entry.text_length(), 8);
    entry.set_text("12345");
    assert_eq!(entry.text_length(), 5);

    // The PIN cannot be copied.
    window.clipboard().set_text("before");
    entry.select_region(0, -1);
    let text = entry.delegate().expect("the text widget");
    let _ = text
        .downcast_ref::<gtk::Text>()
        .expect("a text widget")
        .activate_action("clipboard.copy", None);
    pump(Duration::from_millis(100));
    let copied = glib::MainContext::default()
        .block_on(window.clipboard().read_text_future())
        .expect("the clipboard has text");
    assert!(copied.is_some_and(|c| c == "before"), "the PIN was copied");

    button(&dialog, "_Cancel").emit_clicked();
    assert_eq!(answer(&answers), Answer::Cancelled);
    assert_eq!(entry.text_length(), 0, "the PIN stays in the entry");
}

fn signs_with_the_pin_of_the_dialog(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let person = translated("Person");
    for (purpose, message) in [
        (
            Purpose::Login,
            translated("Login signed. Continue on the web page."),
        ),
        (
            Purpose::TaxForm {
                name: "PP-OPO".to_owned(),
            },
            translated("Signed: {name}").replace("{name}", "PP-OPO"),
        ),
        (Purpose::Unknown, translated("Document signed")),
    ] {
        let heading = match purpose {
            Purpose::Login => "Sign In to ePorezi?",
            Purpose::TaxForm { .. } => "Sign Tax Form?",
            Purpose::Unknown => "Sign Unknown Document?",
        };
        let before = desk.pins();
        let (answers, _) = desk.ask(desk.request(purpose, LOGIN));
        let dialog = dialog(window, heading);
        let entry = entry(&dialog);
        entry.set_text(PIN);
        button(&dialog, "_Sign").emit_clicked();
        assert!(matches!(answer(&answers), Answer::Signed(s) if s.len() == 256));
        assert_eq!(entry.text_length(), 0, "the PIN stays in the entry");
        assert_eq!(desk.pins(), before + 1);
        wait_until("the toast", || shows(window, &message));
        closed(window);
        // The data of the card stays on the screen.
        assert!(holds(window, &person));
        widget::<adw::ToastOverlay>(window, "overlay").dismiss_all();
        wait_until("no toast", || !shows(window, &message));
    }
    assert!(!desk.card.lock().unwrap().is_verified(), "no reset");
}

fn wrong_pin(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    sign(window, "0000");
    assert_eq!(answer(&answers), Answer::Failed);
    let message = dialog(window, "Wrong PIN");
    let expected = gettextrs::ngettext(
        "{n} attempt left before the card locks. Nothing was signed. To try again, start again on the web page.",
        "{n} attempts left before the card locks. Nothing was signed. To try again, start again on the web page.",
        2,
    );
    assert_eq!(message.body(), expected.replace("{n}", "2"));
    // No second try in the app: there is no PIN entry and no Sign button.
    assert!(all::<gtk::Entry>(&message).is_empty());
    pump(Duration::from_millis(300));
    assert_eq!(desk.pins(), 1);
    assert_eq!(desk.card.lock().unwrap().attempts_left(), 2);

    // A new request replaces the message.
    let answers = desk.login();
    let dialog = dialog(window, "Sign In to ePorezi?");
    assert!(shows(window, &translated_attempts(2)));
    button(&dialog, "_Cancel").emit_clicked();
    assert_eq!(answer(&answers), Answer::Cancelled);
    closed(window);
    assert_eq!(desk.pins(), 1);
}

fn cancel(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    // With the button and with Escape, also with a complete PIN.
    for escape in [false, true] {
        let answers = desk.login();
        let dialog = dialog(window, "Sign In to ePorezi?");
        entry(&dialog).set_text(PIN);
        if escape {
            dialog.close();
        } else {
            button(&dialog, "_Cancel").emit_clicked();
        }
        assert_eq!(answer(&answers), Answer::Cancelled);
        closed(window);
    }
    assert_eq!(desk.pins(), 0);
}

fn last_attempt(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::OneAttemptLeft, 480, 720);
    let window = &desk.window;

    let answers = desk.login();
    let warning = dialog(window, "Last PIN Attempt");
    assert!(all::<gtk::Entry>(&warning).is_empty());
    button(&warning, "_Cancel").emit_clicked();
    assert_eq!(answer(&answers), Answer::Cancelled);
    closed(window);
    assert_eq!(desk.pins(), 0);

    let answers = desk.login();
    button(&dialog(window, "Last PIN Attempt"), "C_ontinue").emit_clicked();
    let dialog = dialog(window, "Sign In to ePorezi?");
    assert!(shows(window, &translated_attempts(1)));
    assert_eq!(desk.pins(), 0);
    entry(&dialog).set_text(PIN);
    button(&dialog, "_Sign").emit_clicked();
    assert!(matches!(answer(&answers), Answer::Signed(_)));
    assert_eq!(desk.pins(), 1);
}

fn locked_card(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Locked, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    assert_eq!(answer(&answers), Answer::Failed);
    let message = dialog(window, "The Card Is Locked");
    assert_eq!(
        message.body(),
        translated("There are no PIN attempts left. Only the police (MUP) can unlock the card.")
    );
    assert!(all::<gtk::Entry>(window).is_empty());
    close_message(window, "The Card Is Locked");
    assert_eq!(desk.pins(), 0);
}

fn another_program_is_logged_in(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::LoginSurvivesSelection, 480, 720);
    let window = &desk.window;
    // Another program logs in and keeps the card.
    {
        let mut card = desk.card.lock().unwrap();
        let transport = &mut *card;
        transport
            .transaction(End::Leave, &mut |channel| {
                let select = b"\x00\xA4\x04\x00\x0B\xA0\x00\x00\x00\x63PKCS-15";
                channel.transmit(select).expect("select");
                let mut verify = vec![0x00, 0x20, 0x00, 0x80, 0x08];
                verify.extend_from_slice(b"1234\0\0\0\0");
                channel.transmit(&verify).expect("verify");
            })
            .expect("a transaction");
        assert!(card.is_verified());
    }
    let before = desk.pins();
    let answers = desk.login();
    let dialog = dialog(window, "Sign In to ePorezi?");
    assert!(shows(
        window,
        &translated(
            "Another program is logged in to the card. Steel ends that login when you sign."
        )
    ));
    entry(&dialog).set_text(PIN);
    button(&dialog, "_Sign").emit_clicked();
    assert!(matches!(answer(&answers), Answer::Signed(_)));
    assert_eq!(desk.pins(), before + 1);
    assert!(!desk.card.lock().unwrap().is_verified());
}

fn card_removed(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    let dialog = dialog(window, "Sign In to ePorezi?");
    entry(&dialog).set_text(PIN);
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    assert_eq!(answer(&answers), Answer::Failed);
    close_message(window, "The Card Was Removed");
    assert_eq!(desk.pins(), 0);
    assert!(all::<gtk::Entry>(window).is_empty());

    // Another card in a second reader takes the screen.
    desk.worker.send(inserted(READER));
    wait_until("the card", || holds(window, &translated("Person")));
    let answers = desk.login();
    self::dialog(window, "Sign In to ePorezi?");
    desk.worker.send(inserted("Second reader"));
    assert_eq!(answer(&answers), Answer::Failed);
    close_message(window, "The Card Was Changed");
    assert_eq!(desk.pins(), 0);
}

fn page_gone(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let stopped = translated("The web page stopped the request. Nothing was signed.");
    let (answers, cancelled) = desk.ask(desk.request(Purpose::Login, LOGIN));
    let dialog = dialog(window, "Sign In to ePorezi?");
    entry(&dialog).set_text(PIN);
    cancelled.store(true, Ordering::SeqCst);
    window.cancel_signature();
    closed(window);
    wait_until("the toast", || shows(window, &stopped));
    // The answer has no effect on a page that is gone.
    assert_eq!(answer(&answers), Answer::Failed);
    assert_eq!(desk.pins(), 0);

    // The page leaves before the dialog is there.
    let (_, cancelled) = desk.ask(desk.request(Purpose::Login, LOGIN));
    cancelled.store(true, Ordering::SeqCst);
    window.cancel_signature();
    pump(Duration::from_millis(500));
    assert!(window.visible_dialog().is_none());
    assert_eq!(desk.pins(), 0);
}

fn unknown_document(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    // The largest document that the bridge accepts, with a unique start.
    let xml = format!("<data><first/>{}</data>", "x".repeat(10 * 1024 * 1024));
    let (answers, _) = desk.ask(desk.request(Purpose::Unknown, &xml));
    let dialog = dialog(window, "Sign Unknown Document?");
    assert!(dialog.default_response().is_none());
    assert_eq!(
        dialog.response_appearance("sign"),
        adw::ResponseAppearance::Default
    );

    let start = Instant::now();
    button(&dialog, "Show _Document").emit_clicked();
    let text = || {
        window
            .visible_dialog()
            .and_then(|d| all::<gtk::TextView>(&d).pop())
    };
    wait_until("the document", || text().is_some_and(|t| t.is_mapped()));
    pump(Duration::from_millis(200));
    assert!(
        start.elapsed() < Duration::from_secs(3),
        "the document froze the window for {:?}",
        start.elapsed()
    );
    let view = text().expect("the text");
    assert!(!view.is_editable());
    assert!(view.is_monospace());
    let buffer = view.buffer();
    let shown = buffer.text(&buffer.start_iter(), &buffer.end_iter(), false);
    assert!(shown.starts_with("<data><first/>x"));
    assert!(shown.len() <= 50_000);
    assert!(shows(
        window,
        &translated("Only the start of the document shows. Save it to read all of it.")
    ));
    assert!(window.visible_dialog().is_some());
    window.visible_dialog().expect("the document").close();
    wait_until("the question", || {
        window.visible_dialog().and_downcast::<adw::AlertDialog>() == Some(dialog.clone())
    });
    // The user saw the document.
    assert_eq!(dialog.default_response().as_deref(), Some("sign"));
    assert_eq!(
        dialog.response_appearance("sign"),
        adw::ResponseAppearance::Suggested
    );
    button(&dialog, "_Cancel").emit_clicked();
    assert_eq!(answer(&answers), Answer::Cancelled);
    closed(window);

    // A short document shows all of it, and it goes away with the question.
    let (answers, cancelled) = desk.ask(desk.request(Purpose::Unknown, "<data>short</data>"));
    let dialog = self::dialog(window, "Sign Unknown Document?");
    button(&dialog, "Show _Document").emit_clicked();
    wait_until("the document", || text().is_some_and(|t| t.is_mapped()));
    assert!(!shows(
        window,
        &gettext("Only the start of the document shows. Save it to read all of it.")
    ));
    cancelled.store(true, Ordering::SeqCst);
    window.cancel_signature();
    closed(window);
    assert_eq!(answer(&answers), Answer::Failed);
}

fn unknown_operation(application: &adw::Application) {
    let window = open(application, 480, 720);
    window.unknown_operation("GET_PIN_CODE");
    let message = translated("ePorezi asked for something that Steel does not know ({operation})")
        .replace("{operation}", "GET_PIN_CODE");
    wait_until("the toast", || shows(&window, &message));
}

/// A window whose bridge uses these ports.
fn serve(application: &adw::Application, ports: Vec<u16>) -> Window {
    let window = open(application, 480, 720);
    window.start_bridge(Config {
        ports,
        test_portal: false,
    });
    view(&window, "sign-in");
    window
}

fn bridge_status(application: &adw::Application) {
    let ready = translated("Ready");
    let port_busy = translated("Port Busy");
    let not_available = translated("Not Available");
    let try_again = translated("_Try Again");
    let retry = |window: &Window| {
        all::<adw::ButtonRow>(window)
            .into_iter()
            .find(|row| row.title() == try_again && row.is_mapped())
    };

    let window = serve(application, vec![0]);
    assert!(shows(&window, &ready));
    assert!(shows(&window, "ePorezi"));
    assert!(shows(
        &window,
        &translated("Choose “SmartBox” and leave the PIN empty")
    ));
    assert!(retry(&window).is_none());
    // The port is free when the window is closed.
    let port = window.bridge_port().expect("a port");
    window.close();
    pump(Duration::from_millis(100));
    drop(TcpListener::bind((Ipv4Addr::LOCALHOST, port)).expect("the port is free"));

    let busy = TcpListener::bind((Ipv4Addr::LOCALHOST, 0)).expect("a port");
    let busy_port = busy.local_addr().expect("an address").port();
    let window = serve(application, vec![busy_port, 0]);
    assert!(shows(&window, &port_busy));
    assert!(shows(
        &window,
        &translated("Another program uses the ePorezi connection. Close SmartBox and try again.")
    ));
    assert!(window.bridge_port().is_some_and(|p| p != busy_port));
    window.close();

    let window = serve(application, vec![busy_port]);
    assert!(shows(&window, &not_available));
    assert!(window.bridge_port().is_none());
    // The other program ends.
    drop(busy);
    let row = retry(&window).expect("the button");
    assert!(WidgetExt::activate(&row));
    wait_until("ready", || shows(&window, &ready));
    assert_eq!(window.bridge_port(), Some(busy_port));
    assert!(retry(&window).is_none());
}

/// Takes the lock of a card that another program uses. The thread gives it back
/// when the test drops the sender, or after a time, so that a test that fails
/// does not wait for ever.
pub(crate) fn another_program(busy: &Arc<Mutex<()>>) -> Sender<()> {
    let (release, released) = mpsc::channel();
    let (taken, is_taken) = mpsc::channel();
    let busy = Arc::clone(busy);
    std::thread::spawn(move || {
        let _card = busy.lock().unwrap();
        taken.send(()).unwrap();
        let _ = released.recv_timeout(Duration::from_secs(10));
    });
    is_taken.recv().expect("the card is taken");
    release
}

/// A page that speaks to the bridge, up to the list of the readers.
struct Portal(WebSocket<TcpStream>);

impl Portal {
    fn connect(window: &Window) -> Self {
        let port = window.bridge_port().expect("a bridge");
        let stream = TcpStream::connect((Ipv4Addr::LOCALHOST, port)).expect("the bridge listens");
        stream
            .set_read_timeout(Some(Duration::from_secs(15)))
            .expect("a timeout");
        let mut request = format!("ws://127.0.0.1:{port}/")
            .into_client_request()
            .expect("an address");
        request
            .headers_mut()
            .insert("Origin", HeaderValue::from_static(PRODUCTION));
        let (socket, _) = tungstenite::client(request, stream).expect("a WebSocket");
        let mut page = Self(socket);
        page.receive();
        page.ask(
            r#"{"operation":"GET_INFO","input":{"sbSession":"123e4567-e89b-12d3-a456-426614174000","host":""}}"#,
        );
        page
    }

    fn send(&mut self, message: &str) {
        self.0
            .send(tungstenite::Message::text(message.to_owned()))
            .expect("the message goes out");
    }

    fn receive(&mut self) -> String {
        self.0.read().expect("a reply").to_string()
    }

    fn ask(&mut self, message: &str) -> String {
        self.send(message);
        self.receive()
    }
}

const TERMINALS: &str = r#"{"operation":"GET_TERMINALS","input":{"providerId":3}}"#;

fn bridge_stops_while_the_card_is_busy(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    window.start_bridge(Config {
        ports: vec![0],
        ..Config::default()
    });
    let mut page = Portal::connect(window);
    assert!(page.ask(TERMINALS).contains(READER));

    // The read of a new card waits for the other program, and the question of
    // the page waits behind it.
    let release = another_program(&desk.hooks.busy);
    desk.worker.send(inserted(READER));
    page.send(r#"{"operation":"GET_CERTIFICATES","input":{"terminalId":0}}"#);
    pump(Duration::from_millis(300));
    let start = Instant::now();
    WidgetExt::activate_action(window, "win.restart-bridge", None).expect("the action exists");
    assert!(start.elapsed() < Duration::from_secs(3), "restart waits");

    let mut page = Portal::connect(window);
    page.send(TERMINALS);
    pump(Duration::from_millis(300));
    let start = Instant::now();
    window.close();
    assert!(start.elapsed() < Duration::from_secs(3), "close waits");
    assert!(!window.is_visible());
    drop(release);
}

fn quit_waits_for_the_reset(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    let slow = desk.hooks.slow.lock().unwrap();
    sign(window, PIN);
    wait_until("the signature", || {
        desk.hooks.working.load(Ordering::SeqCst)
    });
    // The card has the PIN now.
    application.activate_action("quit", None);
    window.close();
    pump(Duration::from_millis(300));
    assert!(window.is_visible(), "the window closed before the reset");
    assert!(answers.try_recv().is_err());

    drop(slow);
    wait_until("the window closes", || !window.is_visible());
    assert!(matches!(answer(&answers), Answer::Signed(_)));
    assert_eq!(desk.pins(), 1);
    let card = desk.card.lock().unwrap();
    assert!(!card.is_verified(), "no reset");
}

fn close_does_not_wait_for_a_busy_card(application: &adw::Application) {
    // The PIN waits for the card, which another program has.
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    let dialog = dialog(window, "Sign In to ePorezi?");
    let release = another_program(&desk.hooks.busy);
    entry(&dialog).set_text(PIN);
    button(&dialog, "_Sign").emit_clicked();
    pump(Duration::from_millis(200));
    window.close();
    assert!(!window.is_visible(), "close waits for the card");
    drop(release);
    assert_eq!(answer(&answers), Answer::Failed);
    assert_eq!(desk.pins(), 0);

    // The dialog still waits for the user. As for every GNOME dialog, the first
    // close ends the dialog and the next one ends the window.
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let answers = desk.login();
    entry(&self::dialog(window, "Sign In to ePorezi?")).set_text(PIN);
    window.close();
    assert_eq!(answer(&answers), Answer::Cancelled);
    closed(window);
    window.close();
    assert!(!window.is_visible());
    assert_eq!(desk.pins(), 0);
}

fn card_that_did_not_reset(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    let answers = desk.login();
    let slow = desk.hooks.slow.lock().unwrap();
    sign(window, PIN);
    wait_until("the signature", || {
        desk.hooks.working.load(Ordering::SeqCst)
    });
    // The user closes the window, and then the reset fails.
    window.close();
    drop(slow);
    assert_eq!(answer(&answers), Answer::Failed);
    let warning = dialog(window, "Remove the Card Now");
    assert!(window.is_visible(), "the window closed with the warning");
    assert!(warning.body().contains(&translated(
        "The card did not reset. Until you remove it, other programs might sign without your PIN."
    )));
    // Escape, the close button of the window and a new request do not end the
    // warning.
    assert!(!warning.close(), "the warning closes");
    window.close();
    assert!(window.is_visible(), "the window closed with the warning");
    let commands = desk.card.lock().unwrap().received().len();
    let answers = desk.login();
    assert_eq!(answers.try_recv(), Ok(Answer::Failed));
    pump(Duration::from_millis(300));
    assert_eq!(window.visible_dialog().as_ref(), Some(warning.upcast_ref()));
    assert_eq!(desk.card.lock().unwrap().received().len(), commands);
    assert_eq!(desk.pins(), 1);

    // The service stops, so nobody sees the card leave. The user can close the
    // warning, but it comes back with the next request.
    desk.worker
        .send(Message::Reader(ReaderEvent::ServiceUnavailable));
    wait_until("the warning can close", || warning.can_close());
    warning.close();
    closed(window);
    desk.worker.send(inserted(READER));
    wait_until("the card", || holds(window, &translated("Person")));
    let answers = desk.login();
    assert_eq!(answers.try_recv(), Ok(Answer::Failed));
    dialog(window, "Remove the Card Now");
    assert_eq!(desk.pins(), 1);

    // The card leaves, and the next card can sign.
    desk.worker.send(Message::Reader(ReaderEvent::CardRemoved {
        reader: READER.to_owned(),
    }));
    closed(window);
    desk.hooks.no_reset.store(false, Ordering::SeqCst);
    desk.worker.send(inserted(READER));
    wait_until("the card", || holds(window, &translated("Person")));
    let answers = desk.login();
    sign(window, PIN);
    assert!(matches!(answer(&answers), Answer::Signed(_)));
}

/// Without an answer from the card work, the window says nothing that it does
/// not know.
fn worker_that_dies(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    desk.hooks.crash.store(true, Ordering::SeqCst);
    let answers = desk.login();
    sign(window, PIN);
    // The reply is dropped, which the bridge counts as a failure.
    wait_until("the reply is gone", || {
        answers.try_recv() == Err(mpsc::TryRecvError::Disconnected)
    });
    let message = dialog(window, "Remove the Card");
    assert!(message.body().contains(&translated(
        "Steel does not know if the card signed. Check on the web page."
    )));
}

/// A closed dialog must not keep the document and the name in memory.
fn dialog_leaves_the_memory(application: &adw::Application) {
    let desk = Desk::new(application, Scenario::Normal, 480, 720);
    let window = &desk.window;
    let xml: Rc<str> = LOGIN.into();
    let request = desk.request(Purpose::Login, LOGIN);
    let (dialog, entry) = steel::pin_dialog(&request, Some(3), &xml);
    dialog.present(Some(window));
    pump(Duration::from_millis(100));
    entry.set_text(PIN);
    button(&dialog, "Show _Document").emit_clicked();
    pump(Duration::from_millis(100));
    dialog.force_close();
    closed(window);

    let weak = dialog.downgrade();
    drop((dialog, entry));
    pump(Duration::from_millis(300));
    assert!(weak.upgrade().is_none(), "the dialog stays in memory");
    assert_eq!(Rc::strong_count(&xml), 1, "the document stays in memory");
}

/// The dialogs that ask.
fn question_shots(
    application: &adw::Application,
    (width, height): (i32, i32),
    shot: &impl Fn(&Window, &str),
    form: &Purpose,
    document: &str,
) {
    for (name, scenario, purpose, heading) in [
        (
            "pin-login",
            Scenario::Normal,
            Purpose::Login,
            "Sign In to ePorezi?",
        ),
        ("pin-form", Scenario::Normal, form.clone(), "Sign Tax Form?"),
        (
            "pin-unknown",
            Scenario::Normal,
            Purpose::Unknown,
            "Sign Unknown Document?",
        ),
        (
            "pin-last",
            Scenario::OneAttemptLeft,
            Purpose::Login,
            "Last PIN Attempt",
        ),
        (
            "pin-locked",
            Scenario::Locked,
            Purpose::Login,
            "The Card Is Locked",
        ),
    ] {
        let desk = Desk::new(application, scenario, width, height);
        let (_answers, _) = desk.ask(desk.request(purpose, document));
        let dialog = dialog(&desk.window, heading);
        if name == "pin-form" {
            entry(&dialog).set_text("1234");
        }
        shot(&desk.window, name);
        if name == "pin-unknown" {
            button(&dialog, "Show _Document").emit_clicked();
            pump(Duration::from_millis(300));
            shot(&desk.window, "pin-document");
        }
        if name == "pin-last" {
            button(&dialog, "C_ontinue").emit_clicked();
            self::dialog(&desk.window, "Sign In to ePorezi?");
            shot(&desk.window, "pin-last-entry");
        }
        desk.window.destroy();
    }
}

/// The messages and the Sign In view.
fn result_shots(
    application: &adw::Application,
    (width, height): (i32, i32),
    shot: &impl Fn(&Window, &str),
) {
    let desk = Desk::new(application, Scenario::Normal, width, height);
    let _answers = desk.login();
    sign(&desk.window, "0000");
    self::dialog(&desk.window, "Wrong PIN");
    shot(&desk.window, "pin-wrong");
    desk.window.destroy();

    let desk = Desk::new(application, Scenario::Normal, width, height);
    desk.hooks.no_reset.store(true, Ordering::SeqCst);
    let _answers = desk.login();
    sign(&desk.window, PIN);
    self::dialog(&desk.window, "Remove the Card Now");
    shot(&desk.window, "pin-not-reset");
    desk.window.destroy();

    for (name, status) in [
        ("sign-in-ready", BridgeStatus::Ready),
        ("sign-in-port-busy", BridgeStatus::OtherPort),
        ("sign-in-unavailable", BridgeStatus::Unavailable),
    ] {
        let desk = Desk::new(application, Scenario::Normal, width, height);
        desk.window.show_bridge(status);
        view(&desk.window, "sign-in");
        shot(&desk.window, name);
        if name == "sign-in-ready" {
            WidgetExt::activate_action(&desk.window, "win.eporezi-help", None)
                .expect("the action exists");
            wait_until("the help", || desk.window.visible_dialog().is_some());
            shot(&desk.window, "eporezi-help");
        }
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
    let form = Purpose::TaxForm {
        name: "PP-OPO".to_owned(),
    };
    let long = format!(
        "<data>{}</data>",
        "<item name=\"a\">Милица Петровић, Крунска 12а</item>".repeat(2000)
    );
    for (theme, scheme) in [
        ("light", adw::ColorScheme::ForceLight),
        ("dark", adw::ColorScheme::ForceDark),
    ] {
        style.set_color_scheme(scheme);
        for (width, height) in [(360, 720), (1000, 700)] {
            let shot = |window: &Window, name: &str| {
                screenshot(window, &output.join(format!("{name}-{theme}-{width}.png")));
            };
            question_shots(application, (width, height), &shot, &form, &long);
            result_shots(application, (width, height), &shot);
        }
    }
    style.set_color_scheme(adw::ColorScheme::Default);
}
