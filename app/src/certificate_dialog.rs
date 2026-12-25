//! The details of one certificate of the card.

use adw::prelude::*;
use gettextrs::gettext;
use gtk::gio;
use steel_card::Certificate;

use crate::{card_page, present};

pub(crate) fn certificate_dialog(certificate: &Certificate) -> adw::Dialog {
    let list = gtk::ListBox::builder()
        .selection_mode(gtk::SelectionMode::None)
        .css_classes(["boxed-list"])
        .build();
    for field in present::certificate_fields(certificate) {
        let row = card_page::row(&field);
        // The numbers are easier to compare in a fixed width.
        if field.copy.is_some() {
            row.add_css_class("code");
        }
        list.append(&row);
    }
    let group = adw::PreferencesGroup::new();
    group.add(&list);
    let page = adw::PreferencesPage::new();
    page.add(&group);

    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&page));
    let toolbar = adw::ToolbarView::new();
    toolbar.add_top_bar(&adw::HeaderBar::new());
    toolbar.set_content(Some(&toasts));
    let dialog = adw::Dialog::builder()
        .title(gettext("Certificate"))
        .content_width(460)
        .content_height(640)
        .child(&toolbar)
        .build();

    // The window has this action too, but its toast would be behind the dialog.
    let toast = gio::SimpleAction::new("toast", Some(gtk::glib::VariantTy::STRING));
    toast.connect_activate(move |_, message| {
        if let Some(message) = message.and_then(gtk::glib::Variant::str) {
            toasts.add_toast(adw::Toast::new(message));
        }
    });
    let actions = gio::SimpleActionGroup::new();
    actions.add_action(&toast);
    dialog.insert_action_group("win", Some(&actions));
    dialog
}
