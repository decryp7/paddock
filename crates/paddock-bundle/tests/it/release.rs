//! The last look at a release, with files of the test in place of packages and a throw-away key.

use crate::support::Try;
use paddock_bundle::release::{About, LATEST, NOTES, finish};
use paddock_bundle::{Purpose, appimage};
use paddock_updater::release::{SIGNATURE, UPDATES, image_name};
use paddock_updater::signing::{SigningKey, comment};

const CHANGELOG: &str = "# Changelog\n\n## [1.2.3] - 2027-01-31\n\n### New\n\n- A thing\n";
const ABOUT: About<'_> = About {
    address: "https://try.test/try-v1.2.3",
    date: "2027-01-31T12:00:00Z",
    first_launch: "### First launch\n\nDrag {{AppName}} to Applications.\n",
};

#[test]
fn a_release_is_finished_only_when_everything_that_we_pack_is_there_and_signed() {
    let app = Try::new();
    let source = app.source();
    let dir = tempfile::tempdir().unwrap();
    let (folder, out) = (dir.path().join("packages"), dir.path().join("out"));
    for folder in [&folder, &out] {
        std::fs::create_dir(folder).unwrap();
    }
    let changelog = dir.path().join("CHANGELOG.md");
    std::fs::write(&changelog, CHANGELOG).unwrap();
    let key = SigningKey::generate().unwrap();
    let (name, version) = (source.package_name(), &source.version);
    let mut files: Vec<_> = UPDATES
        .iter()
        .map(|(_, kind)| kind.file_name(&name, version))
        .collect();
    files.push(image_name(&name, version));
    files.extend(appimage::sources().map(str::to_string));
    for file in &files {
        std::fs::write(folder.join(file), file).unwrap();
        let signature = key.sign(file.as_bytes(), &comment(file, "1.2.3"));
        std::fs::write(folder.join(format!("{file}{SIGNATURE}")), signature).unwrap();
    }
    let look = |source| finish(source, &changelog, &folder, &key.public_text(), ABOUT, &out);
    look(&source).unwrap();
    assert_eq!(
        std::fs::read_to_string(out.join(NOTES)).unwrap(),
        "### New\n\n- A thing\n\n### First launch\n\nDrag Try App to Applications.\n"
    );
    let list = std::fs::read_to_string(out.join(LATEST)).unwrap();
    assert!(
        list.contains("https://try.test/try-v1.2.3/Try%20App_1.2.3_amd64.deb"),
        "{list}"
    );

    assert!(
        !list.contains("First launch"),
        "whoever updates has opened it before: {list}"
    );
    for text in ["", "Open {{Other}}"] {
        let about = About {
            first_launch: text,
            ..ABOUT
        };
        let why = finish(
            &source,
            &changelog,
            &folder,
            &key.public_text(),
            about,
            &out,
        );
        assert!(why.unwrap_err().to_string().contains("first launch"));
    }

    // One to try has another name, so its packages are never those of a release.
    let to_try = app.source_for(Purpose::Try);
    let why = look(&to_try).unwrap_err().to_string();
    assert!(
        why.contains("Try App.dev_1.2.3_amd64.deb: it is missing"),
        "{why}"
    );
    // The licence asks for the sources.
    let sources = appimage::sources().next().unwrap();
    std::fs::remove_file(folder.join(sources)).unwrap();
    let why = look(&source).unwrap_err().to_string();
    assert!(why.contains(&format!("{sources}: it is missing")), "{why}");
}
