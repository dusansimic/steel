//! The Card view: a status page for each state without data, or the card
//! picture and the data.

use std::sync::Arc;

use adw::prelude::*;
use adw::subclass::prelude::*;
use gettextrs::gettext;
use gtk::glib;
use steel_card::time::Date;
use steel_card::{Identity, Role};

use crate::card_picture::CardPicture;
use crate::present::{self, Field};
use crate::reader_art::ReaderArt;
use crate::{CardData, Certificates, Failure, Photo, State};

mod imp {
    use std::cell::RefCell;

    use super::*;

    #[derive(Debug, Default, gtk::CompositeTemplate)]
    #[template(resource = "/me/dusansimic/Steel/card-page.ui")]
    pub struct CardPage {
        #[template_child]
        pub states: TemplateChild<gtk::Stack>,
        #[template_child]
        pub service_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub service_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub close_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub reader_scroll: TemplateChild<gtk::ScrolledWindow>,
        #[template_child]
        pub reader_art: TemplateChild<ReaderArt>,
        #[template_child]
        pub reader_title: TemplateChild<gtk::Label>,
        #[template_child]
        pub reader_description: TemplateChild<gtk::Label>,
        #[template_child]
        pub reader_name: TemplateChild<gtk::Label>,
        #[template_child]
        pub read_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub problem_page: TemplateChild<adw::StatusPage>,
        #[template_child]
        pub retry_button: TemplateChild<gtk::Button>,
        #[template_child]
        pub details: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub atr_row: TemplateChild<adw::ActionRow>,
        #[template_child]
        pub banner: TemplateChild<adw::Banner>,
        #[template_child]
        pub picture: TemplateChild<CardPicture>,
        #[template_child]
        pub export_buttons: TemplateChild<adw::WrapBox>,
        #[template_child]
        pub person_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub person_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub document_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub document_list: TemplateChild<gtk::ListBox>,
        #[template_child]
        pub address_group: TemplateChild<adw::PreferencesGroup>,
        #[template_child]
        pub address_list: TemplateChild<gtk::ListBox>,
        /// The data in the rows. `None` when the page has no personal data.
        pub shown: RefCell<Option<Arc<Identity>>>,
    }

    #[glib::object_subclass]
    impl ObjectSubclass for CardPage {
        const NAME: &'static str = "SteelCardPage";
        type Type = super::CardPage;
        type ParentType = adw::Bin;

        fn class_init(class: &mut Self::Class) {
            CardPicture::ensure_type();
            ReaderArt::ensure_type();
            class.bind_template();
            super::CardPage::bind_template_callbacks(class);
        }

        fn instance_init(object: &glib::subclass::InitializingObject<Self>) {
            object.init_template();
        }
    }

    impl ObjectImpl for CardPage {
        fn constructed(&self) {
            self.parent_constructed();
            // libadwaita does not tell screen readers about a banner.
            self.banner.connect_revealed_notify(|banner| {
                if banner.is_revealed() {
                    crate::announce(
                        banner,
                        &banner.title(),
                        gtk::AccessibleAnnouncementPriority::Medium,
                    );
                }
            });
        }
    }
    impl WidgetImpl for CardPage {}
    impl BinImpl for CardPage {}
}

glib::wrapper! {
    pub struct CardPage(ObjectSubclass<imp::CardPage>)
        @extends adw::Bin, gtk::Widget,
        @implements gtk::Accessible, gtk::Buildable, gtk::ConstraintTarget;
}

#[gtk::template_callbacks]
impl CardPage {
    #[template_callback]
    fn copy_command(&self) {
        let command = self.imp().service_row.subtitle().unwrap_or_default();
        copy(self.upcast_ref(), &command, &gettext("Command copied"));
    }

    pub fn require_restart_for_service(&self) {
        let imp = self.imp();
        imp.service_page.set_description(Some(&gettext(
            "Run this command in a terminal. Then close Steel and start it again.",
        )));
        imp.close_button.set_visible(true);
    }

    /// Returns the text that tells a screen reader about the state.
    pub fn show_state(&self, state: &State, today: Date) -> Option<String> {
        let imp = self.imp();
        if !matches!(state, State::Card(_)) {
            self.clear();
        }
        let (page, announcement) = match state {
            State::Starting => ("starting", None),
            State::ServiceUnavailable => (
                "service",
                Some(gettext("Smart Card Service Is Not Running")),
            ),
            State::NoReader => (
                "reader",
                Some(self.show_reader(
                    &gettext("Connect a Card Reader"),
                    &gettext("Your card shows as soon as a reader is connected."),
                    None,
                )),
            ),
            State::NoCard { reader } => (
                "reader",
                Some(self.show_reader(
                    &gettext("Insert Your ID Card"),
                    &gettext("Put the card in the reader with the chip first."),
                    Some(reader),
                )),
            ),
            State::Reading => ("reading", Some(gettext("Reading Card…"))),
            State::CardWaiting { reader } => (
                "reader",
                Some(self.show_reader(
                    &gettext("Card Not Read Yet"),
                    &gettext("Steel reads this card only when you ask."),
                    Some(reader),
                )),
            ),
            State::Card(data) => {
                self.show_card(data, today);
                ("card", Some(gettext("Card data is shown")))
            }
            State::NotRecognised { atr } => (
                "problem",
                Some(self.show_problem(
                    "dialog-question-symbolic",
                    &gettext("Card Not Recognised"),
                    &gettext(
                        "Check that this is a Serbian ID card and that the chip goes in first. Then try again.",
                    ),
                    atr,
                )),
            ),
            State::Failed(Failure::InUse) => (
                "problem",
                Some(self.show_problem(
                    "dialog-warning-symbolic",
                    &gettext("Card Is in Use"),
                    &gettext("Another program uses the card. Wait until it is done, then try again."),
                    &[],
                )),
            ),
            State::Failed(Failure::Other) => (
                "problem",
                Some(self.show_problem(
                    "dialog-warning-symbolic",
                    &gettext("Could Not Read the Card"),
                    &gettext("Remove the card and insert it again, or try again."),
                    &[],
                )),
            ),
        };
        imp.states.set_visible_child_name(page);
        // A card that waits stays still and has a button to read it.
        let waiting = matches!(state, State::CardWaiting { .. });
        imp.reader_art.set_still(waiting);
        imp.read_button.set_visible(waiting);
        if waiting {
            imp.read_button.grab_focus();
        } else if page == "problem" {
            imp.retry_button.grab_focus();
        }
        announcement
    }

