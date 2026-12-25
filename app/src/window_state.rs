//! The size of the window, kept in the state directory of the user. A settings
//! schema needs an installation, a file does not.

use std::path::PathBuf;

use gtk::glib;
use gtk::prelude::*;

const GROUP: &str = "window";

fn file() -> PathBuf {
    glib::user_state_dir().join("steel").join("window.ini")
}

pub fn restore(window: &impl IsA<gtk::Window>) {
    let state = glib::KeyFile::new();
    if state
        .load_from_file(file(), glib::KeyFileFlags::NONE)
        .is_err()
    {
        return;
    }
    if let (Ok(width), Ok(height)) = (
        state.integer(GROUP, "width"),
        state.integer(GROUP, "height"),
    ) {
        window.set_default_size(width, height);
    }
    if state.boolean(GROUP, "maximized").unwrap_or(false) {
        window.maximize();
    }
}

pub fn save(window: &impl IsA<gtk::Window>) {
    let state = glib::KeyFile::new();
    let (width, height) = window.default_size();
    state.set_integer(GROUP, "width", width);
    state.set_integer(GROUP, "height", height);
    state.set_boolean(GROUP, "maximized", window.is_maximized());
    let file = file();
    let saved = file
        .parent()
        .is_some_and(|directory| std::fs::create_dir_all(directory).is_ok())
        && state.save_to_file(&file).is_ok();
    // The error text has the path of the home directory, so do not log it.
    if !saved {
        glib::g_warning!("steel", "cannot save the window size");
    }
}
