//! The Sign In view: the portals, the browser support, the `ePorezi` connection,
//! the certificates of the card and the PIN attempts.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use steel_card::time::Date;
use steel_card::{Certificate, Role};

use crate::present::{self, Level};
use crate::{BridgeStatus, BrowserStatus, Certificates, State, certificate_dialog, menu_names};

mod imp {
    use std::cell::RefCell;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/dusansimic/Steel/sign-in-page.ui")]
    pub struct SignInPage {
        #[template_child]
        pub attempts_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub attempts_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub status_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub browser_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub browser_state: TemplateChild<gtk::Label>,
        #[template_child]
        pub browser_menu: TemplateChild<gtk::MenuButton>,
        #[template_child]
        pub browser_button: TemplateChild<adw::ButtonRow>,
        #[template_child]
        pub bridge_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub bridge_state: TemplateChild<gtk::Label>,
        #[template_child]
        pub bridge_retry: TemplateChild<adw::ButtonRow>,
        #[template_child]
        pub certificates_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub certificates: TemplateChild<gtk::ListBox>,
        /// The open details and their certificate (DER).
        pub details: RefCell<Option<(Vec<u8>, adw::Dialog)>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for SignInPage {
        const NAME: &'static str = "SteelSignInPage";
        type Type = super::SignInPage;
        type ParentType = adw::Bin;

        fn class_init(class: &mut Self::Class) {
            class.bind_template();
        }

        fn instance_init(object: &glib::subclass::InitializingObject<Self>) {
            object.init_template();
        }
    }

