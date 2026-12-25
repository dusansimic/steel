//! Compiles the Blueprint files and the resources into the binary. Meson runs
//! Cargo, so this is the only place that does it. It also compiles the
//! translations, so that a binary from `cargo build` has them too.

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

const BLUEPRINTS: [&str; 4] = [
    "window.blp",
    "card-page.blp",
    "sign-in-page.blp",
    "shortcuts-dialog.blp",
];

fn main() {
    let out = PathBuf::from(env::var_os("OUT_DIR").expect("Cargo sets OUT_DIR"));
    for directory in ["ui", "../data/icons", "../po"] {
        println!("cargo::rerun-if-changed={directory}");
    }

    let ui = out.join("ui");
    run(Command::new("blueprint-compiler")
        .arg("batch-compile")
        .arg(&ui)
        .arg("ui")
        .args(BLUEPRINTS.map(|name| format!("ui/{name}"))));
    run(Command::new("glib-compile-resources")
        .arg("--sourcedir")
        .arg(&ui)
        .args(["--sourcedir", "ui", "--sourcedir", "../data/icons/hicolor"])
        .arg("--target")
        .arg(out.join("steel.gresource"))
        .arg("ui/steel.gresource.xml"));

    let locale = out.join("locale");
    for language in ["sr", "sr@latin"] {
        let directory = locale.join(language).join("LC_MESSAGES");
        fs::create_dir_all(&directory).expect("the output directory is writable");
        run(Command::new("msgfmt")
            .arg("--output-file")
            .arg(directory.join("steel.mo"))
            .arg(Path::new("../po").join(format!("{language}.po"))));
    }
    println!(
        "cargo::rustc-env=STEEL_BUILD_LOCALEDIR={}",
        locale.display()
    );
}

fn run(command: &mut Command) {
    let program = command.get_program().to_string_lossy().into_owned();
    let status = command
        .status()
        .unwrap_or_else(|error| panic!("cannot run {program}: {error}"));
    assert!(status.success(), "{program} failed: {status}");
}
