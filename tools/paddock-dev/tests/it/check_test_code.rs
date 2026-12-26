//! "Is this test code?" (`check::util::test_code`): the table of its answers, and every check that asks it, each over code that Windows ships
//! beside its tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::util::test_code::{only_tests, tests_hold};
use paddock_dev::check::{c178, c181, c187, c189, c191, c202};

/// `#[cfg(<condition>)]`, whether only tests see what stands under it, and whether it is there for tests.
const TABLE: [(&str, bool, bool); 18] = [
    ("test", true, true),
    ("all(test, unix)", true, true),
    ("all(test, not(windows))", true, true),
    ("all(unix, any(test, feature = \"test-support\"))", true, true),
    ("any(test, feature = \"test-support\")", true, true),
    ("feature = \"test-support\"", true, true),
    ("not(any(not(test), windows))", true, true),
    ("any(windows, test)", false, true),
    ("any(target_os = \"linux\", all(test, unix))", false, true),
    ("any(windows, not(test))", false, false),
    ("not(test)", false, false),
    ("not(all(test, windows))", false, false),
    ("windows", false, false),
    ("feature = \"latest\"", false, false),
    ("feature = \"test\"", false, false),
    ("all()", false, false),
    ("any()", true, false),
    ("true", false, false),
];

#[test]
fn a_condition_says_who_has_the_code() {
    for (cfg, only, hold) in TABLE {
        let item: syn::ItemMod = syn::parse_str(&format!("#[cfg({cfg})] mod m;")).unwrap();
        assert_eq!((only_tests(&item.attrs), tests_hold(&item.attrs)), (only, hold), "{cfg}");
    }
    let of = |attr: &str| {
        let f = syn::parse_str::<syn::ItemFn>(&format!("{attr} fn f() {{}}")).unwrap();
        (only_tests(&f.attrs), tests_hold(&f.attrs))
    };
    for attr in ["#[test]", "#[tokio::test]", "#[inline] #[cfg(test)]", "#[cfg(windows)] #[test]"] {
        assert_eq!(of(attr), (true, true), "{attr}");
    }
    for attr in ["", "#[inline]", "#[doc = \"test\"]"] {
        assert_eq!(of(attr), (false, false), "{attr}");
    }
}

/// Whether a check finds its planted place when it stands under `#[cfg(<cfg>)]`.
type Sees = fn(&str) -> bool;

/// Each check that asks, with a place it reads.
const CHECKS: [(&str, Sees); 6] = [
    ("C178", |cfg| {
        !c178::edges(&format!("#[cfg({cfg})]\nmod m {{ use crate::b::U; }}\n")).is_empty()
    }),
    ("C181", |cfg| {
        !c181::scan(&format!("#[cfg({cfg})]\nmod m {{ fn f() {{ assert!(is_held(&p)); }} }}\n"), false).is_empty()
    }),
    ("C187", |cfg| {
        let lock = "fn f() { let _ = OpenOptions::new().create_new(true).open(\"a.lock\"); }";
        !c187::scan(&format!("#[cfg({cfg})]\nmod m {{ {lock} }}\n"), false).is_empty()
    }),
    ("C189", |cfg| {
        let read = format!("#[cfg({cfg})]\nmod m {{ fn f() {{ include_str!(\"../../../../../crates/z.rs\"); }} }}\n");
        !c189::scan(&read, "apps/a/crates/c/src/lib.rs", "apps/a/crates/c", false)
            .0
            .is_empty()
    }),
    ("C191", |cfg| {
        let probe = "fn f() { let _ = std::process::Command::new(\"df\").status(); }";
        !c191::scan_rust(&format!("#[cfg({cfg})]\nmod m {{ {probe} }}\n"))
            .unwrap()
            .is_empty()
    }),
    ("C202", |cfg| {
        !c202::scan(&format!("#[cfg({cfg})]\nmod m {{ fn f() {{ look().ok(); }} }}\n"))
            .unwrap()
            .is_empty()
    }),
];

/// Windows ships what stands under `any(windows, test)`, and a test build holds it: both kinds of check read it.
#[test]
fn a_check_of_production_reads_what_ships_and_a_check_of_tests_what_tests_hold() {
    for (id, finds) in CHECKS {
        let in_tests = ["C181", "C189"].contains(&id);
        for (cfg, found) in [
            ("any(windows, test)", true),
            ("windows", !in_tests),
            ("test", in_tests),
            ("all(test, unix)", in_tests),
        ] {
            assert_eq!(finds(cfg), found, "{id}: {cfg}");
        }
    }
}
