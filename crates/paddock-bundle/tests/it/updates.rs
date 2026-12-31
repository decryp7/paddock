//! An installed copy has to be able to update itself, and a package that can't says so.

use crate::support::{MANIFEST, Try, without_self_test};
use paddock_bundle::check::{Fault, Finding, Purpose, purpose_fits, start_all};
use paddock_bundle::updates::{of_app, of_setup};
use paddock_bundle::{Manifest, SETUP, macos};
use paddock_setup::Baked;
use paddock_setup::selftest::{self, Published, report};

/// Two public keys. Nobody has the other halves.
const KEY: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IFgKUldRQkFnTUVCUVlIQ0FjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0gK";
const OTHER: &str = "dW50cnVzdGVkIGNvbW1lbnQ6IG1pbmlzaWduIHB1YmxpYyBrZXk6IFgKUldRQkFnTUVCUVlIR0FjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0hCd2NIQndjSEJ3Y0gK";
const FROM: &str = "https://try.test/latest.json";
const MAIN: &str = if cfg!(windows) { "try.exe" } else { "try" };

fn manifest(updates: bool) -> Manifest {
    let line = if updates { "" } else { "updates = false\n" };
    Manifest::parse(&format!("{line}{MANIFEST}")).unwrap()
}

/// What an app prints, by its own writer.
fn app(key: Option<&'static str>) -> String {
    let updates = Published::new("net.example.try", key, FROM);
    format!(
        "try 1.2.3 self-test\nok executable\n{}",
        selftest::of_app(updates).unwrap()
    )
}

/// What `paddock-setup` prints, by its own writer.
fn setup(change: impl FnOnce(&mut Baked)) -> String {
    let mut built = Baked {
        identifier: Some("net.example.try"),
        product: Some("Try App"),
        main: Some(MAIN),
        update_key: Some(KEY),
    };
    change(&mut built);
    report(&built, true, false).join("\n")
}

#[test]
fn the_app_can_update_itself_or_bundle_toml_says_that_it_can_not() {
    let good = app(Some(KEY));
    let with = |from: &str, to: &str| {
        assert!(good.contains(from));
        good.replace(from, to)
    };
    for (updates, says, wrong) in [
        (true, good.clone(), None),
        (true, app(None), Some("without the update key")),
        (true, app(Some("")), Some("without the update key")),
        (true, with(FROM, "none"), Some("updates at \"none\"")),
        (true, with(FROM, ""), Some("updates at \"\"")),
        (true, with("https:", "http:"), Some("updates at \"http:")),
        (
            true,
            with("example.try", "try"),
            Some("calls itself net.try"),
        ),
        (true, with("identifier=", "id="), Some("doesn't say all")),
        (true, with("key_fingerprint=", ""), Some("doesn't say all")),
        (true, with("update_address=", ""), Some("doesn't say all")),
        (false, app(None), None),
        (false, good.clone(), Some("updates = false")),
        (false, "ok executable\n".into(), Some("doesn't say all")),
    ] {
        let found = of_app(&manifest(updates), &says);
        assert_eq!(found.is_some(), wrong.is_some(), "{updates} {says}");
        if let (Some(found), Some(wrong)) = (found, wrong) {
            assert!(found.contains(wrong), "{found}");
        }
    }
}

