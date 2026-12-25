//! The browser support: a copy of the PKCS#11 module in the home directory, and
//! the p11-kit file that tells the browser about it. No GTK.
//!
//! The browser is outside of the Flatpak, so all paths are paths of the host.

use std::ffi::OsString;
use std::fs::{self, File, OpenOptions, Permissions};
use std::io::{self, ErrorKind, Read, Write};
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Path, PathBuf};

const LIBRARY: &str = "libsrb-id-pkcs11.so";

/// The first line of each p11-kit file that Steel writes.
const MARKER: &str = "# Written by Steel (me.dusansimic.Steel).";

/// A p11-kit file is much shorter. A longer file is not from Steel.
const LONGEST_CONFIG: u64 = 8192;

/// Where the files of the browser support are.
#[derive(Debug, Clone)]
pub struct BrowserSupport {
    /// The user sees paths in it with `~`.
    pub home: PathBuf,
    pub data_home: PathBuf,
    pub config_home: PathBuf,
    /// The module of this build of Steel. A development build can lack it.
    pub source: Option<PathBuf>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    Installed,
    NotInstalled,
    /// The installed module is not the module of this build.
    UpdateAvailable,
    /// The p11-kit file names something else, or Steel cannot read it.
    NeedsAttention,
    /// Nothing is installed, and this build has no module.
    Unavailable,
}

#[derive(Debug)]
pub enum InstallError {
    /// The p11-kit file is not from Steel, or someone changed it. Only the user
    /// can permit to replace it.
    Foreign,
    /// A file operation failed at this path.
    Io(PathBuf, io::Error),
}

/// The p11-kit file, as Steel finds it.
enum Config {
    Missing,
    /// From Steel, with this text.
    Steel(String),
    Foreign,
}

impl BrowserSupport {
    /// The paths of the user. In the Flatpak, the XDG variables name
    /// directories of the sandbox, and `HOST_XDG_*` names those of the host.
    #[must_use]
    pub fn of_the_user() -> Self {
        let flatpak = Path::new("/.flatpak-info").exists();
        let home = gtk::glib::home_dir();
        let mut support = Self::from_environment(&home, flatpak, |name| std::env::var_os(name));
        support.source = module_of_this_build();
        support
    }

    fn from_environment(
        home: &Path,
        flatpak: bool,
        variable: impl Fn(&str) -> Option<OsString>,
    ) -> Self {
        let prefix = if flatpak { "HOST_" } else { "" };
        let directory = |name: &str, default: &str| {
            variable(&format!("{prefix}{name}"))
                .map(PathBuf::from)
                // The XDG specification ignores a relative path.
                .filter(|path| path.is_absolute())
                .unwrap_or_else(|| home.join(default))
        };
        Self {
            home: home.to_owned(),
            data_home: directory("XDG_DATA_HOME", ".local/share"),
            config_home: directory("XDG_CONFIG_HOME", ".config"),
            source: None,
        }
    }

    /// The module that the browser loads.
    #[must_use]
    pub fn library(&self) -> PathBuf {
        self.data_home.join("steel").join(LIBRARY)
    }

    /// The p11-kit file.
    #[must_use]
    pub fn config(&self) -> PathBuf {
        self.config_home.join("pkcs11/modules/steel.module")
    }

    /// The path as the user reads it.
    #[must_use]
    pub fn short(&self, path: &Path) -> String {
        match path.strip_prefix(&self.home) {
            Ok(rest) => format!("~/{}", rest.display()),
            Err(_) => path.display().to_string(),
        }
    }

    fn source(&self) -> Option<&Path> {
        self.source.as_deref().filter(|path| path.is_file())
    }

    /// The text of the p11-kit file. `None` when the path cannot be in it.
    fn config_text(&self) -> Option<String> {
        let library = self.library();
        let library = library
            .to_str()
            .filter(|path| !path.contains(['\n', '\r']))?;
        Some(format!(
            "{MARKER} \"Remove Browser Support\" deletes this file.\n\
             module: {library}\n\
             critical: no\n"
        ))
    }

    fn read_config(&self) -> Config {
        let path = self.config();
        match fs::symlink_metadata(&path) {
            Err(error) if error.kind() == ErrorKind::NotFound => return Config::Missing,
            Err(_) => return Config::Foreign,
            Ok(_) => {}
        }
        // A pipe or a device could block the read.
        let is_file = fs::metadata(&path).is_ok_and(|data| data.is_file());
        let mut text = String::new();
        let read = is_file
            && File::open(&path)
                .and_then(|file| file.take(LONGEST_CONFIG).read_to_string(&mut text))
                .is_ok();
        if read && text.starts_with(MARKER) {
            Config::Steel(text)
        } else {
            Config::Foreign
        }
    }

