//! The folder of an app: what goes in ([`Item`]), and writing it.

use crate::manifest::{Manifest, ManifestError};
use paddock_codesign::SealError;
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

/// Why a package could not be made or read.
#[derive(Debug, thiserror::Error)]
pub enum BundleError {
    /// `bundle.toml` is wrong.
    #[error(transparent)]
    Manifest(#[from] ManifestError),
    /// A file could not be read or written.
    #[error("{} could not be {doing}: {error}", .path.display())]
    File {
        /// The file.
        path: PathBuf,
        /// `read` or `written`.
        doing: &'static str,
        /// Why.
        error: std::io::Error,
    },
    /// What should be packed isn't as it has to be, and what to do.
    #[error("{0}")]
    Refused(String),
    /// The seal.
    #[error(transparent)]
    Seal(#[from] SealError),
}

pub(crate) fn unread(path: &Path) -> impl FnOnce(std::io::Error) -> BundleError {
    let path = path.to_path_buf();
    move |error| BundleError::File {
        path,
        doing: "read",
        error,
    }
}

pub(crate) fn unwritten(path: &Path) -> impl FnOnce(std::io::Error) -> BundleError {
    let path = path.to_path_buf();
    move |error| BundleError::File {
        path,
        doing: "written",
        error,
    }
}

/// What a package is made for. It decides whether the app and `paddock-setup` are built with the key for updates: a release has it, and a
/// package to try never does. So nobody has to write that down a second time.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Everybody gets it. An installed copy updates itself.
    Release,
    /// To try it. It can't update itself, and its name says that it is no release.
    Try,
}

/// The app to pack.
#[derive(Debug, Clone)]
pub struct Source {
    /// What its `bundle.toml` says.
    pub manifest: Manifest,
    /// Its version, from `Cargo.toml`.
    pub version: semver::Version,
    /// The folder of `bundle.toml`.
    pub folder: PathBuf,
    /// What its packages are made for.
    pub purpose: Purpose,
}

/// What stands behind the app's name in the name of a package to try.
const TO_TRY: &str = ".dev";

impl Source {
    /// Reads `bundle.toml` at `path`.
    ///
    /// # Errors
    /// It can't be read, or something in it is wrong.
    pub fn open(
        path: &Path,
        version: semver::Version,
        purpose: Purpose,
    ) -> Result<Source, BundleError> {
        let text = std::fs::read_to_string(path).map_err(unread(path))?;
        Ok(Source {
            manifest: Manifest::parse(&text)?,
            version,
            folder: path.parent().unwrap_or(Path::new("")).to_path_buf(),
            purpose,
        })
    }

    /// The app's name as its packages carry it. One to try says so there: nobody takes it for a release, and no updater takes it for a
    /// package of the app.
    pub fn package_name(&self) -> String {
        let more = match self.purpose {
            Purpose::Release => "",
            Purpose::Try => TO_TRY,
        };
        format!("{}{more}", self.manifest.name)
    }

    /// Reads a file that `bundle.toml` names.
    pub(crate) fn read(&self, named: &str) -> Result<Vec<u8>, BundleError> {
        let path = self.folder.join(named);
        std::fs::read(&path).map_err(unread(&path))
    }
}

/// What a file of the package holds.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Content {
    /// One of the app's programs, by its name without `.exe`.
    Program(String),
    /// These bytes.
    Bytes(Vec<u8>),
}

/// One file of a package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// Where it lies in the package, with `/`.
    pub to: String,
    /// What it holds.
    pub content: Content,
}

/// Writes `items` into `package`, a new folder. The programs are taken from the folder `programs`.
///
/// Everything is looked at before the first file is written: each program is there and not empty, and no two items have one place.
///
/// # Errors
/// What is missing, or `package` is there already. When a file could not be written, the folder is left behind half made and has to go.
pub fn write(items: &[Item], programs: &Path, package: &Path) -> Result<(), BundleError> {
    // Windows and macOS take `A` and `a` for one file.
    let mut places = HashSet::new();
    if let Some(twice) = items.iter().find(|i| !places.insert(i.to.to_lowercase())) {
        let to = &twice.to;
        let why = format!("Two files of bundle.toml go to {to}. Give one of them another place.");
        return Err(BundleError::Refused(why));
    }
    let sources = items
        .iter()
        .map(|item| match &item.content {
            Content::Program(name) => program(programs, name).map(Some),
            Content::Bytes(_) => Ok(None),
        })
        .collect::<Result<Vec<_>, _>>()?;
    if let Some(above) = package.parent() {
        std::fs::create_dir_all(above).map_err(unwritten(above))?;
    }
    // Fails when it is there: nothing of an older package may stay in it.
    std::fs::create_dir(package).map_err(unwritten(package))?;
    for (item, source) in items.iter().zip(sources) {
        let to = package.join(&item.to);
        if let Some(folder) = to.parent() {
            std::fs::create_dir_all(folder).map_err(unwritten(folder))?;
        }
        match (&item.content, source) {
            (Content::Bytes(bytes), _) => std::fs::write(&to, bytes),
            (Content::Program(_), Some(from)) => std::fs::copy(from, &to).map(drop),
            (Content::Program(_), None) => Ok(()),
        }
        .and_then(|()| set_rights(&to, matches!(item.content, Content::Program(_))))
        .map_err(unwritten(&to))?;
    }
    Ok(())
}

/// The built program `name`.
fn program(folder: &Path, name: &str) -> Result<PathBuf, BundleError> {
    let path = folder.join(format!("{name}{}", std::env::consts::EXE_SUFFIX));
    let about = std::fs::metadata(&path).map_err(unread(&path))?;
    if !about.is_file() || about.len() == 0 {
        let why = format!("{} is empty or no file. Build it again.", path.display());
        return Err(BundleError::Refused(why));
    }
    Ok(path)
}

/// Everybody may read a file and start a program, whatever the machine that builds has set.
#[cfg(unix)]
pub(crate) fn set_rights(path: &Path, program: bool) -> std::io::Result<()> {
    use std::os::unix::fs::PermissionsExt;
    let mode = if program { 0o755 } else { 0o644 };
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(mode))
}

/// Windows has no such rights on a file.
#[cfg(not(unix))]
pub(crate) fn set_rights(_: &Path, _: bool) -> std::io::Result<()> {
    Ok(())
}

/// Every file of a finished package, by its place in it, with `/`.
///
/// # Errors
/// A folder can't be read, or something in it is neither a file nor a folder: a link could lead out of the package.
pub fn files(package: &Path) -> Result<BTreeMap<String, PathBuf>, BundleError> {
    let mut found = BTreeMap::new();
    let mut folders = vec![(String::new(), package.to_path_buf())];
    while let Some((above, folder)) = folders.pop() {
        for entry in std::fs::read_dir(&folder).map_err(unread(&folder))? {
            let entry = entry.map_err(unread(&folder))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(unread(&path))?;
            let name = entry.file_name().into_string().map_err(|_| {
                let why = format!("{} has a name that is no text.", path.display());
                BundleError::Refused(why)
            })?;
            if kind.is_dir() {
                folders.push((format!("{above}{name}/"), path));
            } else if kind.is_file() {
                found.insert(format!("{above}{name}"), path);
            } else {
                let why = format!("{} is neither a file nor a folder.", path.display());
                return Err(BundleError::Refused(why));
            }
        }
    }
    Ok(found)
}