    impl ObjectImpl for SignInPage {
        fn constructed(&self) {
            self.parent_constructed();
            menu_names::name_menu_items(&self.browser_menu);
        }
    }
    impl WidgetImpl for SignInPage {}
    impl BinImpl for SignInPage {}
}

glib::wrapper! {
    pub struct SignInPage(ObjectSubclass<imp::SignInPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

impl SignInPage {
    pub fn show_state(&self, state: &State, today: Date) {
        let imp = self.imp();
        imp.certificates.remove_all();
        imp.certificates_group.set_description(None);
        self.show_attempts(state);
        self.close_old_details(state);
        let (title, description) = match state {
            State::Card(data) => match &data.certificates {
                Certificates::Read { list, damaged } if !list.is_empty() => {
                    self.fill(list, today);
                    let note = damaged.then(|| {
                        gettext("A certificate on this card is damaged and does not show.")
                    });
                    imp.certificates_group.set_description(note.as_deref());
                    return;
                }
                Certificates::Read { .. } => (
                    gettext("No Certificates"),
                    gettext("This card has no certificates."),
                ),
                Certificates::Pending => (gettext("Reading Certificates…"), String::new()),
                Certificates::Unreadable => (
                    gettext("Certificates Could Not Be Read"),
                    gettext("Remove the card and insert it again."),
                ),
            },
            State::CardWaiting { .. } => (
                gettext("Card Not Read Yet"),
                gettext("Read the card to see its certificates."),
            ),
            _ => (
                gettext("No Card"),
                gettext("Insert your ID card to see its certificates."),
            ),
        };
        let row = adw::ActionRow::builder()
            .title(&title)
            .subtitle(&description)
            .build();
        imp.certificates.append(&row);
    }

    /// `can_remove` is true when Steel has files to delete.
    pub fn show_browser(&self, status: BrowserStatus, can_remove: bool) {
        let imp = self.imp();
        let (subtitle, state, level, button) = match status {
            BrowserStatus::Installed => (
                gettext(
                    "The module is installed. See eUprava Help if your browser does not find the card.",
                ),
                gettext("Installed"),
                Level::Good,
                None,
            ),
            BrowserStatus::NotInstalled => (
                gettext("The browser cannot use your card for eUprava yet"),
                gettext("Not Installed"),
                Level::Warning,
                Some(gettext("_Install")),
            ),
            BrowserStatus::UpdateAvailable => (
                gettext("This version of Steel has a different module"),
                gettext("Update Available"),
                Level::Warning,
                Some(gettext("_Update")),
            ),
            BrowserStatus::NeedsAttention => (
                gettext("The settings file was changed or cannot be read"),
                gettext("Needs Attention"),
                Level::Bad,
                Some(gettext("_Replace…")),
            ),
            BrowserStatus::Unavailable => (
                gettext("This build of Steel has no browser module"),
                gettext("Not Available"),
                Level::Bad,
                None,
            ),
        };
        imp.browser_row.set_subtitle(&subtitle);
        imp.browser_state.set_label(&state);
        imp.browser_state
            .set_css_classes(&["heading", level.css_class()]);
        imp.browser_menu.set_visible(can_remove);
        imp.browser_button.set_visible(button.is_some());
        imp.browser_button.set_title(&button.unwrap_or_default());
        imp.browser_row.set_visible(true);
        imp.status_group.set_visible(true);
    }

    pub fn show_bridge(&self, status: BridgeStatus) {
        let imp = self.imp();
        // Ready at the start of the window is not news.
        let news = imp.bridge_row.is_visible() || status != BridgeStatus::Ready;
        let (subtitle, state, level) = match status {
            BridgeStatus::Ready => (
                gettext("Active while this window is open"),
                gettext("Ready"),
                Level::Good,
            ),
            BridgeStatus::OtherPort => (
                gettext(
                    "Another program uses the ePorezi connection. Close SmartBox and try again.",
                ),
                gettext("Port Busy"),
                Level::Warning,
            ),
            BridgeStatus::Unavailable => (
                gettext("Other programs use all ePorezi ports. Close SmartBox and try again."),
                gettext("Not Available"),
                Level::Bad,
            ),
        };
        if news {
            crate::announce(
                self,
                &format!("{state}. {subtitle}"),
                gtk::AccessibleAnnouncementPriority::Medium,
            );
        }
        imp.bridge_row.set_subtitle(&subtitle);
        imp.bridge_state.set_label(&state);
        imp.bridge_state
            .set_css_classes(&["heading", level.css_class()]);
        imp.bridge_retry.set_visible(status != BridgeStatus::Ready);
        imp.bridge_row.set_visible(true);
        imp.status_group.set_visible(true);
    }

    fn show_attempts(&self, state: &State) {
        let imp = self.imp();
        let warning = match state {
            State::Card(data) => data.attempts.and_then(present::attempts_warning),
            _ => None,
        };
        // A warning that shows now is told one time, also from the Card view.
        if let Some(warning) = &warning
            && !(imp.attempts_group.is_visible() && imp.attempts_row.title() == warning.title)
        {
            crate::announce(
                self,
                &format!("{}. {}", warning.title, warning.detail),
                gtk::AccessibleAnnouncementPriority::High,
            );
        }
        imp.attempts_group.set_visible(warning.is_some());
        let Some(warning) = warning else {
            return;
        };
        imp.attempts_row.set_title(&warning.title);
        imp.attempts_row.set_subtitle(&warning.detail);
        let (style, old) = if warning.severe {
            ("last-attempt", "low-attempts")
        } else {
            ("low-attempts", "last-attempt")
        };
        imp.attempts_row.remove_css_class(old);
        imp.attempts_row.add_css_class(style);
    }

    /// The details have personal data, so they go away with the certificate.
    fn close_old_details(&self, state: &State) {
        let there = |der: &[u8]| {
            matches!(state, State::Card(data) if matches!(
                &data.certificates,
                Certificates::Read { list, .. } if list.iter().any(|c| c.der == der)
            ))
        };
        // The borrow ends before the dialog closes.
        let old = self
            .imp()
            .details
            .borrow_mut()
            .take_if(|(der, _)| !there(der));
        if let Some((_, dialog)) = old {
            dialog.force_close();
        }
    }

    fn show_details(&self, certificate: &Certificate) {
        let dialog = certificate_dialog::certificate_dialog(certificate);
        dialog.present(Some(self));
        self.imp()
            .details
            .replace(Some((certificate.der.clone(), dialog)));
    }

    fn fill(&self, certificates: &[Certificate], today: Date) {
        let mut certificates: Vec<&Certificate> = certificates.iter().collect();
        certificates.sort_by_key(|c| c.role != Role::Authentication);
        for certificate in certificates {
            let text = present::certificate_row(certificate, today);
            let row = adw::ActionRow::builder()
                .title(&text.name)
                .subtitle(&text.detail)
                .activatable(true)
                .build();
            let state = gtk::Label::builder()
                .label(&text.state.text)
                .css_classes(["heading", text.state.level.css_class()])
                .build();
            row.add_suffix(&state);
            row.add_suffix(&gtk::Image::from_icon_name("go-next-symbolic"));
            let certificate = certificate.clone();
            row.connect_activated(glib::clone!(
                #[weak(rename_to = page)]
                self,
                move |_| page.show_details(&certificate)
            ));
            self.imp().certificates.append(&row);
        }
        // Its action is off while a signature runs.
        let change = adw::ButtonRow::builder()
            .title(gettext("_Change PIN…"))
            .use_underline(true)
            .action_name("win.change-pin")
            .build();
        self.imp().certificates.append(&change);
    }
}
