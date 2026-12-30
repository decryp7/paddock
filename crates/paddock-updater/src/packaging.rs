//! How an app was packaged: a small file inside the package says it (the packaging note). The bundler writes it, the updater reads it,
//! because each kind of package is updated in another way. A program without the note was not installed from a package of ours, but
//! started from a build folder for example, and is never updated in place.

use std::path::{Path, PathBuf};

/// The note's file name.
pub const NOTE: &str = "packaged-as";

/// The kinds of package.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Packaging {
    /// An app folder for macOS.
    App,
    /// An AppImage for Linux.
    AppImage,
    /// A package for Debian and Ubuntu.
    Deb,
    /// A package for Fedora and its relatives.
    Rpm,
    /// An installer for Windows.
    Setup,
}

impl Packaging {
    /// Every kind.
    pub const ALL: [Packaging; 5] = [
        Packaging::App,
        Packaging::AppImage,
        Packaging::Deb,
        Packaging::Rpm,
        Packaging::Setup,
    ];

    /// What the note holds, to the last byte.
    pub fn note(self) -> &'static str {
        match self {
            Packaging::App => "app\n",
            Packaging::AppImage => "appimage\n",
            Packaging::Deb => "deb\n",
            Packaging::Rpm => "rpm\n",
            Packaging::Setup => "setup\n",
        }
    }

    /// How a package of this kind writes the version `version` of its app. For the systems of Linux a try version such as 1.3.0-rc.1 has a
    /// `~`: it comes before 1.3.0 there, and with a `-` it would come after it.
    pub fn version(self, version: &semver::Version) -> String {
        match self {
            Packaging::App | Packaging::AppImage | Packaging::Setup => version.to_string(),
            Packaging::Deb | Packaging::Rpm => {
                let number = format!("{}.{}.{}", version.major, version.minor, version.patch);
                if version.pre.is_empty() {
                    return number;
                }
                format!("{number}~{}", version.pre.as_str().replace('-', "."))
            }
        }
    }

    /// The kind that a note names. `None` when it is none of ours, for example one of a newer version.
    pub fn of_note(note: &str) -> Option<Packaging> {
        Packaging::ALL.into_iter().find(|kind| kind.note() == note)
    }
}

/// Where the note of `program` is: beside it. In an app for macOS it is in `Contents/Resources`, because every file beside the program has
/// to be a program there, else the app can't be sealed.
pub fn note_of(program: &Path) -> Option<PathBuf> {
    let folder = program.parent()?;
    let app = folder
        .parent()
        .filter(|up| folder.ends_with("MacOS") && up.ends_with("Contents"));
    Some(match app {
        Some(contents) => contents.join("Resources").join(NOTE),
        None => folder.join(NOTE),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_kind_is_found_again_by_its_note_and_nothing_else_is() {
        for kind in Packaging::ALL {
            assert_eq!(Packaging::of_note(kind.note()), Some(kind));
        }
        for strange in ["", "app", "App\n", "app\r\n", "app\napp\n", "msi\n"] {
            assert_eq!(Packaging::of_note(strange), None, "{strange:?}");
        }
    }

    #[test]
    fn the_note_lies_beside_the_program_but_not_in_an_app() {
        let at = |program: &str| note_of(Path::new(program));
        let beside = |folder: &str| Some(Path::new(folder).join("packaged-as"));
        assert_eq!(at("lib/app/app"), beside("lib/app"));
        assert_eq!(
            at("A.app/Contents/MacOS/app"),
            beside("A.app/Contents/Resources")
        );
        assert_eq!(at("other/MacOS/app"), beside("other/MacOS"));
        assert_eq!(at("/"), None);
    }
}
