use adw::prelude::*;
use adw::subclass::prelude::*;
use gtk::{gio, glib};

use crate::card_page::CardPage;
use crate::export::Export;
use crate::sign_in_page::SignInPage;
use crate::worker::{Insertion, Message, Update, Worker};
use crate::{State, present, window_state};

mod imp {
    use std::cell::{Cell, OnceCell};

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/dusansimic/Steel/window.ui")]
    pub struct Window {
        #[template_child]
        pub toasts: TemplateChild<adw::ToastOverlay>,
        #[template_child]
        pub views: TemplateChild<adw::ViewStack>,
        #[template_child]
        pub card_page: TemplateChild<CardPage>,
        #[template_child]
        pub sign_in_page: TemplateChild<SignInPage>,
        pub worker: OnceCell<Worker>,
        /// The insertion that the last state of the worker is about.
        pub insertion: Cell<Insertion>,
        pub export: Export,
        /// The name of the last state, so that a state is announced one time.
        pub state_name: Cell<&'static str>,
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
            window_state::restore(&*self.obj());
        }
    }

    impl WidgetImpl for Window {}

    impl WindowImpl for Window {
        fn close_request(&self) -> glib::Propagation {
            window_state::save(&*self.obj());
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
        if imp.state_name.replace(state.name()) != state.name() {
            glib::g_debug!("steel", "state: {}", state.name());
            if let Some(text) = announcement {
                self.announce(&text, gtk::AccessibleAnnouncementPriority::Medium);
            }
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
        self.add_action_entries([retry, toast, show_view]);
    }
}
