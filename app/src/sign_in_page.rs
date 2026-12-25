//! The Sign In view. It shows the certificates of the card.

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use steel_card::time::Date;
use steel_card::{Certificate, Role};

use crate::present;
use crate::{Certificates, State};

mod imp {
    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/dusansimic/Steel/sign-in-page.ui")]
    pub struct SignInPage {
        #[template_child]
        pub states: TemplateChild<gtk::Stack>,
        #[template_child]
        pub empty_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub certificates_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub certificates: TemplateChild<gtk::ListBox>,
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

    impl ObjectImpl for SignInPage {}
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
        let (title, description) = match state {
            State::Card(data) => match &data.certificates {
                Certificates::Read { list, damaged } if !list.is_empty() => {
                    self.fill(list, today);
                    let note = damaged.then(|| {
                        gettext("A certificate on this card is damaged and does not show.")
                    });
                    imp.certificates_group.set_description(note.as_deref());
                    imp.states.set_visible_child_name("certificates");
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
        imp.empty_page.set_title(&title);
        imp.empty_page
            .set_description((!description.is_empty()).then_some(description.as_str()));
        imp.states.set_visible_child_name("empty");
    }

    fn fill(&self, certificates: &[Certificate], today: Date) {
        let mut certificates: Vec<&Certificate> = certificates.iter().collect();
        certificates.sort_by_key(|c| c.role != Role::Authentication);
        for certificate in certificates {
            let text = present::certificate_row(certificate, today);
            let row = adw::ActionRow::builder()
                .title(&text.name)
                .subtitle(&text.detail)
                .build();
            let state = gtk::Label::builder()
                .label(&text.state.text)
                .css_classes(["heading", text.state.level.css_class()])
                .build();
            row.add_suffix(&state);
            self.imp().certificates.append(&row);
        }
    }
}
