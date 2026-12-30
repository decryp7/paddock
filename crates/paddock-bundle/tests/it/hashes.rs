//! The hashes that go from one step to the next.

use paddock_bundle::Hashes;
use paddock_testkit::{corpus, never_panics};

/// `shasum -a 256` of "one".
const ONE: &str = "7692c3ad3540bb803c020b3aee66cd8887123234ea0c6e7143c0add73ff431ed";

#[test]
fn a_file_changed_between_two_commands_is_red() {
    let dir = tempfile::tempdir().unwrap();
    let put = |name: &str, holds: &str| std::fs::write(dir.path().join(name), holds).unwrap();
    std::fs::create_dir(dir.path().join("sub")).unwrap();
    put("a", "one");
    put("sub/b", "two");
    put("c", "three");
    let sent = Hashes::of(dir.path()).unwrap();
    assert!(
        sent.to_string().starts_with(&format!("{ONE}  a\n")),
        "{sent}"
    );
    let came = Hashes::parse(&sent.to_string()).unwrap();
    assert_eq!(came, sent);
    assert!(came.changed(&Hashes::of(dir.path()).unwrap()).is_empty());
    put("sub/b", "2");
    put("new", "");
    std::fs::remove_file(dir.path().join("c")).unwrap();
    let now = Hashes::of(dir.path()).unwrap();
    assert_eq!(came.changed(&now), ["c", "sub/b", "new"]);
}

#[test]
fn a_green_run_without_a_package_is_red() {
    let dir = tempfile::tempdir().unwrap();
    let why = Hashes::of(dir.path()).unwrap_err().to_string();
    assert!(why.contains("nothing was made"), "{why}");
    assert!(Hashes::of(&dir.path().join("away")).is_err());
    assert!(Hashes::parse("").is_err());
}

#[test]
fn a_damaged_list_is_refused() {
    let good = format!("{ONE}  a\n");
    assert!(Hashes::parse(&good).is_ok());
    for bad in [
        format!("{ONE} a\n"),
        format!("{ONE}  \n"),
        format!("{}  a\n", &ONE[1..]),
        format!("{}  a\n", ONE.to_uppercase()),
        format!("{good}{good}"),
        format!("{good}\n"),
    ] {
        assert!(Hashes::parse(&bad).is_err(), "{bad:?}");
    }
    let parse = |bytes: &[u8]| drop(Hashes::parse(&String::from_utf8_lossy(bytes)));
    assert!(never_panics(&corpus(good.as_bytes()), parse).is_empty());
}