    fn show_reader(&self, title: &str, description: &str, reader: Option<&str>) -> String {
        let imp = self.imp();
        imp.reader_art.set_has_reader(reader.is_some());
        imp.reader_title.set_label(title);
        imp.reader_description.set_label(description);
        imp.reader_name.set_label(reader.unwrap_or_default());
        imp.reader_name.set_visible(reader.is_some());
        // In a low window, the keyboard scrolls the page, so the area needs a
        // name for screen readers.
        imp.reader_scroll
            .update_property(&[gtk::accessible::Property::Label(title)]);
        title.to_owned()
    }

    fn show_problem(&self, icon: &str, title: &str, description: &str, atr: &[u8]) -> String {
        let imp = self.imp();
        imp.problem_page.set_icon_name(Some(icon));
        imp.problem_page.set_title(title);
        imp.problem_page.set_description(Some(description));
        imp.details.set_visible(!atr.is_empty());
        let code: Vec<String> = atr.iter().map(|byte| format!("{byte:02X}")).collect();
        imp.atr_row.set_subtitle(&code.join(" "));
        title.to_owned()
    }

    fn show_card(&self, data: &CardData, today: Date) {
        let imp = self.imp();
        let same = imp
            .shown
            .borrow()
            .as_ref()
            .is_some_and(|shown| Arc::ptr_eq(shown, &data.identity));
        // The photo and the certificates come later. Do not make the rows
        // again for them, so that the focus and the scroll position stay.
        if !same {
            self.clear();
            imp.shown.replace(Some(Arc::clone(&data.identity)));
            let identity = &data.identity;
            imp.picture.set_identity(
                identity,
                present::document_status(&identity.document, today),
            );
            fill(
                &imp.person_group,
                &imp.person_list,
                &present::person_fields(identity),
            );
            fill(
                &imp.document_group,
                &imp.document_list,
                &present::document_fields(identity),
            );
            fill(
                &imp.address_group,
                &imp.address_list,
                &present::address_fields(identity),
            );
        }
        imp.picture.set_photo(&data.photo);
        imp.export_buttons
            .set_visible(!matches!(data.photo, Photo::Pending));
        // With a damaged certificate, we do not know what the card has.
        imp.banner.set_revealed(matches!(
            &data.certificates,
            Certificates::Read { list, damaged: false }
                if list.iter().all(|c| c.role != Role::Authentication)
        ));
    }

    /// Removes all data of the card from the page.
    fn clear(&self) {
        let imp = self.imp();
        imp.shown.replace(None);
        imp.picture.clear();
        imp.export_buttons.set_visible(false);
        imp.banner.set_revealed(false);
        for list in [&imp.person_list, &imp.document_list, &imp.address_list] {
            list.remove_all();
        }
    }
}

fn fill(group: &adw::PreferencesGroup, list: &gtk::ListBox, fields: &[Field]) {
    group.set_visible(!fields.is_empty());
    for field in fields {
        list.append(&row(field));
    }
}

/// A row with a value and, for some values, a copy button. The button shows its
/// message with the action `win.toast`.
pub(crate) fn row(field: &Field) -> adw::ActionRow {
    let row = adw::ActionRow::builder()
        // Data of the card is not markup.
        .use_markup(false)
        .title(&field.label)
        .subtitle(&field.value)
        .subtitle_selectable(true)
        .css_classes(["property"])
        .build();
    if let Some(copyable) = field.copy {
        let button = gtk::Button::builder()
            .icon_name("edit-copy-symbolic")
            .tooltip_text(copyable.button_label())
            .valign(gtk::Align::Center)
            .css_classes(["flat"])
            .build();
        button.update_property(&[gtk::accessible::Property::Label(&copyable.button_label())]);
        let value = field.value.clone();
        button.connect_clicked(move |button| {
            copy(button.upcast_ref(), &value, &copyable.copied_message());
        });
        row.add_suffix(&button);
    }
    row
}

fn copy(widget: &gtk::Widget, text: &str, message: &str) {
    widget.clipboard().set_text(text);
    // The window shows the toast. Without a window there is nothing to show.
    let _ = widget.activate_action("win.toast", Some(&message.to_variant()));
}
