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
    pub fn file_name(self, name: &str, version: &semver::Version) -> String {
        let version = self.version(version);
        match self {
            Packaging::App => format!("{name}.app.tar.gz"),
            Packaging::AppImage => format!("{name}_{version}_amd64.AppImage"),
            Packaging::Deb => format!("{name}_{version}_amd64.deb"),
            Packaging::Rpm => format!("{name}-{version}-1.x86_64.rpm"),
            Packaging::Setup => format!("{name}_{version}_x64-setup.exe"),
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

    /// The version in what [`Packaging::version`] writes, as the system tells it of an installed package. `None` when it can't be one of ours.
    pub fn read_version(self, written: &str) -> Option<semver::Version> {
        let of_system = matches!(self, Packaging::Deb | Packaging::Rpm);
        if of_system && written.contains(['-', '+']) {
            return None;
        }
        // conformance: dropped-error — the text is no version of ours, which is what `None` says
        semver::Version::parse(&written.replace('~', "-")).ok()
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

/// The text of the file for `/usr/share/polkit-1/actions/`: with it the password question says what it is for. Without the file the system asks
/// for the same password, and shows the program's path instead. `id` is the app's identifier, such as `net.example.sample`, which has to be
/// the beginning of the file's name.
pub fn policy(id: &str, name: &str, program: &str) -> String {
    let [id, name, program] = [id, name, program].map(|text| {
        text.replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
    });
    format!(
        r#"<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE policyconfig PUBLIC "-//freedesktop//DTD polkit Policy Configuration 1.0//EN" "http://www.freedesktop.org/software/polkit/policyconfig-1.dtd">
<policyconfig>
  <action id="{id}.update">
    <description>Install an update of {name}</description>
    <message>{name} wants to install an update.</message>
    <defaults>
      <allow_any>auth_admin</allow_any>
      <allow_inactive>auth_admin</allow_inactive>
      <allow_active>auth_admin</allow_active>
    </defaults>
    <annotate key="org.freedesktop.policykit.exec.path">{program}</annotate>
  </action>
</policyconfig>
"#
    )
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
        let names =
            Packaging::ALL.map(|kind| kind.file_name("Try App", &semver::Version::new(1, 2, 3)));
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
    fn a_version_that_the_system_tells_is_read_back() {
        for version in ["1.2.0", "1.3.0-rc.1"] {
            let version: semver::Version = version.parse().unwrap();
            for kind in Packaging::ALL {
                assert_eq!(
                    kind.read_version(&kind.version(&version)),
                    Some(version.clone())
                );
            }
        }
        for strange in ["", "1:1.2.0", "1.2.0-1", "1.2.0+b1", "1.2", "1.2.0~"] {
            assert_eq!(Packaging::Deb.read_version(strange), None, "{strange:?}");
        }
    }

    #[test]
    fn the_policy_names_the_program_and_asks_for_an_administrator() {
        let text = policy("net.example.a", "A & B", "/usr/lib/A B/paddock-setup");
        assert!(text.contains("<message>A &amp; B wants"), "{text}");
        assert!(text.contains("exec.path\">/usr/lib/A B/paddock-setup</annotate>"));
        assert_eq!(text.matches(">auth_admin<").count(), 3);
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
