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

    /// The file name of a package, for example `Dyno_1.4.0_x64-setup.exe`. The updater finds an app's own package by it, so a `name` has
    /// no `_`. Every system names the processor in its own way; we build for one.
    pub fn file_name(self, name: &str, version: &str) -> String {
        match self {
            Packaging::App => format!("{name}.app.tar.gz"),
            Packaging::AppImage => format!("{name}_{version}_amd64.AppImage"),
            Packaging::Deb => format!("{name}_{version}_amd64.deb"),
            Packaging::Rpm => format!("{name}-{version}-1.x86_64.rpm"),
            Packaging::Setup => format!("{name}_{version}_x64-setup.exe"),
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
    fn every_kind_has_the_file_name_that_the_old_packages_had() {
        let names = Packaging::ALL.map(|kind| kind.file_name("Try App", "1.2.3"));
        let expected = [
            "Try App.app.tar.gz",
            "Try App_1.2.3_amd64.AppImage",
            "Try App_1.2.3_amd64.deb",
            "Try App-1.2.3-1.x86_64.rpm",
            "Try App_1.2.3_x64-setup.exe",
        ];
        assert_eq!(names, expected);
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
