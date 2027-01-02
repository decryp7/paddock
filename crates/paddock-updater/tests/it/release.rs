//! A finished release, made in a folder of the test and signed with a throw-away key.

use paddock_updater::UpdateKey;
use paddock_updater::manifest::{self, Target};
use paddock_updater::packaging::Packaging;
use paddock_updater::release::{
    Package, UPDATES, check, image_name, is_for_everybody, latest, notes, page,
};
use paddock_updater::signing::{SigningKey, comment};
use semver::Version;
use std::path::Path;

const NAME: &str = "Try App";
const SOURCE: &str = "runtime-1-source.tar.gz";

struct Made {
    folder: tempfile::TempDir,
    key: SigningKey,
}

fn version() -> Version {
    Version::new(1, 2, 0)
}

fn package(kind: Packaging) -> String {
    kind.file_name(NAME, &version())
}

impl Made {
    fn new() -> Made {
        let made = Made {
            folder: tempfile::tempdir().unwrap(),
            key: SigningKey::generate().unwrap(),
        };
        let packages = UPDATES.map(|(_, kind)| package(kind));
        for file in packages
            .iter()
            .chain([&image_name(NAME, &version()), &SOURCE.to_string()])
        {
            std::fs::write(made.at(file), format!("the bytes of {file}")).unwrap();
            made.sign(file, &made.key, &comment(file, "1.2.0"));
        }
        made
    }

    fn at(&self, file: &str) -> std::path::PathBuf {
        self.folder.path().join(file)
    }

    fn sign(&self, file: &str, key: &SigningKey, comment: &str) {
        let bytes = std::fs::read(self.at(file)).unwrap();
        std::fs::write(self.at(&format!("{file}.sig")), key.sign(&bytes, comment)).unwrap();
    }

    fn check(&self) -> Result<Vec<Package>, Vec<String>> {
        let key = UpdateKey::parse(&self.key.public_text()).unwrap();
        check(self.folder.path(), NAME, &version(), &[SOURCE], &key)
    }
}

#[test]
fn a_finished_release_gives_a_list_that_each_installed_copy_finds_its_package_in() {
    let packages = Made::new().check().unwrap();
    let from = "https://try.test/releases/download/try-v1.2.0";
    let text = latest(
        NAME,
        &version(),
        "### New\n\n- A thing",
        "2027-01-31T12:00:00Z",
        from,
        &packages,
    )
    .unwrap();
    let read = manifest::parse(&text).unwrap();
    assert_eq!(
        (read.version.clone(), read.notes.as_str()),
        (version(), "### New\n\n- A thing")
    );
    for (os, arch, installer, file) in [
        ("darwin", "aarch64", "app", "Try%20App.app.tar.gz"),
        (
            "linux",
            "x86_64",
            "appimage",
            "Try%20App_1.2.0_amd64.AppImage",
        ),
        ("linux", "x86_64", "deb", "Try%20App_1.2.0_amd64.deb"),
        ("windows", "x86_64", "nsis", "Try%20App_1.2.0_x64-setup.exe"),
    ] {
        let target = Target {
            os: os.into(),
            arch: arch.into(),
            installer: Some(installer.into()),
        };
        let (_, found) = read.select(&target).unwrap();
        assert_eq!(found.url, format!("{from}/{file}"));
        assert_eq!(
            found.size,
            Some(format!("the bytes of {}", file.replace("%20", " ")).len() as u64)
        );
    }
    // A package that nobody checked isn't in the list, so there is none.
    let why = latest(
        NAME,
        &version(),
        "",
        "2027-01-31T12:00:00Z",
        from,
        &packages[1..],
    )
    .unwrap_err();
    assert_eq!(why, "Try App.app.tar.gz is missing");
}

