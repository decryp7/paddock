use super::*;

/// A reader for these tests: each line is `path = "<file>.rs" [<inline module>::]<name>`, one without a name is a line that nobody can follow,
/// and `broken` is no Rust.
struct Lines;

impl RustLex for Lines {
    fn mask(&self, text: &str) -> String {
        text.to_string()
    }

    fn uncommented(&self, text: &str) -> String {
        text.to_string()
    }

    fn production(&self, masked: &str) -> String {
        masked.to_string()
    }

    fn path_mods(&self, text: &str) -> Result<PathMods, String> {
        let mut all = PathMods::default();
        for line in text.lines() {
            if line == "broken" {
                return Err("it does not parse as Rust".into());
            }
            let (path, module) = line
                .strip_prefix("path = \"")
                .and_then(|l| l.split_once('"'))
                .unwrap();
            if module.is_empty() {
                all.hidden += 1;
                continue;
            }
            let mut inside: Vec<String> = module.trim().split("::").map(str::to_string).collect();
            let name = inside.pop().unwrap();
            let path = path.to_string();
            all.mods.push(PathMod { path, inside, name });
        }
        Ok(all)
    }
}

fn above<'a>(m: &'a Mounts, path: &str) -> Option<(&'a str, String)> {
    m.above(path).map(|(by, modules)| (by, modules.join("::")))
}

#[test]
fn a_path_counts_from_the_folder_of_the_file_and_of_the_modules_around_the_line() {
    let text = "path = \"x_tests.rs\" tests\npath = \"os/mod.rs\" system\npath = \"deep.rs\" inner::a\n\
                path = \"../../../out.rs\" out\npath = \"u.rs\" sys";
    let m = Mounts::read([("a/src/x.rs", text), ("b/src/lib.rs", text)], &Lines);
    for (file, by, module) in [
        ("a/src/x_tests.rs", "a/src/x.rs", "tests"),
        ("a/src/os/mod.rs", "a/src/x.rs", "system"),
        ("a/src/os/far/one.rs", "a/src/x.rs", "system::far::one"),
        ("a/src/os/far/mod.rs", "a/src/x.rs", "system::far"),
        ("a/src/x/inner/deep.rs", "a/src/x.rs", "inner::a"),
        ("b/src/inner/deep.rs", "b/src/lib.rs", "inner::a"),
        ("a/src/u.rs", "a/src/x.rs", "sys"),
    ] {
        assert_eq!(above(&m, file), Some((by, module.into())), "{file}");
    }
    assert_eq!(above(&m, "a/src/x.rs"), None);
    let named = m.files().count();
    assert_eq!(
        named, 8,
        "a path out of the repository names no file: {m:?}"
    );
}

#[test]
fn a_file_that_two_places_bring_in_is_named_by_where_it_lies() {
    let line = "path = \"common/mod.rs\" common";
    let m = Mounts::read([("a/tests/one.rs", line), ("a/tests/two.rs", line)], &Lines);
    assert_eq!(above(&m, "a/tests/common/mod.rs"), None);
    assert_eq!(above(&m, "a/tests/common/deep.rs"), None);
    for file in ["mod.rs", "deep.rs"] {
        let holders = m.holders(&format!("a/tests/common/{file}"));
        assert_eq!(holders, ["a/tests/one.rs", "a/tests/two.rs"], "{file}");
    }
    assert!(m.holders("a/tests/one.rs").is_empty());
}

#[test]
fn lines_that_lead_back_are_an_error_and_not_an_endless_walk() {
    let files = [("a.rs", "path = \"b.rs\" b"), ("b.rs", "path = \"a.rs\" a")];
    let m = Mounts::read(files, &Lines);
    assert!(m.origins("a.rs").unwrap_err().contains("lead back"));
}

/// The names of a crate's files, as the names of their tests begin.
#[test]
fn every_file_of_a_crate_has_the_module_that_its_tests_are_named_by() {
    let files = [
        ("t/dev/src/lib.rs", "path = \"odd.rs\" even"),
        (
            "t/dev/src/next/folder.rs",
            "path = \"folder_tests.rs\" tests",
        ),
        ("t/dev/src/next/folder_tests.rs", "path = \"more.rs\" more"),
        ("t/dev/src/page/mod.rs", "path = \"page_tests.rs\" tests"),
        ("t/dev/tests/it/main.rs", "path = \"../support/npm.rs\" npm"),
        ("t/dev/tests/it/x.rs", "path = \"x_cases.rs\" cases"),
        // Another crate, and one whose name only begins the same.
        ("t/other/src/a.rs", "path = \"hidden.rs\""),
        ("t/dev-old/src/a.rs", "path = \"hidden.rs\""),
    ];
    let of = CrateModules::read("t/dev", files, &Lines).unwrap();
    for (file, module) in [
        ("src/lib.rs", None),
        ("src/main.rs", None),
        ("src/odd.rs", Some("even")),
        ("src/next/folder.rs", Some("next::folder")),
        ("src/next/folder_tests.rs", Some("next::folder::tests")),
        ("src/next/more.rs", Some("next::folder::tests::more")),
        ("src/page/mod.rs", Some("page")),
        ("src/page/page_tests.rs", Some("page::tests")),
        // A plain `mod read_tests;`.
        ("src/runs/read_tests.rs", Some("runs::read_tests")),
        ("tests/it/main.rs", None),
        ("tests/support/npm.rs", Some("npm")),
        ("tests/it/x.rs", Some("x")),
        ("tests/it/x_cases.rs", Some("x::cases")),
        ("tests/it/golden/mod.rs", Some("golden")),
        ("build.rs", None),
        ("tests/support/alone.rs", None),
    ] {
        let got = of.of(&format!("t/dev/{file}")).unwrap();
        assert_eq!(got.as_deref(), module, "{file}");
    }
    assert_eq!(of.of("t/dev-old/src/a.rs").unwrap(), None);
}

#[test]
fn a_crate_with_a_line_that_nobody_can_follow_names_no_module_at_all() {
    for (text, why) in [
        (
            "path = \"a.rs\"",
            "in a macro or in the body of a function. Bring the file in by a `mod` line of its own",
        ),
        ("path = \"a.rs\" a\nbroken", "does not parse"),
    ] {
        let files = [("c/src/ok.rs", "path = \"b.rs\" b"), ("c/src/odd.rs", text)];
        let (file, said) = CrateModules::read("c", files, &Lines).err().unwrap();
        assert_eq!(file, "c/src/odd.rs");
        assert!(said.contains(why), "{said}");
    }
}
