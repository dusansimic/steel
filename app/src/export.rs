//! The actions "Save PDF" and "Print" of the window.

use std::cell::{Cell, RefCell};
use std::io;
use std::path::PathBuf;
use std::rc::Rc;

use adw::prelude::*;
use gettextrs::gettext;
use gtk::{gio, glib};

use crate::sheet::{Sheet, write_file};
use crate::{State, Window};

/// One export runs at a time: a save from the dialog to the end of the write,
/// or a print until GTK is done with it.
#[derive(Debug, Default)]
pub struct Export {
    shared: Rc<Shared>,
}

#[derive(Debug)]
struct Shared {
    /// What the actions use. `None` when there is no complete card data.
    sheet: RefCell<Option<Sheet>>,
    running: Cell<bool>,
    save: gio::SimpleAction,
    print: gio::SimpleAction,
}

impl Default for Shared {
    fn default() -> Self {
        let action = |name| {
            let action = gio::SimpleAction::new(name, None);
            action.set_enabled(false);
            action
        };
        Self {
            sheet: RefCell::default(),
            running: Cell::default(),
            save: action("save-pdf"),
            print: action("print"),
        }
    }
}

impl Shared {
    fn update(&self) {
        let enabled = !self.running.get() && self.sheet.borrow().is_some();
        self.save.set_enabled(enabled);
        self.print.set_enabled(enabled);
    }

    /// The data for a new export. It is a copy, so the export goes on with what
    /// the user saw when the card is removed.
    fn begin(self: &Rc<Self>) -> Option<(Sheet, Running)> {
        if self.running.get() {
            return None;
        }
        let sheet = self.sheet.borrow().clone()?;
        self.running.set(true);
        self.update();
        Some((sheet, Running(Rc::clone(self))))
    }
}

/// An export that runs. It ends when this is dropped.
struct Running(Rc<Shared>);

impl Drop for Running {
    fn drop(&mut self) {
        self.0.running.set(false);
        self.0.update();
    }
}

impl Export {
    pub fn add_actions(&self, window: &Window) {
        let shared = &self.shared;
        // Weak: `shared` owns the action, and the action owns the closure.
        shared.save.connect_activate(glib::clone!(
            #[weak]
            window,
            #[weak]
            shared,
            move |_, _| {
                if let Some((sheet, running)) = shared.begin() {
                    glib::spawn_future_local(save(window, sheet, running));
                }
            }
        ));
        shared.print.connect_activate(glib::clone!(
            #[weak]
            window,
            #[weak]
            shared,
            move |_, _| {
                if let Some((sheet, running)) = shared.begin() {
                    print(&window, &sheet, running);
                }
            }
        ));
        window.add_action(&shared.save);
        window.add_action(&shared.print);
    }

    pub fn show_state(&self, state: &State) {
        let sheet = match state {
            State::Card(data) => Sheet::new(data),
            _ => None,
        };
        self.shared.sheet.replace(sheet);
        self.shared.update();
    }
}

async fn save(window: Window, sheet: Sheet, _running: Running) {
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
            glib::g_warning!("steel", "file dialog: {}", log_text(&error));
            return;
        }
    };
    // The user can close the window now. The application stays until the file is
    // written.
    let _hold = window.application().map(|application| application.hold());
    let result = match file.path() {
        Some(path) => write(sheet, path).await,
        None => Err(io::ErrorKind::Unsupported.into()),
    };
    match result {
        Ok(()) => saved(&window, file),
        Err(error) => {
            // The message of the error can have the path, which has a name.
            glib::g_message!("steel", "PDF not written: {}", error.kind());
            alert(&window, &gettext("Could Not Save the PDF"), &reason(&error));
        }
    }
}

/// Draws the PDF on the thread of the interface and writes it on another one.
async fn write(sheet: Sheet, path: PathBuf) -> io::Result<()> {
    let pdf = render(sheet).await?;
    gio::spawn_blocking(move || write_file(&path, &pdf))
        .await
        .map_err(|_| io::Error::other("the write stopped"))?
}

/// GTK runs the main loop while it makes the PDF. `GLib` aborts when a future is
/// ready in a main loop that runs inside another future. So an idle callback,
/// which is not a future, does this work.
async fn render(sheet: Sheet) -> io::Result<Vec<u8>> {
    let (sender, receiver) = async_channel::bounded(1);
    glib::idle_add_local_once(move || {
        // The channel is empty, and the receiver waits.
        let _ = sender.try_send(sheet.render());
    });
    receiver.recv().await.map_err(io::Error::other)?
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

/// A print that GTK did not finish yet.
struct PrintJob {
    window: glib::WeakRef<Window>,
    running: Cell<Option<Running>>,
}

impl PrintJob {
    fn end(&self) {
        self.running.take();
    }
}

impl Drop for PrintJob {
    /// On some errors of the portal, GTK only drops the operation, without
    /// `done`. The user must see this error too.
    fn drop(&mut self) {
        if self.running.take().is_some()
            && let Some(window) = self.window.upgrade()
        {
            // Not here: GTK is in the middle of the drop.
            glib::idle_add_local_once(move || print_failed(&window, None));
        }
    }
}

fn print(window: &Window, sheet: &Sheet, running: Running) {
    let operation = sheet.operation();
    operation.set_allow_async(true);
    let job = Rc::new(PrintJob {
        window: window.downgrade(),
        running: Cell::new(Some(running)),
    });
    operation.connect_done(glib::clone!(
        #[weak]
        window,
        #[strong]
        job,
        move |operation, result| {
            job.end();
            if result == gtk::PrintOperationResult::Error {
                print_failed(&window, operation.error().as_ref());
            }
        }
    ));
    if let Err(error) = operation.run(gtk::PrintOperationAction::PrintDialog, Some(window)) {
        job.end();
        print_failed(window, Some(&error));
    }
}

fn print_failed(window: &Window, error: Option<&glib::Error>) {
    let logged = error.map_or_else(|| "no reason".to_owned(), log_text);
    glib::g_message!("steel", "print failed: {logged}");
    let message = error.map_or("", glib::Error::message);
    alert(window, &gettext("Could Not Print"), message);
}

/// The domain and the code of an error, for the log. The message of GTK can
/// have the file name, which has the name of a person.
fn log_text(error: &glib::Error) -> String {
    format!("{} {}", error.domain().as_str(), error.code())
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
    // The user closed the window during the export.
    if window.application().is_none() {
        return;
    }
    let dialog = adw::AlertDialog::new(Some(title), Some(body));
    dialog.add_response("close", &gettext("_Close"));
    dialog.present(Some(window));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_log_has_no_message_of_an_error() {
        let error = glib::Error::new(
            gio::IOErrorEnum::Exists,
            "Error opening file “/home/a/Петровић Милица.pdf”",
        );
        let logged = log_text(&error);
        assert!(!logged.contains("Петровић") && !logged.contains('/'));
        assert_eq!(logged, "g-io-error-quark 2");
    }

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