    #[must_use]
    pub fn status(&self) -> Status {
        let missing = if self.source().is_some() {
            Status::NotInstalled
        } else {
            Status::Unavailable
        };
        match self.read_config() {
            Config::Missing => missing,
            Config::Foreign => Status::NeedsAttention,
            Config::Steel(text) if Some(&text) != self.config_text().as_ref() => {
                Status::NeedsAttention
            }
            Config::Steel(_) if !self.library().is_file() => missing,
            Config::Steel(_) => match self.source() {
                Some(source) if !same_content(source, &self.library()) => Status::UpdateAvailable,
                _ => Status::Installed,
            },
        }
    }

    /// True when there is a file that `remove` deletes.
    #[must_use]
    pub fn can_remove(&self) -> bool {
        matches!(self.read_config(), Config::Steel(_)) || self.library().exists()
    }

    /// Writes both files under other names first, so that a full disk or a
    /// directory without permission changes nothing. Then the module and after
    /// it the p11-kit file appear in one step each. So the p11-kit file never
    /// names a module that is not there, and a browser that has the old module
    /// loaded keeps it.
    ///
    /// # Errors
    ///
    /// [`InstallError::Foreign`] without `replace_foreign` when the p11-kit
    /// file is not as Steel wrote it. Then Steel writes nothing.
    pub fn install(&self, replace_foreign: bool) -> Result<(), InstallError> {
        if !replace_foreign && self.status() == Status::NeedsAttention {
            return Err(InstallError::Foreign);
        }
        let library = self.library();
        let config = self.config();
        let at = |path: &Path| {
            let path = path.to_owned();
            move |error| InstallError::Io(path, error)
        };
        let text = self
            .config_text()
            .ok_or_else(|| at(&library)(ErrorKind::InvalidFilename.into()))?;
        let source = self
            .source()
            .ok_or_else(|| at(&library)(ErrorKind::NotFound.into()))?;
        let module = fs::read(source).map_err(at(source))?;
        let new_library = NewFile::write(&library, &module, 0o755).map_err(at(&library))?;
        let new_config = NewFile::write(&config, text.as_bytes(), 0o644).map_err(at(&config))?;
        new_library.publish().map_err(at(&library))?;
        new_config.publish().map_err(at(&config))
    }

    /// Deletes the files that Steel wrote: first the p11-kit file, then the
    /// module, and the directory of the module if it is empty.
    ///
    /// # Errors
    ///
    /// The path that could not be deleted.
    pub fn remove(&self) -> Result<(), (PathBuf, io::Error)> {
        let library = self.library();
        let config = self.config();
        let mut files = vec![temporary(&config)];
        if matches!(self.read_config(), Config::Steel(_)) {
            files.push(config);
        }
        files.extend([temporary(&library), library.clone()]);
        for file in files {
            match fs::remove_file(&file) {
                Ok(()) => {}
                Err(error) if error.kind() == ErrorKind::NotFound => {}
                Err(error) => return Err((file, error)),
            }
        }
        if let Some(directory) = library.parent() {
            // Fails when other files are in it, and in the Flatpak, where the
            // directory is a mount point. Both are correct.
            let _ = fs::remove_dir(directory);
        }
        Ok(())
    }
}

/// Meson gives the directory of the installation. A debug build also accepts a
/// file that a test names.
fn module_of_this_build() -> Option<PathBuf> {
    #[cfg(debug_assertions)]
    if let Some(path) = std::env::var_os("STEEL_MODULE_SOURCE") {
        return Some(path.into());
    }
    option_env!("STEEL_MODULEDIR").map(|directory| Path::new(directory).join(LIBRARY))
}

fn same_content(first: &Path, second: &Path) -> bool {
    let length = |path: &Path| fs::metadata(path).map(|data| data.len()).ok();
    length(first) == length(second)
        && matches!((fs::read(first), fs::read(second)), (Ok(a), Ok(b)) if a == b)
}

/// The file that becomes `path`.
fn temporary(path: &Path) -> PathBuf {
    let mut name = OsString::from(".");
    name.push(path.file_name().unwrap_or_default());
    name.push(".new");
    path.with_file_name(name)
}