#[test]
fn paddock_setup_belongs_to_the_app() {
    let with_key = manifest(true);
    let of = |says: &str| of_setup(&with_key, Some(&app(Some(KEY))), says);
    assert_eq!(of(&setup(|_| {})), [""; 0]);
    type Change = fn(&mut Baked);
    let changes: [(Change, &str); 10] = [
        (|b| b.update_key = None, "update key none"),
        (|b| b.update_key = Some(""), "update key none"),
        (
            |b| b.update_key = Some(OTHER),
            "update key 1807060504030201",
        ),
        (|b| b.update_key = Some("garbage"), "update key invalid"),
        (|b| b.identifier = None, "identifier=net.example.try"),
        (|b| b.identifier = Some("net.example.other"), "identifier="),
        (|b| b.product = None, "product=Try App"),
        (|b| b.product = Some("Other"), "product=Other"),
        (|b| b.main = None, "main=try"),
        (|b| b.main = Some("other"), "main=other"),
    ];
    for (change, says) in changes {
        let found = of(&setup(change));
        assert!(found.len() == 1 && found[0].contains(says), "{found:?}");
    }
    for (line, says) in [
        ("seams=absent", "built for tests"),
        ("stop_all=present", "can't end the app's programs"),
    ] {
        for other in [line.replace('=', "=not "), String::new()] {
            let found = of(&setup(|_| {}).replace(line, &other));
            assert!(found.len() == 1 && found[0].contains(says), "{found:?}");
        }
    }
    assert_eq!(of("").len(), 6, "each answer that is missing is wrong");
}

/// A package to try is built without the names too. The features for tests are refused there as well.
#[test]
fn a_package_to_try_needs_no_names_but_no_strange_ones() {
    let without = manifest(false);
    let of = |says: &str| of_setup(&without, Some(&app(None)), says);
    let nothing = |b: &mut Baked| {
        *b = Baked {
            identifier: None,
            product: None,
            main: None,
            update_key: None,
        };
    };
    assert_eq!(of(&setup(nothing)), [""; 0]);
    let of_another = setup(|b| {
        nothing(b);
        b.product = Some("Other");
    });
    assert!(of(&of_another)[0].contains("product=Other"));
    let for_tests = setup(nothing).replace("seams=absent", "seams=present");
    assert!(of(&for_tests)[0].contains("built for tests"));
}

#[test]
fn a_package_that_can_not_update_itself_says_so_and_is_no_release() {
    let app = Try::new();
    app.put("bundle.toml", format!("updates = false\n{MANIFEST}"));
    let source = app.source();
    assert_eq!(macos::folder(&source), "Try App (no updates).app");
    #[rustfmt::skip]
    let names = [
        paddock_bundle::installer::name(&source),
        paddock_bundle::deb::file_name(&source),
        paddock_bundle::appimage::file_name(&source),
    ];
    for name in names {
        assert!(name.starts_with("Try App (no updates)_1.2.3_"), "{name}");
    }
    let fits = |purpose| purpose_fits(&source.manifest, purpose).map(|f| f.fault);
    assert_eq!(fits(Purpose::Release), Some(Fault::Preview));
    assert_eq!(fits(Purpose::Try), None);
}

/// The programs of a package are asked, on every system in the same way.
#[test]
fn the_programs_themselves_are_asked() {
    let app = Try::new();
    app.program(SETUP);
    let files = ["try", "try-agent", SETUP].map(|name| app.built(name));
    let programs: Vec<_> = files
        .iter()
        .map(|file| {
            let name = file.file_name().unwrap().to_str().unwrap();
            (file.as_path(), format!("in/it/{name}"))
        })
        .collect();
    let found = |updates| {
        let mut found: Vec<Finding> = Vec::new();
        start_all(&mut found, &manifest(updates), &programs).unwrap();
        found
    };
    assert_eq!(found(true), []);
    // They were built with a key.
    let wrong = found(false);
    assert!(
        matches!(&wrong[..], [one] if one.fault == Fault::Updates && one.place == programs[0].1),
        "{wrong:?}"
    );
    // Another app's tool.
    let mut other = manifest(true);
    other.name = "Other".into();
    let mut wrong = Vec::new();
    start_all(&mut wrong, &other, &programs).unwrap();
    assert!(
        matches!(&wrong[..], [one] if one.fault == Fault::Updates && one.place == programs[2].1),
        "{wrong:?}"
    );
    // A tool that says nothing about itself was not looked at.
    without_self_test(&files[2]);
    let wrong = found(true);
    assert!(
        matches!(&wrong[..], [one] if one.fault == Fault::Start && one.place == programs[2].1),
        "{wrong:?}"
    );
}
