//! Names of menu items for screen readers.

use adw::prelude::*;
use gtk::glib;

/// GTK 4.22 gives the items of a menu model no accessible name: each item says
/// that a label inside it names it, but that label is not in the accessibility
/// tree. This names each item with its own text.
///
/// The end to end test of the names fails if GTK changes the widgets.
pub(crate) fn name_menu_items(button: &gtk::MenuButton) {
    fn walk(widget: &gtk::Widget) {
        if widget.type_().name() == "GtkModelButton" {
            let text: Option<glib::GString> = widget.property("text");
            if let Some(text) = text {
                widget.reset_relation(gtk::AccessibleRelation::LabelledBy);
                // The underscore marks the mnemonic.
                widget.update_property(&[gtk::accessible::Property::Label(&text.replace('_', ""))]);
            }
        }
        let mut child = widget.first_child();
        while let Some(widget) = child {
            walk(&widget);
            child = widget.next_sibling();
        }
    }
    if let Some(popover) = button.popover() {
        // GTK sets the relation again when an item changes, so name the items
        // each time the menu shows.
        popover.connect_map(|popover| walk(popover.upcast_ref()));
    }
}
