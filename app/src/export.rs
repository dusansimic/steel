//! The actions "Save PDF" and "Print" of the window.

use std::cell::RefCell;
use std::io;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::sheet::Sheet;
use crate::{State, Window};

#[derive(Debug)]
pub struct Export {
    /// What the actions use. `None` when there is no complete card data.
    sheet: Rc<RefCell<Option<Sheet>>>,
    save: gio::SimpleAction,
    print: gio::SimpleAction,
}

impl Default for Export {
    fn default() -> Self {
        let action = |name| {
            let action = gio::SimpleAction::new(name, None);
            action.set_enabled(false);
            action
        };
        Self {
            sheet: Rc::default(),
            save: action("save-pdf"),
            print: action("print"),
        }
    }
}

impl Export {
    pub fn add_actions(&self, window: &Window) {
        // The action takes its own copy of the data, so it goes on with what
        // the user saw when the card is removed.
        let sheet = Rc::clone(&self.sheet);
        self.save.connect_activate(glib::clone!(
            #[weak]
            window,
            move |_, _| {
                if let Some(sheet) = sheet.borrow().clone() {
                    glib::spawn_future_local(save(window, sheet));
                }
            }
        ));
        let sheet = Rc::clone(&self.sheet);
        self.print.connect_activate(glib::clone!(
            #[weak]
            window,
            move |_, _| {
                if let Some(sheet) = sheet.borrow().clone() {
                    print(&window, &sheet);
                }
            }
        ));
        window.add_action(&self.save);
        window.add_action(&self.print);
    }

    pub fn show_state(&self, state: &State) {
        let sheet = match state {
            State::Card(data) => Sheet::new(data),
            _ => None,
        };
        self.save.set_enabled(sheet.is_some());
        self.print.set_enabled(sheet.is_some());
        self.sheet.replace(sheet);
    }
}

async fn save(window: Window, sheet: Sheet) {
    let filter = gtk::FileFilter::new();
    filter.set_name(Some(&gettext("PDF Documents")));
    filter.add_mime_type("application/pdf");
    let filters = gio::ListStore::new::<gtk::FileFilter>();
    filters.append(&filter);
    let dialog = gtk::FileDialog::builder()
        .title(gettext("Save PDF"))
        .accept_label(gettext("_Save"))
        .initial_name(sheet.file_name())
        .filters(&filters)
        .modal(true)
        .build();
    let file = match dialog.save_future(Some(&window)).await {
        Ok(file) => file,
        Err(error) if error.matches(gtk::DialogError::Dismissed) => return,
        Err(error) => {
            glib::g_warning!("steel", "file dialog: {}", error.message());
            return;
        }
    };
    let result = file
        .path()
        .ok_or_else(|| io::ErrorKind::Unsupported.into())
        .and_then(|path| sheet.save(&path));
    match result {
        Ok(()) => saved(&window, file),
        Err(error) => {
            // The message of the error can have the path, which has a name.
            glib::g_message!("steel", "PDF not written: {}", error.kind());
            alert(&window, &gettext("Could Not Save the PDF"), &reason(&error));
        }
    }
}

fn saved(window: &Window, file: gio::File) {
    let toast = adw::Toast::builder()
        .title(gettext("PDF saved"))
        .button_label(gettext("Open"))
        .build();
    toast.connect_button_clicked(glib::clone!(
        #[weak]
        window,
        move |_| open(&window, &file)
    ));
    window.add_toast(toast);
}

fn open(window: &Window, file: &gio::File) {
    gtk::FileLauncher::new(Some(file)).launch(
        Some(window),
        gio::Cancellable::NONE,
        glib::clone!(
            #[weak]
            window,
            move |result| {
                if result.is_err_and(|error| !error.matches(gtk::DialogError::Dismissed)) {
                    open_failed(&window);
                }
            }
        ),
    );
}

// Not in the closure: xgettext does not find text inside a macro.
fn open_failed(window: &Window) {
    window.add_toast(adw::Toast::new(&gettext("Could Not Open the PDF")));
}

fn print(window: &Window, sheet: &Sheet) {
    let operation = sheet.operation();
    operation.set_allow_async(true);
    operation.connect_done(glib::clone!(
        #[weak]
        window,
        move |operation, result| {
            if result == gtk::PrintOperationResult::Error {
                print_failed(&window, operation.error().as_ref());
            }
        }
    ));
    if let Err(error) = operation.run(gtk::PrintOperationAction::PrintDialog, Some(window)) {
        print_failed(window, Some(&error));
    }
}

fn print_failed(window: &Window, error: Option<&glib::Error>) {
    let message = error.map_or("", glib::Error::message);
    glib::g_message!("steel", "print failed: {message}");
    alert(window, &gettext("Could Not Print"), message);
}

/// The reason in words that the user can act on.
fn reason(error: &io::Error) -> String {
    match error.kind() {
        io::ErrorKind::StorageFull | io::ErrorKind::QuotaExceeded => {
            gettext("There is not enough free space.")
        }
        io::ErrorKind::PermissionDenied | io::ErrorKind::ReadOnlyFilesystem => {
            gettext("You do not have permission to write in this folder.")
        }
        _ => gettext("The file could not be written."),
    }
}

fn alert(window: &Window, title: &str, body: &str) {
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_response("close", &gettext("_Close"));
    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reasons_of_errors() {
        for (kind, text) in [
            (
                io::ErrorKind::StorageFull,
                "There is not enough free space.",
            ),
            (
                io::ErrorKind::ReadOnlyFilesystem,
                "You do not have permission to write in this folder.",
            ),
            (io::ErrorKind::NotFound, "The file could not be written."),
        ] {
            assert_eq!(reason(&kind.into()), text);
        }
    }
}
