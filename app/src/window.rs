use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};
use steel_bridge::{Config, SignRequest};

use crate::bridge::{self, Bridge, BridgeStatus, PageEvent, PageReply};
use crate::browser::{self, Browser};
use crate::browser_support::{BrowserSupport, Status as BrowserStatus};
use crate::card_page::CardPage;
use crate::export::Export;
use crate::pin_change::PinChange;
use crate::sign_in_page::SignInPage;
use crate::signing::{self, Signing};
use crate::worker::{Insertion, Message, Update, Worker};
use crate::{State, menu_names, portals, present, window_state};

mod imp {
    use std::cell::{Cell, OnceCell, RefCell};

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/dusansimic/Steel/window.ui")]
    pub struct Window {
        #[template_child]
        pub toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub views: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub menu_button: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub card_page: TemplateChild<CardPage>,
        #[template_child]
        pub sign_in_page: TemplateChild<SignInPage>,
        pub worker: OnceCell<Worker>,
        /// The insertion that the last state of the worker is about.
        pub insertion: Cell<Insertion>,
        pub export: Export,
        pub(crate) pin_change: PinChange,
        pub(crate) browser: Browser,
        /// The name of the last state, so that a state is announced one time.
        pub state_name: Cell<&'static str>,
        /// The `ePorezi` bridge, while the window is open.
        pub(crate) bridge: RefCell<Option<Bridge>>,
        pub bridge_config: OnceCell<Config>,
        pub(crate) signing: Signing,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for Window {
        const NAME: &'static str = "SteelWindow";
        type Type = super::Window;
        type ParentType = adw::ApplicationWindow;

        fn class_init(class: &mut Self::Class) {
            CardPage::ensure_type();
            SignInPage::ensure_type();
            class.bind_template();
        }

        fn instance_init(object: &glib::subclass::InitializingObject<Self>) {
            object.init_template();
        }
    }

    impl ObjectImpl for Window {
        fn constructed(&self) {
            self.parent_constructed();
            self.obj().add_actions();
            self.export.add_actions(&self.obj());
            self.pin_change.add_actions(&self.obj());
            browser::add_actions(&self.obj());
            window_state::restore(&*self.obj());
            menu_names::name_menu_items(&self.menu_button);
        }

        fn dispose(&self) {
            // Waits until the port is free.
            drop(self.bridge.take());
        }
    }

    impl WidgetImpl for Window {}

    impl WindowImpl for Window {
        fn close_request(&self) -> glib::Propagation {
            // The card can still work with the PIN.
            if !signing::may_close(&self.obj()) {
                return glib::Propagation::Stop;
            }
            window_state::save(&*self.obj());
            drop(self.bridge.take());
            self.parent_close_request()
        }
    }

    impl ApplicationWindowImpl for Window {}
    impl AdwApplicationWindowImpl for Window {}
}

glib::wrapper! {
    pub struct Window(ObjectSubclass<imp::Window>)
        @extends adw::ApplicationWindow, gtk::ApplicationWindow, gtk::Window, gtk::Widget,
        @implements gio::ActionGroup, gio::ActionMap, gtk::Accessible, gtk::Buildable,
            gtk::ConstraintTarget, gtk::Native, gtk::Root, gtk::ShortcutManager;
}

impl Window {
    /// A window that shows the states of `worker`.
    #[must_use]
    pub fn new(application: &adw::Application, worker: Worker) -> Self {
        let window: Self = glib::Object::builder()
            .property("application", application)
            .build();
        let states = worker.states.clone();
        // The window is new, so the cell is empty.
        let _ = window.imp().worker.set(worker);
        window.show_state(&State::Starting);
        glib::spawn_future_local(glib::clone!(
            #[weak]
            window,
            async move {
                while let Ok(Update { insertion, state }) = states.recv().await {
                    window.imp().insertion.set(insertion);
                    window.show_state(&state);
                }
            }
        ));
        window
    }

    /// Makes the window show `state`, and only the data that it contains.
    pub fn show_state(&self, state: &State) {
        let imp = self.imp();
        let today = present::today();
        let announcement = imp.card_page.show_state(state, today);
        imp.sign_in_page.show_state(state, today);
        imp.export.show_state(state);
        imp.pin_change.show_state(state);
        self.update_pin_change();
        if imp.state_name.replace(state.name()) != state.name() {
            glib::g_debug!("steel", "state: {}", state.name());
            if let Some(text) = announcement {
                self.announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
            }
        }
    }

    /// Serves the web page until the window closes.
    pub fn start_bridge(&self, config: Config) {
        // Only the first call sets the ports of this window.
        let _ = self.imp().bridge_config.set(config);
        self.restart_bridge();
    }