/// A complete file next to `path` that is not in use yet.
struct NewFile<'a> {
    path: &'a Path,
    new: PathBuf,
}

impl<'a> NewFile<'a> {
    fn write(path: &'a Path, content: &[u8], mode: u32) -> io::Result<Self> {
        if let Some(directory) = path.parent() {
            fs::create_dir_all(directory)?;
        }
        let new = temporary(path);
        // A stop of Steel can leave it.
        match fs::remove_file(&new) {
            Err(error) if error.kind() != ErrorKind::NotFound => return Err(error),
            _ => {}
        }
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(mode)
            .open(&new)?;
        // From here, an error deletes the file.
        let written = Self { path, new };
        file.write_all(content)?;
        // The umask of the user must not take the permissions away.
        file.set_permissions(Permissions::from_mode(mode))?;
        file.sync_all()?;
        Ok(written)
    }

    fn publish(self) -> io::Result<()> {
        fs::rename(&self.new, self.path)
    }
}

impl Drop for NewFile<'_> {
    fn drop(&mut self) {
        // It is not there after `publish`.
        let _ = fs::remove_file(&self.new);
    }
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::MetadataExt;

    use rustix::fs::Uid;
    use rustix::thread::set_thread_res_uid;

    use super::*;

    /// A home directory and a module of the build, in a new directory.
    struct Home {
        root: PathBuf,
        support: BrowserSupport,
    }

    impl Home {
        fn new(name: &str) -> Self {
            let root =
                std::env::temp_dir().join(format!("steel-browser-{}-{name}", std::process::id()));
            let _ = fs::remove_dir_all(&root);
            fs::create_dir_all(&root).unwrap();
            let source = root.join("build.so");
            fs::write(&source, b"module 1").unwrap();
            let mut support = BrowserSupport::from_environment(&root.join("home"), false, |_| None);
            support.source = Some(source);
            Self { root, support }
        }

        fn new_build(&self) {
            fs::write(self.support.source.as_ref().unwrap(), b"module 2").unwrap();
        }

        fn foreign(&self, text: &str) {
            let config = self.support.config();
            fs::create_dir_all(config.parent().unwrap()).unwrap();
            fs::write(config, text).unwrap();
        }

        /// All files below the home directory.
        fn files(&self) -> Vec<String> {
            fn walk(directory: &Path, found: &mut Vec<PathBuf>) {
                for entry in fs::read_dir(directory).into_iter().flatten().flatten() {
                    if entry.path().is_dir() {
                        walk(&entry.path(), found);
                    } else {
                        found.push(entry.path());
                    }
                }
            }
            let home = self.root.join("home");
            let mut found = Vec::new();
            walk(&home, &mut found);
            let mut names: Vec<String> = found
                .iter()
                .map(|path| path.strip_prefix(&home).unwrap().display().to_string())
                .collect();
            names.sort();
            names
        }
    }

    impl Drop for Home {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.root);
        }
    }

    const MODULE: &str = ".local/share/steel/libsrb-id-pkcs11.so";
    const CONFIG: &str = ".config/pkcs11/modules/steel.module";

    #[test]
    fn install_writes_the_two_files() {
        let home = Home::new("install");
        let support = &home.support;
        assert_eq!(support.status(), Status::NotInstalled);
        assert!(!support.can_remove());
        support.install(false).unwrap();
        assert_eq!(support.status(), Status::Installed);
        assert!(support.can_remove());
        assert_eq!(home.files(), [CONFIG, MODULE]);
        assert_eq!(fs::read(support.library()).unwrap(), b"module 1");
        let text = fs::read_to_string(support.config()).unwrap();
        let library = support.library();
        assert_eq!(
            text.lines().skip(1).collect::<Vec<_>>(),
            [&format!("module: {}", library.display()), "critical: no"]
        );
        assert!(text.starts_with('#'), "{text}");
        let mode = |path: PathBuf| fs::metadata(path).unwrap().mode() & 0o777;
        assert_eq!(mode(support.library()), 0o755);
        assert_eq!(mode(support.config()), 0o644);
    }

    #[test]
    fn an_update_makes_a_new_file_and_keeps_the_old_one_for_the_browser() {
        let home = Home::new("update");
        let support = &home.support;
        support.install(false).unwrap();
        // A browser that loaded the module keeps the file open.
        let mut loaded = File::open(support.library()).unwrap();
        home.new_build();
        assert_eq!(support.status(), Status::UpdateAvailable);
        support.install(false).unwrap();
        assert_eq!(support.status(), Status::Installed);
        assert_eq!(fs::read(support.library()).unwrap(), b"module 2");
        let mut old = String::new();
        loaded.read_to_string(&mut old).unwrap();
        assert_eq!(old, "module 1", "Steel wrote into the loaded module");
        assert_eq!(home.files(), [CONFIG, MODULE]);
    }

    #[test]
    fn remove_deletes_only_the_files_of_steel() {
        let home = Home::new("remove");
        let support = &home.support;
        support.install(false).unwrap();
        let other = support.config().with_file_name("other.module");
        fs::write(&other, "module: other.so\n").unwrap();
        support.remove().unwrap();
        assert_eq!(home.files(), [".config/pkcs11/modules/other.module"]);
        assert!(!support.library().parent().unwrap().exists());
        assert!(support.config().parent().unwrap().exists());
        assert_eq!(support.status(), Status::NotInstalled);
        assert!(!support.can_remove());
        // Nothing to remove is not an error.
        support.remove().unwrap();
    }

    #[test]
    fn remove_keeps_a_directory_with_other_files() {
        let home = Home::new("directory");
        home.support.install(false).unwrap();
        let other = home.support.library().with_file_name("other");
        fs::write(&other, "x").unwrap();
        home.support.remove().unwrap();
        assert_eq!(home.files(), [".local/share/steel/other"]);
    }

    #[test]
    fn a_foreign_file_is_replaced_only_with_permission() {
        let home = Home::new("foreign");
        let support = &home.support;
        home.foreign("module: /usr/lib64/other.so\n");
        assert_eq!(support.status(), Status::NeedsAttention);
        assert!(!support.can_remove());
        assert!(matches!(support.install(false), Err(InstallError::Foreign)));
        assert_eq!(home.files(), [CONFIG], "Steel wrote a file");
        // Removal keeps the file of another person.
        support.remove().unwrap();
        assert_eq!(home.files(), [CONFIG]);
        support.install(true).unwrap();
        assert_eq!(support.status(), Status::Installed);
    }

    #[test]
    fn a_file_that_names_something_else_needs_attention() {
        let home = Home::new("else");
        let support = &home.support;
        support.install(false).unwrap();
        let text = fs::read_to_string(support.config()).unwrap();
        fs::write(support.config(), text.replace(".so", ".old")).unwrap();
        assert_eq!(support.status(), Status::NeedsAttention);
        // It has the line of Steel, but the changes are of the user.
        assert!(matches!(support.install(false), Err(InstallError::Foreign)));
        support.install(true).unwrap();
        assert_eq!(support.status(), Status::Installed);
    }

    #[test]
    fn a_file_that_steel_cannot_read_needs_attention() {
        let home = Home::new("unreadable");
        let support = &home.support;
        fs::create_dir_all(support.config()).unwrap();
        assert_eq!(support.status(), Status::NeedsAttention);
        assert!(matches!(support.install(false), Err(InstallError::Foreign)));
        assert!(matches!(
            support.install(true),
            Err(InstallError::Io(path, _)) if path == support.config()
        ));
        fs::remove_dir(support.config()).unwrap();
        fs::write(support.config(), [0xFF, 0xFE]).unwrap();
        assert_eq!(support.status(), Status::NeedsAttention);
    }

    #[test]
    fn an_interrupted_installation_can_be_done_again() {
        let home = Home::new("interrupted");
        let support = &home.support;
        // Only the module, and half of the p11-kit file.
        let library = support.library();
        fs::create_dir_all(library.parent().unwrap()).unwrap();
        fs::write(&library, "module 1").unwrap();
        fs::create_dir_all(support.config().parent().unwrap()).unwrap();
        fs::write(temporary(&support.config()), "# Writ").unwrap();
        fs::write(temporary(&support.library()), "half").unwrap();
        assert_eq!(support.status(), Status::NotInstalled);
        assert!(support.can_remove());
        support.install(false).unwrap();
        assert_eq!(support.status(), Status::Installed);
        assert_eq!(home.files(), [CONFIG, MODULE]);
        // The p11-kit file is there, and the module is not.
        fs::remove_file(support.library()).unwrap();
        assert_eq!(support.status(), Status::NotInstalled);
        fs::write(temporary(&support.config()), "# Writ").unwrap();
        support.remove().unwrap();
        assert_eq!(home.files(), [""; 0]);
    }

    fn install_as_nobody(support: &BrowserSupport) -> Result<(), InstallError> {
        let support = support.clone();
        std::thread::spawn(move || {
            // Root writes into each directory. So this thread becomes another
            // user. Without root, this fails and is not necessary.
            let nobody = Uid::from_raw(65534);
            let _ = set_thread_res_uid(nobody, nobody, nobody);
            support.install(false)
        })
        .join()
        .unwrap()
    }

    #[test]
    fn no_permission_to_write_gives_an_error_and_no_p11_kit_file() {
        let home = Home::new("permission");
        let support = &home.support;
        let directory = support.library().parent().unwrap().to_owned();
        fs::create_dir_all(&directory).unwrap();
        fs::set_permissions(&directory, Permissions::from_mode(0o500)).unwrap();
        let result = install_as_nobody(support);
        fs::set_permissions(&directory, Permissions::from_mode(0o700)).unwrap();
        assert!(
            matches!(&result, Err(InstallError::Io(path, error))
                if *path == support.library() && error.kind() == ErrorKind::PermissionDenied),
            "{result:?}"
        );
        assert_eq!(home.files(), [""; 0]);
        assert_eq!(support.status(), Status::NotInstalled);
    }

    #[test]
    fn a_failed_update_keeps_the_old_module() {
        let home = Home::new("failed-update");
        let support = &home.support;
        support.install(false).unwrap();
        home.new_build();
        let mode = |path: PathBuf, mode| {
            fs::set_permissions(path.parent().unwrap(), Permissions::from_mode(mode)).unwrap();
        };
        // Only the directory of the p11-kit file permits no new file.
        mode(support.library(), 0o777);
        mode(support.config(), 0o555);
        let result = install_as_nobody(support);
        mode(support.config(), 0o755);
        assert!(
            matches!(&result, Err(InstallError::Io(path, _)) if *path == support.config()),
            "{result:?}"
        );
        assert_eq!(home.files(), [CONFIG, MODULE]);
        assert_eq!(fs::read(support.library()).unwrap(), b"module 1");
        assert_eq!(support.status(), Status::UpdateAvailable);
    }

    #[test]
    fn a_build_without_the_module_offers_no_installation() {
        let home = Home::new("no-module");
        let mut support = home.support.clone();
        support.source = Some(home.root.join("missing.so"));
        assert_eq!(support.status(), Status::Unavailable);
        assert!(matches!(support.install(false), Err(InstallError::Io(..))));
        assert_eq!(home.files(), [""; 0]);
        // An installation of another build stays usable.
        home.support.install(false).unwrap();
        assert_eq!(support.status(), Status::Installed);
    }

    #[test]
    fn the_flatpak_uses_the_directories_of_the_host() {
        let sandbox = [
            ("XDG_DATA_HOME", "/home/u/.var/app/a/data"),
            ("XDG_CONFIG_HOME", "/home/u/.var/app/a/config"),
        ];
        let paths = |flatpak, variables: &[(&str, &str)]| {
            let support = BrowserSupport::from_environment(Path::new("/home/u"), flatpak, |name| {
                variables
                    .iter()
                    .find(|(key, _)| *key == name)
                    .map(|(_, value)| value.into())
            });
            (support.library(), support.config())
        };
        let default = (
            PathBuf::from("/home/u/.local/share/steel/libsrb-id-pkcs11.so"),
            PathBuf::from("/home/u/.config/pkcs11/modules/steel.module"),
        );
        assert_eq!(paths(true, &sandbox), default);
        let support = BrowserSupport::from_environment(Path::new("/home/u"), true, |_| None);
        assert_eq!(
            support.short(&support.config()),
            "~/.config/pkcs11/modules/steel.module"
        );
        assert_eq!(support.short(Path::new("/data/x")), "/data/x");
        assert_eq!(paths(false, &[]), default);
        // A relative path does not count.
        assert_eq!(paths(false, &[("XDG_DATA_HOME", "data")]), default);
        let host = [
            sandbox[0],
            sandbox[1],
            ("HOST_XDG_DATA_HOME", "/data"),
            ("HOST_XDG_CONFIG_HOME", "/config"),
        ];
        assert_eq!(
            paths(true, &host),
            (
                "/data/steel/libsrb-id-pkcs11.so".into(),
                "/config/pkcs11/modules/steel.module".into()
            )
        );
        // Outside of the Flatpak these variables mean nothing.
        assert_eq!(paths(false, &[("HOST_XDG_DATA_HOME", "/data")]), default);
    }
}
