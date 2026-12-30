//! Whether a program runs from an AppImage, and from which one: the one place that asks.

use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// The file of the AppImage that the program `program` runs from. `env` reads a variable of the process.
///
/// An AppImage runs from a folder that goes when it ends (`APPDIR`); its file is in `APPIMAGE`. A program that was started by another AppImage
/// inherits both, so its own place decides. `None` also when that place isn't inside `APPDIR` for another reason: then `APPIMAGE` may name
/// somebody else's file.
pub fn runs_from(program: &Path, env: &dyn Fn(&str) -> Option<OsString>) -> Option<PathBuf> {
    let folder = env("APPDIR").filter(|folder| !folder.is_empty())?;
    let file = env("APPIMAGE").filter(|file| !file.is_empty())?;
    program.starts_with(folder).then(|| file.into())
}

#[cfg(test)]
#[cfg(unix)]
mod tests {
    use super::*;

    #[test]
    fn only_a_program_inside_the_folder_of_the_appimage_runs_from_it() {
        let image = PathBuf::from("/home/a/Sample.AppImage");
        let mounted = PathBuf::from("/tmp/.mount_x");
        let from = |program: &Path, folder: Option<OsString>, file: Option<OsString>| {
            let env = |name: &str| match name {
                "APPDIR" => folder.clone(),
                "APPIMAGE" => file.clone(),
                other => panic!("{other} is not asked for"),
            };
            runs_from(program, &env)
        };
        let folder = || Some(OsString::from(&mounted));
        let file = || Some(OsString::from(&image));
        let inside = mounted.join("usr/bin/sample");
        assert_eq!(from(&inside, folder(), file()), Some(image.clone()));
        // Another program's AppImage started this one.
        let unpacked = PathBuf::from("/home/a/squashfs-root/sample");
        assert_eq!(from(&unpacked, folder(), file()), None);
        for nothing in [None, Some(OsString::new())] {
            assert_eq!(from(&inside, nothing.clone(), file()), None);
            assert_eq!(from(&inside, folder(), nothing), None);
        }
    }
}