    fn restart_bridge(&self) {
        let imp = self.imp();
        let (Some(config), Some(worker)) = (imp.bridge_config.get(), imp.worker.get()) else {
            return;
        };
        // Free the ports before the new server takes one.
        drop(imp.bridge.take());
        let (server, status, events) = bridge::start(config, worker.clone());
        imp.bridge.replace(server);
        self.show_bridge(status);
        glib::spawn_future_local(glib::clone!(
            #[weak(rename_to = window)]
            self,
            async move {
                while let Ok(event) = events.recv().await {
                    match event {
                        PageEvent::Sign(request, reply) => window.ask_to_sign(*request, reply),
                        PageEvent::Cancelled => window.cancel_signature(),
                        PageEvent::Unknown(operation) => window.unknown_operation(&operation),
                    }
                }
            }
        ));
    }

    /// Shows the state of the browser support, and lets the user change it.
    pub fn set_browser_support(&self, support: BrowserSupport) {
        browser::set(self, support);
    }

    pub(crate) fn browser(&self) -> &Browser {
        &self.imp().browser
    }

    pub(crate) fn show_browser(&self, status: BrowserStatus, can_remove: bool) {
        self.imp().sign_in_page.show_browser(status, can_remove);
    }

    /// The Flatpak gets the card service only at its start.
    pub fn require_restart_for_service(&self) {
        self.imp().card_page.require_restart_for_service();
    }

    /// The port of the bridge. `None` without a bridge.
    #[must_use]
    pub fn bridge_port(&self) -> Option<u16> {
        self.imp().bridge.borrow().as_ref().map(Bridge::port)
    }

    pub fn show_bridge(&self, status: BridgeStatus) {
        self.imp().sign_in_page.show_bridge(status);
    }

    /// Asks the user to sign. The answer goes to `reply`.
    pub fn ask_to_sign(&self, request: SignRequest, reply: Box<dyn PageReply>) {
        signing::start(self, request, reply);
    }

    /// The page does not wait for the last signature any more.
    pub fn cancel_signature(&self) {
        signing::cancel(self);
    }

    /// The page asked for an operation that Steel does not know.
    pub fn unknown_operation(&self, operation: &str) {
        signing::unknown_operation(self, operation);
    }

    pub(crate) fn signing(&self) -> &Signing {
        &self.imp().signing
    }

    pub(crate) fn pin_change(&self) -> &PinChange {
        &self.imp().pin_change
    }

    /// Call it when a signature or a PIN change starts or ends.
    pub(crate) fn update_pin_change(&self) {
        let imp = self.imp();
        imp.pin_change.update(imp.signing.is_active());
    }

    /// The insertion of the card on the screen.
    pub(crate) fn insertion(&self) -> Insertion {
        self.imp().insertion.get()
    }

    pub(crate) fn ask_worker(&self, message: Message) {
        if let Some(worker) = self.imp().worker.get() {
            worker.send(message);
        }
    }

    pub(crate) fn add_toast(&self, toast: adw::Toast) {
        self.imp().toasts.add_toast(toast);
    }

    fn add_actions(&self) {
        let retry = gio::ActionEntry::builder("retry")
            .activate(|window: &Self, _, _| {
                if let Some(worker) = window.imp().worker.get() {
                    worker.send(Message::Retry(window.imp().insertion.get()));
                }
            })
            .build();
        let toast = gio::ActionEntry::builder("toast")
            .parameter_type(Some(glib::VariantTy::STRING))
            .activate(|window: &Self, _, message| {
                if let Some(message) = message.and_then(glib::Variant::str) {
                    window.imp().toasts.add_toast(adw::Toast::new(message));
                }
            })
            .build();
        let show_view = gio::ActionEntry::builder("show-view")
            .parameter_type(Some(glib::VariantTy::STRING))
            .activate(|window: &Self, _, name| {
                if let Some(name) = name.and_then(glib::Variant::str) {
                    window.imp().views.set_visible_child_name(name);
                }
            })
            .build();
        let restart_bridge = gio::ActionEntry::builder("restart-bridge")
            .activate(|window: &Self, _, _| window.restart_bridge())
            .build();
        let open_portal = gio::ActionEntry::builder("open-portal")
            .parameter_type(Some(glib::VariantTy::STRING))
            .activate(|window: &Self, _, name| {
                let test_portal = window
                    .imp()
                    .bridge_config
                    .get()
                    .is_some_and(|config| config.test_portal);
                let name = name.and_then(glib::Variant::str);
                let url = name.and_then(|name| portals::url(name, test_portal));
                match (name, url) {
                    (Some("euprava"), Some(url)) => browser::open_euprava(window, url),
                    (_, Some(url)) => portals::open(window, url),
                    _ => {}
                }
            })
            .build();
        let eporezi_help = gio::ActionEntry::builder("eporezi-help")
            .activate(|window: &Self, _, _| portals::eporezi_help().present(Some(window)))
            .build();
        self.add_action_entries([
            retry,
            toast,
            show_view,
            restart_bridge,
            open_portal,
            eporezi_help,
        ]);
    }
}
