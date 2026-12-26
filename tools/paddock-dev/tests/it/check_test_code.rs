//! "Is this test code?" (`check::util::test_code`): the table of its answers, and every check that asks it, each over code that Windows ships
//! beside its tests.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::check::util::test_code::only_tests;
use paddock_dev::check::{c178, c181, c187, c189, c191, c202};

/// `#[cfg(<condition>)]` and whether only tests see what stands under it.
const TABLE: [(&str, bool); 17] = [
    ("test", true),
    ("all(test, unix)", true),
    ("all(unix, any(test, feature = \"test-support\"))", true),
    ("any(test, feature = \"test-support\")", true),
    ("feature = \"test-support\"", true),
    ("not(any(not(test), windows))", true),
    ("any(windows, test)", false),
    ("any(target_os = \"linux\", all(test, unix))", false),
    ("any(windows, not(test))", false),
    ("not(test)", false),
    ("not(all(test, windows))", false),
    ("windows", false),
    ("feature = \"latest\"", false),
    ("feature = \"test\"", false),
    ("all()", false),
    ("any()", true),
    ("true", false),
];

#[test]
fn only_a_condition_that_needs_a_test_build_marks_test_code() {
    for (cfg, tests) in TABLE {
        let item: syn::ItemMod = syn::parse_str(&format!("#[cfg({cfg})] mod m;")).unwrap();
        assert_eq!(only_tests(&item.attrs), tests, "{cfg}");
    }
    let of = |attr: &str| only_tests(&syn::parse_str::<syn::ItemFn>(&format!("{attr} fn f() {{}}")).unwrap().attrs);
    assert!(of("#[test]") && of("#[inline] #[cfg(test)]") && of("#[cfg(windows)] #[test]"));
    assert!(!of("") && !of("#[inline]") && !of("#[doc = \"test\"]"));
}

/// Whether a check sees the planted place of `body` as production code when it stands under `#[cfg(<cfg>)]`.
type Sees = fn(&str) -> bool;

/// Each check that asks, with a place it reads; C181 and C189 look for places in tests, so there "production" is the empty answer.
const CHECKS: [(&str, Sees); 6] = [
    ("C178", |cfg| {
        !c178::edges(&format!("#[cfg({cfg})]\nmod m {{ use crate::b::U; }}\n")).is_empty()
    }),
    ("C181", |cfg| {
        c181::scan(&format!("#[cfg({cfg})]\nmod m {{ fn f() {{ assert!(is_held(&p)); }} }}\n"), false).is_empty()
    }),
    ("C187", |cfg| {
        let lock = "fn f() { let _ = OpenOptions::new().create_new(true).open(\"a.lock\"); }";
        !c187::scan(&format!("#[cfg({cfg})]\nmod m {{ {lock} }}\n"), false).is_empty()
    }),
    ("C189", |cfg| {
        let read = format!("#[cfg({cfg})]\nmod m {{ fn f() {{ include_str!(\"../../../../../crates/z.rs\"); }} }}\n");
        c189::scan(&read, "apps/a/crates/c/src/lib.rs", "apps/a/crates/c", false)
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

#[test]
fn every_check_that_asks_reads_what_a_shipped_build_holds() {
    for (id, sees) in CHECKS {
        for (cfg, shipped) in [
            ("any(windows, test)", true),
            ("windows", true),
            ("test", false),
            ("all(test, unix)", false),
        ] {
            assert_eq!(sees(cfg), shipped, "{id}: {cfg}");
        }
    }
}
