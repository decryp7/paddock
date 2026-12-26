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

/// Whether a check finds something in a file.
type Finds = fn(&str) -> bool;

/// Each check that asks, with a function that holds what it looks for.
const CHECKS: [(&str, &str, Finds); 6] = [
    ("C178", "fn f() { crate::b::u(); }", |t| !c178::edges(t).is_empty()),
    ("C181", "fn f() { assert!(is_held(&p)); }", |t| !c181::scan(t, false).is_empty()),
    (
        "C187",
        "fn f() { let _ = OpenOptions::new().create_new(true).open(\"a.lock\"); }",
        |t| !c187::scan(t, false).is_empty(),
    ),
    ("C189", "fn f() { include_str!(\"../../../../../crates/z.rs\"); }", |t| {
        !c189::scan(t, "apps/a/crates/c/src/lib.rs", "apps/a/crates/c", false).0.is_empty()
    }),
    ("C191", "fn f() { let _ = std::process::Command::new(\"df\").status(); }", |t| {
        !c191::scan_rust(t).unwrap().is_empty()
    }),
    ("C202", "fn f() { look().ok(); }", |t| !c202::scan(t).unwrap().is_empty()),
];

/// Each place in a file where the attribute (`#`) can stand above a function or what it stands in.
const SHAPES: [&str; 5] = ["# mod m { F }", "# F", "impl T { # F }", "# impl T { F }", "trait T { # F }"];

/// Windows ships what stands under `any(windows, test)`, and a test build holds it: both kinds of check read it.
#[test]
fn a_check_of_production_reads_what_ships_and_a_check_of_tests_what_tests_hold() {
    let mut wrong = Vec::new();
    for (id, function, finds) in CHECKS {
        let in_tests = ["C181", "C189"].contains(&id);
        for (cfg, found) in [
            ("any(windows, test)", true),
            ("windows", !in_tests),
            ("test", in_tests),
            ("all(test, unix)", in_tests),
        ] {
            for shape in SHAPES {
                let text = shape.replace('#', &format!("#[cfg({cfg})]\n")).replace('F', function);
                if finds(&text) != found {
                    wrong.push(format!("{id} {cfg}: {shape}"));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{wrong:#?}");
}
