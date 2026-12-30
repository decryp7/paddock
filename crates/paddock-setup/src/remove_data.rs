//! "Delete my data too" at an uninstall: the app's folder of the person at the desktop goes.
//!
//! The uninstaller runs as an administrator, who may be another person, and with full rights a link in a folder that a person can change
//! would lead a deletion anywhere. So `remove-data` deletes nothing itself: it starts this program as the person at the desktop, with
//! `remove-my-data`. What that one deletes, the person could have deleted too.

use crate::localpath::LocalPath;
use std::io::ErrorKind;
use std::path::Path;

/// The name of an app's folder in `%LOCALAPPDATA%`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FolderName(String);

impl FolderName {
    /// One name, never a path.
    pub fn parse(text: &str) -> Option<FolderName> {
        let one = !text.contains('\\') && LocalPath::parse(&format!(r"C:\{text}")).is_ok();
        one.then(|| FolderName(text.to_string()))
    }

    /// The name.
    pub fn as_str(&self) -> &str {
        &self.0
    }
}

/// Deletes the folder `name` in `local` with everything in it, and says whether there was one. No link is followed: one inside goes, what it
/// leads to stays.
///
/// # Errors
/// The folder is a link or a file, and stays; or something in it could not be deleted.
pub fn remove(local: &Path, name: &FolderName) -> Result<bool, String> {
    let folder = local.join(name.as_str());
    let said = |why: &str| format!("{}: {why}", folder.display());
    match std::fs::symlink_metadata(&folder) {
        Ok(there) if there.is_dir() => {}
        Ok(_) => return Err(said("it is a link or no folder")),
        Err(e) if e.kind() == ErrorKind::NotFound => return Ok(false),
        Err(e) => return Err(said(&e.to_string())),
    }
    std::fs::remove_dir_all(&folder).map_err(|e| said(&e.to_string()))?;
    Ok(true)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> FolderName {
        FolderName::parse("Try App").unwrap()
    }

    #[test]
    fn only_the_folder_of_the_app_goes() {
        let local = tempfile::tempdir().unwrap();
        let place = |path: &str| local.path().join(path);
        assert_eq!(remove(local.path(), &app()), Ok(false));
        for folder in ["Try App/logs", "Try App 2"] {
            std::fs::create_dir_all(place(folder)).unwrap();
            std::fs::write(place(folder).join("file"), "x").unwrap();
        }
        assert_eq!(remove(local.path(), &app()), Ok(true));
        let left: Vec<_> = std::fs::read_dir(local.path()).unwrap().collect();
        assert_eq!(left.len(), 1);
        assert!(place("Try App 2/file").symlink_metadata().is_ok());
    }

    #[test]
    fn a_name_is_never_a_path() {
        for bad in ["", ".", "..", "a\\b", "a/b", "C:", "Try App.", "NUL", "a*"] {
            assert_eq!(FolderName::parse(bad), None, "{bad:?}");
        }
        assert_eq!(app().as_str(), "Try App");
    }

    /// A folder that leads to another one, as a person can make it on each system without any right.
    fn link(to: &Path, from: &Path) {
        #[cfg(unix)]
        std::os::unix::fs::symlink(to, from).unwrap();
        #[cfg(windows)]
        {
            let made = paddock_proc::command("cmd")
                .args(["/c", "mklink", "/J"])
                .args([from, to])
                .output()
                .unwrap();
            assert!(made.status.success(), "{made:?}");
        }
    }

    #[test]
    fn the_data_box_follows_no_link() {
        let other = tempfile::tempdir().unwrap();
        let mine = other.path().join("mine");
        std::fs::write(&mine, "x").unwrap();
        let local = tempfile::tempdir().unwrap();
        let folder = local.path().join("Try App");
        link(other.path(), &folder);
        let why = remove(local.path(), &app()).unwrap_err();
        assert!(why.contains("link or no folder"), "{why}");
        assert!(folder.symlink_metadata().is_ok() && mine.symlink_metadata().is_ok());

        let local = tempfile::tempdir().unwrap();
        std::fs::create_dir(local.path().join("Try App")).unwrap();
        link(other.path(), &local.path().join("Try App/inside"));
        assert_eq!(remove(local.path(), &app()), Ok(true));
        assert!(mine.symlink_metadata().is_ok(), "the link was followed");
    }
}