#[test]
fn whatever_is_wrong_with_a_release_ends_red_with_the_name_of_the_file() {
    let deb = package(Packaging::Deb);
    let sig = format!("{deb}.sig");
    let remove = |made: &Made, file: &str| std::fs::remove_file(made.at(file)).unwrap();
    type Breaks<'a> = &'a dyn Fn(&Made);
    let cases: [(&str, Breaks); 10] = [
        ("does not match its signature", &|m| {
            std::fs::write(m.at(&deb), "changed").unwrap()
        }),
        ("its signature is missing", &|m| remove(m, &sig)),
        ("it is missing", &|m| {
            remove(m, &deb);
            remove(m, &sig);
        }),
        ("another key", &|m| {
            m.sign(
                &deb,
                &SigningKey::generate().unwrap(),
                &comment(&deb, "1.2.0"),
            )
        }),
        ("signed as version 1.1.0", &|m| {
            m.sign(&deb, &m.key, &comment(&deb, "1.1.0"))
        }),
        ("signed under the name Other", &|m| {
            m.sign(&deb, &m.key, &comment("Other_1.2.0_amd64.deb", "1.2.0"))
        }),
        ("does not name the version", &|m| {
            m.sign(&deb, &m.key, "timestamp:1")
        }),
        ("the signature", &|m| {
            std::fs::write(m.at(&sig), "").unwrap()
        }),
        ("doesn't belong to the release", &|m| {
            std::fs::write(m.at("Try App_1.2.0_amd64.deb.old"), "x").unwrap()
        }),
        ("it is no file", &|m| {
            std::fs::create_dir(m.at("Try App_1.2.0_amd64.deb.d")).unwrap()
        }),
    ];
    assert!(Made::new().check().is_ok());
    for (says, breaks) in cases {
        let made = Made::new();
        breaks(&made);
        let wrong = made.check().unwrap_err();
        assert!(
            wrong
                .iter()
                .any(|w| w.starts_with(&deb) && w.contains(says)),
            "{says}: {wrong:?}"
        );
    }
    // The image for a first install and what lies beside the packages are signed too.
    for file in [image_name(NAME, &version()), SOURCE.into()] {
        let made = Made::new();
        std::fs::write(made.at(&file), "changed").unwrap();
        let wrong = made.check().unwrap_err();
        assert!(wrong.len() == 1 && wrong[0].starts_with(&file), "{wrong:?}");
    }
    let key = UpdateKey::parse(&SigningKey::generate().unwrap().public_text()).unwrap();
    assert!(check(Path::new("nowhere"), NAME, &version(), &[], &key).is_err());
}

#[test]
fn a_name_with_dev_is_never_released() {
    let made = Made::new();
    let deb = package(Packaging::Deb);
    let dev = Packaging::Deb.file_name("Try App.dev", &version());
    for end in ["", ".sig"] {
        std::fs::rename(
            made.at(&format!("{deb}{end}")),
            made.at(&format!("{dev}{end}")),
        )
        .unwrap();
    }
    let wrong = made.check().unwrap_err();
    assert!(
        wrong
            .iter()
            .any(|w| w.starts_with(&dev) && w.contains("doesn't belong")),
        "{wrong:?}"
    );
}

#[test]
fn the_notes_are_the_dated_part_of_the_version_and_without_it_there_is_no_release() {
    let text = "# Changelog\n\n## [Unreleased]\n\n- Later\n\n## [1.2.0] - 2027-01-31\n\n**Read this.**\n\n### New\n\n- A `thing`\n\n## [1.1.0] - 2026-11-06\n\n### New\n\n- Old\n";
    assert_eq!(
        notes(text, &version()).unwrap(),
        "**Read this.**\n\n### New\n\n- A `thing`"
    );
    assert_eq!(
        notes(text, &Version::new(1, 1, 0)).unwrap(),
        "### New\n\n- Old"
    );
    for (text, says) in [
        (text.replace("[1.2.0]", "[1.3.0]"), "no part about 1.2.0"),
        (text.replace(" - 2027-01-31", ""), "has no date"),
        (text.replace("- A `thing`", ""), "has no entry"),
        (
            text.replace("[1.2.0] - 2027-01-31", "[1.2.0] - Unreleased"),
            "has no date",
        ),
        (String::new(), "no part about 1.2.0"),
    ] {
        let why = notes(&text, &version()).unwrap_err();
        assert!(why.contains(says) && why.contains("## [1.2.0] - "), "{why}");
    }
}

#[test]
fn only_a_whole_version_is_for_everybody() {
    assert!(is_for_everybody(&version()));
    assert!(!is_for_everybody(&"1.2.0-rc.1".parse().unwrap()));
}

/// An installed copy knows one address, that of the list, and finds its own release's page from it.
#[test]
fn the_page_of_a_release_stands_beside_the_list_of_updates() {
    let list = "https://a.test/we/ours/releases/download/paddock-try-latest/latest.json";
    for (version, tag) in [
        ("1.2.0", "try-v1.2.0"),
        ("1.2.0-rc.1", "try-v1.2.0-rc.1"),
        ("1.2.0+5", "try-v1.2.0%2B5"),
    ] {
        let expected = format!("https://a.test/we/ours/releases/tag/{tag}");
        assert_eq!(page(list, "try", version), Ok(expected));
    }
    for (list, version) in [("https://a.test/latest.json", "1.2.0"), (list, "someday")] {
        assert!(page(list, "try", version).is_err(), "{list} {version}");
    }
}
