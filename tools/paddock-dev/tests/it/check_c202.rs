//! C202 (the shared crates and the developer tool do not throw the reason of a failure away): the host over fixture trees, each form red, each way out green, and
//! this working tree. Rust only: no JavaScript twin.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use super::check::{LIVE_STALL, live_base, repo_root, split_base_findings};
use paddock_approvals::Stage;
use paddock_dev::check::c202::{CONFIG, CONVERSIONS, Form, HELPERS, scan};
use paddock_dev::check::finding::Severity;
use paddock_dev::check::outcome::Outcome;
use paddock_dev::check::tree::Tree;
use paddock_dev::check::{RunOptions, RunResult, registry, run_checks_at, run_checks_in_at};
use std::path::Path;

fn git(root: &Path, args: &[&str]) {
    let out = paddock_dev::git_env::git().args(args).current_dir(root).output().unwrap();
    assert!(out.status.success(), "git {args:?}: {}", String::from_utf8_lossy(&out.stderr));
}

const HEAD: &str = "#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]\n";

fn options(root: &Path, app: &str) -> RunOptions {
    RunOptions {
        root: root.to_path_buf(),
        config: paddock_dev::check::config::Config::bare(app),
        scope: None,
        only: Some(vec!["C202".into()]),
        files: None,
        today: "2026-12-26".into(),
        base_ref: Some("origin/main".into()),
        ci: Some(false),
        main_run: false,
    }
}

/// The findings of a tree that holds these files where a change lands, as (file, line, message).
fn found(files: &[(&str, &str)]) -> Vec<(String, usize, String)> {
    let findings = report(files, Stage::Landing).findings;
    findings.into_iter().map(|f| (f.file, f.line, f.message)).collect()
}

fn report(files: &[(&str, &str)], stage: Stage) -> RunResult {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in files {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    run_checks_at(&options(d.path(), "fixture"), &registry(), stage).unwrap()
}

fn sites(body: &str) -> Vec<(usize, Form, Option<String>)> {
    scan(&format!("fn f() {{\n{body}\n}}\n"))
        .unwrap()
        .into_iter()
        .map(|s| (s.line, s.form, s.of))
        .collect()
}

#[test]
fn each_form_is_a_site_and_names_whose_result_it_was() {
    for (body, form, of) in [
        ("std::fs::read(p).ok()", Form::Ok, Some("fs::read")),
        ("Checkout::of(tree).ok()", Form::Ok, Some("of")),
        ("child.wait().ok();", Form::Ok, Some("wait")),
        ("a.and_then(Result::ok)", Form::Ok, None),
        ("held.ok()", Form::Ok, None),
        ("e.metadata().map(|m| m.len()).ok()", Form::Ok, Some("metadata")),
        ("line!(\"{}\", look().ok());", Form::Ok, Some("look")),
        ("json!({ \"a\": { \"b\": look().ok() } })", Form::Ok, Some("look")),
        ("let Ok(e) = read_dir(d) else { return };", Form::LetElse, Some("read_dir")),
        ("if let Ok(e) = read_dir(d) {}", Form::IfLet, Some("read_dir")),
        ("if let Some(Ok(e)) = next() {} else {}", Form::IfLet, Some("next")),
        ("if ready && let Ok(e) = read_dir(d) {}", Form::IfLet, Some("read_dir")),
        ("while let Ok(n) = pipe.read(b) {}", Form::IfLet, Some("read")),
        ("if let (Ok(n), Ok(m)) = (n.parse(), look()) {}", Form::IfLet, Some("look")),
        ("match look() { Ok(a) => a, Err(_) => 0 }", Form::ErrUnread, Some("look")),
        ("match look() { Ok(a) => a, Err(..) => 0 }", Form::ErrUnread, Some("look")),
        ("match look() { Ok(a) => a, Err(_why) => 0 }", Form::ErrUnread, Some("look")),
        ("match look() { Ok(0) | Err(_) => 0, Ok(n) => n }", Form::ErrUnread, Some("look")),
        (
            "match look() { Err(_) if late => 0, Err(why) => say(why), Ok(n) => n }",
            Form::ErrUnread,
            Some("look"),
        ),
        ("match said { Said::Done(Err(_)) => 0, _ => 1 }", Form::ErrUnread, None),
        (
            "match (n.parse(), look()) { (Err(_), _) => 0, (_, Err(_)) => 1, _ => 2 }",
            Form::ErrUnread,
            Some("look"),
        ),
        ("if let Err(_) = look() {}", Form::ErrUnread, Some("look")),
        ("let Err(_) = look() else { return };", Form::ErrUnread, Some("look")),
        ("while let Err(_) = look() {}", Form::ErrUnread, Some("look")),
        ("matches!(look(), Ok(false) | Err(_))", Form::ErrUnread, Some("look")),
        ("matches!(look().ok(), Some(1) if a)", Form::Ok, Some("look")),
        ("matches!(a, Some(1) if look().ok() == b)", Form::Ok, Some("look")),
        ("assert!(matches!(look(), Err(_)), \"{}\", 1);", Form::ErrUnread, Some("look")),
        ("select! { a = next() => match a { Err(_) => 1 } }", Form::ErrUnread, None),
        ("match look() { Ok(n) => n, _ => 0 }", Form::Rest, Some("look")),
        ("match look() { Ok(n) if n > 1 => n, Ok(0) => 1, _ => 0 }", Form::Rest, Some("look")),
        ("match look() { Ok(n) => n, _failed => 0 }", Form::Rest, Some("look")),
        ("match next() { Some(Ok(n)) => n, _ => 0 }", Form::Rest, Some("next")),
        (
            "match (n.parse(), look()) { (Ok(1), Ok(n)) => n, _ => 0 }",
            Form::Rest,
            Some("look"),
        ),
        ("matches!(look(), Result::Ok(1))", Form::MatchesOk, Some("look")),
        ("matches!(look(), Ok(1))", Form::MatchesOk, Some("look")),
        ("assert!(!matches!(look(), Ok(n) if n > 1));", Form::MatchesOk, Some("look")),
        ("matches!(next(), Some(Ok(_)))", Form::MatchesOk, Some("next")),
        // One place of the value has an `Ok` and no `Err`, whatever stands at the others.
        (
            "match next() { Some(Ok(n)) => n, Some(_) => 0, None => 1 }",
            Form::Rest,
            Some("next"),
        ),
        (
            "match rx.recv() { Ok(Ok(n)) => n, Ok(Err(why)) => say(why), _ => 0 }",
            Form::Rest,
            Some("recv"),
        ),
        (
            "match rx.recv() { Ok(Ok(n)) => n, Ok(_) => 0, Err(why) => say(why) }",
            Form::Rest,
            Some("recv"),
        ),
        ("matches!(rx.recv(), Ok(Err(Fault::Late)))", Form::MatchesOk, Some("recv")),
        ("match (n.parse(), b()) { (Ok(a), Ok(b)) => a, (_, _) => 0 }", Form::Rest, Some("b")),
        (
            "match (a(), b()) { (Ok(a), Ok(b)) => a, (Err(e), _) => say(e), _ => 0 }",
            Form::Rest,
            Some("b"),
        ),
        (
            "match (a(), b()) { (Ok(a), Ok(b)) => a, (Err(e), ..) => say(e), (Ok(_), ..) => 0 }",
            Form::Rest,
            Some("b"),
        ),
        ("match (a(), b()) { (Ok(1), n) => n, (_, n) => n }", Form::Rest, Some("a")),
        ("match look() { [Ok(a)] => a, [..] => 0 }", Form::Rest, Some("look")),
        (
            "match look() { Said { of: Ok(a) } => a, Said { .. } => 0 }",
            Form::Rest,
            Some("look"),
        ),
        ("match look() { &(Ok(a)) => a, _ => 0 }", Form::Rest, Some("look")),
        // A guard lets the rest, and what it names, go on to the next arm.
        (
            "match look() { Ok(n) => n, other if late => say(other), _ => 0 }",
            Form::Rest,
            Some("look"),
        ),
        (
            "match all.next() { Some(Ok(n)) => n, Some(other) if late => say(other), _ => 0 }",
            Form::Rest,
            Some("next"),
        ),
        // The fields of another variant are other places.
        (
            "match look() { Msg::A { r: Ok(n) } => n, Msg::B { r } => say(r), _ => 0 }",
            Form::Rest,
            Some("look"),
        ),
        (
            "match look() { Msg::A { r: Ok(n) } => n, Msg::B { r: Err(e) } => say(e), _ => 0 }",
            Form::Rest,
            Some("look"),
        ),
        ("match look() { Ok(n) => n, _failed @ Err(_) => 0 }", Form::ErrUnread, Some("look")),
        // An arm that only a test build has reads nothing in what is shipped.
        (
            "match look() { Ok(n) => n, #[cfg(test)] Err(why) => say(why), _ => 0 }",
            Form::Rest,
            Some("look"),
        ),
        // A result may have a second name.
        ("match look() { Answer::Ok(n) => n, _ => 0 }", Form::Rest, Some("look")),
        // What a call gives is borrowed from nobody who keeps it.
        ("look().as_ref().ok()", Form::Ok, Some("look")),
        ("look().map(|m| m.len()).as_ref().ok()", Form::Ok, Some("look")),
        ("self.look().as_deref().ok()", Form::Ok, Some("look")),
        ("line!(\"{}\", look().as_ref().ok());", Form::Ok, Some("look")),
        ("line!(\"{}\", a.look().map(f).as_ref().ok());", Form::Ok, Some("look")),
        ("if let Ok(n) = &look() {}", Form::IfLet, Some("look")),
        ("match &look() { Ok(a) => a, Err(_) => 0 }", Form::ErrUnread, Some("look")),
        ("match (&(look())) { Ok(a) => a, Err(_) => 0 }", Form::ErrUnread, Some("look")),
        // A cause that was only logged, or changed, is still not in the answer.
        ("look().inspect_err(|e| log(e)).ok()", Form::Ok, Some("inspect_err")),
        ("look().map_err(|_| ()).ok()", Form::Ok, Some("map_err")),
        // The name alone says nothing: another `new` may do more.
        ("Store::new(at).ok()", Form::Ok, Some("new")),
        // What could not be read of a folder is left out without a word.
        ("for e in fs::read_dir(d)?.flatten() {}", Form::Listing, Some("read_dir")),
        (
            "for e in d.read_dir().into_iter().flatten().flatten() {}",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "dirs.iter().flat_map(|d| fs::read_dir(d)).flatten()",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "let all = fs::read_dir(d)?; for e in all.flatten() {}",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "let mut all = d.read_dir()?; all.by_ref().flatten()",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "let all = match fs::read_dir(d) { Ok(all) => all, Err(why) => return say(why) }; all.flatten()",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "match fs::read_dir(d) { Ok(all) => all.flatten(), Err(why) => return say(why) }",
            Form::Listing,
            Some("read_dir"),
        ),
        (
            "if let There::Yes(all) = there(fs::read_dir(d)) { all.flatten() }",
            Form::Listing,
            Some("read_dir"),
        ),
        // "It isn't there" for every other error too.
        (
            "for e in crate::look::listing(d).into_iter().flatten() {}",
            Form::Listing,
            Some("listing"),
        ),
        ("let all = listing(d)?; all.iter().flatten()", Form::Listing, Some("read_dir")),
        (
            "fs::read_dir(d).into_iter().flat_map(|l| l.flatten())",
            Form::Listing,
            Some("read_dir"),
        ),
        ("fs::read_dir(d).map(|l| l.flatten().count())", Form::Listing, Some("read_dir")),
        ("d.metadata().is_ok()", Form::Asked, Some("metadata")),
        ("d.symlink_metadata().is_err()", Form::Asked, Some("symlink_metadata")),
        ("fs::read_dir(d).is_ok()", Form::Asked, Some("read_dir")),
        ("fs::read_link(d).is_ok()", Form::Asked, Some("read_link")),
        ("std::fs::read(d).is_err()", Form::Asked, Some("fs::read")),
        ("look::listing(d).is_ok()", Form::Asked, Some("listing")),
        ("look::written(&m).is_err()", Form::Asked, Some("written")),
        ("fs::read_to_string(d).map(f).is_ok()", Form::Asked, Some("read_to_string")),
        ("d.try_exists().is_ok()", Form::Asked, Some("try_exists")),
    ] {
        assert_eq!(sites(body), [(2, form, of.map(String::from))], "{body}");
    }
}

#[test]
fn a_conversion_a_borrow_and_the_error_itself_pass() {
    for body in [
        "text.trim().parse::<u32>().ok()",
        "u32::try_from(n).ok()",
        "let Ok(n) = u32::try_from(n) else { return };",
        "if let Ok(n) = text.parse::<u32>() {}",
        "line!(\"{}\", text.parse().ok());",
        "self.gaps.as_ref().ok()",
        "json!({ \"a\": gaps.as_ref().ok() })",
        "json!({ \"a\": self.gaps[2].as_ref().ok() })",
        "json!({ \"a\": self.gaps.as_ref().map(f).as_ref().ok() })",
        "self.all[i].as_ref().ok()",
        "(*held).as_mut().ok()",
        "text.parse::<u32>().as_ref().ok()",
        "if let Ok(n) = &held {}",
        "if let Ok(n) = &mut self.held {}",
        "if let Err(why) = look() {}",
        "let Err(why) = look() else { return };",
        "match look() { Ok(a) => a, Err(why) => say(why) }",
        "answer.ok(3)",
        "match text.parse::<u32>() { Ok(n) => n, Err(_) => 0 }",
        "matches!(text.parse::<u32>(), Err(_))",
        "assert!(matches!(u32::try_from(n), Err(_)));",
        "match &held { Ok(_) => 1, Err(_) => 0 }",
        "match look() { Ok(_) => 1, Err(Fault::Busy(_)) => 0, Err(why) => say(why) }",
        "matches!(look(), Err(Fault::Gone))",
        "match look() { Ok(n) => n, why => say(why) }",
        "match look() { Ok(n) => n, Err(Fault::Gone) => 0, _ => 1 }",
        "match look() { Ok(n) => n, Err(e) if gone(&e) => 0, _ => 1 }",
        "match text.parse() { Ok(n) => n, _ => 0 }",
        "match &held { Ok(n) => n, _ => 0 }",
        "match look() { Err(why) => say(why), _ => 0 }",
        "matches!(held.as_ref(), Ok(1))",
        "matches!(look(), ItemResult::Ok(_))",
        "match look() { ItemResult::Ok(n) => n, _ => 0 }",
        "match look() { ItemResult::Ok(n) => n, ItemResult::Err(_) => 0 }",
        "matches!(look(), Ok(1) | Err(Fault::Gone))",
        "match next() { Some(Ok(n)) => n, Some(Err(why)) => say(why), None => 1 }",
        "match rx.recv() { Ok(Ok(n)) => n, Ok(Err(why)) => say(why), Err(why) => say(why) }",
        "match rx.recv() { Ok(Ok(n)) => n, other => say(other) }",
        "match (a(), b()) { (Ok(a), Ok(b)) => a, (a, b) => say(a, b) }",
        "match (a(), b()) { (Ok(a), Ok(b)) => a, (Err(e), _) | (_, Err(e)) => say(e) }",
        "match look() { whole @ Ok(1) => say(whole), rest @ _ => say(rest) }",
        "match look() { Ok(n) => n, #[cfg(test)] Err(_) => 0, Err(why) => say(why) }",
        "match look() { Ok(n) => n, failed @ Err(_) => return failed }",
        "if let failed @ Err(_) = look() { say(failed) }",
        "match look() { Ok(n) => n, Err(e) if late => say(e), Err(e) => tell(e) }",
        "match (a(), b()) { (Ok(a), Ok(b)) => a, both @ (Err(_), _) => say(both), both @ (_, Err(_)) => say(both) }",
        "match m { Msg::A { r: Ok(n) } => n, Msg::A { r } => say(r), Msg::B { .. } => 0 }",
        "match next() { Some(Ok(n)) => n, Some(other) => say(other), _ => 0 }",
        "match never() { Ok(n) => n }",
        "let a = Err(why);",
        "say!(Err(why));",
        "match x { Some(_) | None => 1 }",
        "Regex::new(p).ok()",
        "regex::Regex::new(p).ok()",
        "let Ok(m) = syn::parse2::<syn::Meta>(ts) else { return };",
        "let Ok(n) = n.try_into() else { return };",
        "maybe.flatten()",
        "ws.read().is_ok()",
        "stream.read(&mut b).is_err()",
        "all.map(|l| l.flatten())",
        "let l = fs::read_dir(d)?; all.map(|l| l.flatten())",
        "all.iter().map(f).flatten()",
        "for e in fs::read_dir(d)? { e?; }",
        "let all = fs::read_dir(d)?; let all = maybe(); all.flatten()",
        "let held = d.metadata(); held.is_ok()",
        "child.wait().is_ok()",
        "fs::write(d, b).is_err()",
    ] {
        assert_eq!(sites(body), [], "{body}");
    }
}

/// The list is closed: whatever is not on it is refused, and every entry says why it is on it.
#[test]
fn a_call_that_is_not_on_the_list_is_refused() {
    for (name, why) in CONVERSIONS {
        let call = if name.contains("::") {
            format!("{name}(x)")
        } else {
            format!("x.{name}()")
        };
        assert_eq!(sites(&format!("{call}.ok()")), [], "{name}");
        assert!(why.len() > 20, "{name}");
    }
    assert_eq!(sites("x.parsed().ok()").len(), 1);
}

#[test]
fn a_reason_beside_the_place_excuses_that_place_and_no_other() {
    let of = |body: &str| found(&[("crates/a/src/lib.rs", &format!("{HEAD}{body}"))]);
    assert!(of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell().ok();\n}\n").is_empty());
    assert!(of("fn f() {\n    tell().ok(); // conformance: dropped-error — nobody waits any more\n}\n").is_empty());
    let bare = of("fn f() {\n    // conformance: dropped-error\n    tell().ok();\n}\n");
    assert!(bare.len() == 1 && bare[0].2.contains("gives no reason"), "{bare:?}");
    let next = of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell().ok();\n    look().ok();\n}\n");
    assert_eq!(next.iter().map(|f| f.1).collect::<Vec<_>>(), [5], "{next:?}");
    let left = of("fn f() {\n    // conformance: dropped-error — nobody waits any more\n    tell();\n}\n");
    assert!(left.len() == 1 && left[0].1 == 3 && left[0].2.contains("excuses no"), "{left:?}");
    // Whether this is a result only the compiler knows; beside a conversion the comment is idle either way.
    for (call, idle) in [
        ("look().unwrap_or(1)", 0),
        ("a.map_or(1, f)", 0),
        ("text.parse().unwrap_or(1)", 1),
        ("look().unwrap_or_else(f)", 1),
    ] {
        let got = of(&format!(
            "fn f() {{\n    // conformance: dropped-error — nobody waits any more\n    {call};\n}}\n"
        ));
        assert_eq!(got.len(), idle, "{call}: {got:?}");
    }
}

/// The findings, each of which fails the run.
fn red(files: &[(&str, &str)], stage: Stage) -> Vec<String> {
    let found = report(files, stage).findings;
    assert!(found.iter().all(|f| f.severity == Severity::Error), "{stage:?}: {found:?}");
    found.into_iter().map(|f| format!("{}:{} {}", f.file, f.line, f.message)).collect()
}

const STAGES: [Stage; 3] = [Stage::BranchPush, Stage::Trial, Stage::Landing];

/// One finding with the number of its places, on a branch as at a landing.
#[test]
fn a_crate_that_does_not_deny_the_lint_cannot_land() {
    let bad = "fn f() {\n    look().ok();\n    let Ok(a) = look() else { return };\n    // conformance: dropped-error — nobody waits any more\n    tell().ok();\n}\n";
    for files in [
        vec![("crates/a/src/lib.rs", bad)],
        // Named and not denied: the lint is off.
        vec![
            ("crates/a/src/lib.rs", "#![allow(clippy::let_underscore_must_use)]\n"),
            ("crates/a/src/x.rs", bad),
            ("crates/a/src/main.rs", bad),
        ],
    ] {
        for stage in STAGES {
            let one = red(&files, stage);
            assert!(
                one.len() == 1 && one[0].contains("a is not held") && one[0].contains(" place(s)"),
                "{stage:?}: {one:?}"
            );
        }
    }
    let red = red(&[("crates/a/src/lib.rs", bad)], Stage::Landing);
    assert!(red[0].contains("2 place(s)"), "the excused one is not counted: {red:?}");
}

/// Every root has to say it: a library, a program and each program in `bin`. An empty one has nothing that the lint could look at.
#[test]
fn a_crate_is_held_when_every_root_of_it_denies_the_lint() {
    let (good, bad) = (format!("{HEAD}fn f() {{}}\n"), "fn f() {}\n");
    let roots = [
        "crates/a/src/lib.rs",
        "crates/a/src/main.rs",
        "crates/a/src/bin/tool.rs",
        "crates/a/src/bin/two/main.rs",
    ];
    for lacking in roots {
        let files: Vec<(&str, &str)> = roots.map(|r| (r, if r == lacking { bad } else { &good })).into();
        let got = found(&files);
        assert!(got.len() == 1 && got[0].0 == lacking, "{got:?}");
    }
    let mut files: Vec<(&str, &str)> = roots.map(|r| (r, good.as_str())).into();
    files.extend([
        ("crates/a/src/bin/tool/part.rs", bad),
        ("crates/a/src/other.rs", bad),
        ("crates/b/src/lib.rs", "//! Empty.\n"),
    ]);
    assert_eq!(found(&files), []);
}

#[test]
fn a_dropped_error_in_a_crate_that_denies_the_lint_is_red_everywhere() {
    for stage in STAGES {
        let red = red(
            &[
                ("crates/a/src/lib.rs", HEAD),
                ("crates/a/src/x.rs", "fn f() {\n    look().ok();\n}\n"),
            ],
            stage,
        );
        assert!(red.len() == 1 && red[0].starts_with("crates/a/src/x.rs:2 "), "{stage:?}: {red:?}");
    }
}

/// Whether such a crate is held is not known, and that is never "held".
#[test]
fn a_crate_whose_root_cannot_be_read_is_red_everywhere() {
    for stage in STAGES {
        let red = red(&[("crates/a/src/lib.rs", "fn f( {\n"), ("crates/a/src/x.rs", "fn f() {}\n")], stage);
        assert!(red.len() == 2, "{stage:?}: {red:?}");
        assert!(
            red.iter().any(|m| m.contains("not looked at")) && red.iter().any(|m| m.contains("is not known")),
            "{red:?}"
        );
    }
}

#[test]
fn tests_and_their_helpers_are_not_read_and_everything_else_is() {
    let bad = "fn f() {\n    look().ok();\n}\n";
    let modules = "#[cfg(any(test, feature = \"test-support\"))]\npub mod testing;\nmod deep;\n#[cfg(feature = \"extra\")]\nmod extra;\n";
    let mut files = vec![
        ("crates/a/src/lib.rs".to_string(), format!("{HEAD}{modules}")),
        ("crates/a/src/deep.rs".into(), "#[cfg(test)]\nmod cases;\nmod real;\n".into()),
        ("crates/a/src/testing.rs".into(), bad.into()),
        ("crates/a/src/testing/part.rs".into(), bad.into()),
        ("crates/a/src/deep/cases.rs".into(), bad.into()),
        ("crates/a/src/tests.rs".into(), bad.into()),
        ("crates/a/tests/it/main.rs".into(), bad.into()),
        ("apps/x/src/lib.rs".into(), bad.into()),
    ];
    files.extend(HELPERS.iter().map(|(h, why)| {
        assert!(!why.is_empty(), "{h}");
        let file = if h.ends_with('/') {
            format!("{h}src/lib.rs")
        } else {
            h.to_string()
        };
        (file, bad.to_string())
    }));
    for read in [
        "crates/a/src/deep/real.rs",
        "crates/a/src/extra.rs",
        "crates/a/src/testing_of_tyres.rs",
    ] {
        files.push((read.into(), bad.into()));
    }
    let files: Vec<(&str, &str)> = files.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
    let mut got: Vec<String> = found(&files).into_iter().map(|f| f.0).collect();
    got.sort_unstable();
    assert_eq!(
        got,
        [
            "crates/a/src/deep/real.rs",
            "crates/a/src/extra.rs",
            "crates/a/src/testing_of_tyres.rs"
        ]
    );
}

/// A listing belongs to the function that made it.
#[test]
fn a_name_of_another_function_is_no_listing() {
    let text = "fn a() {\n    let all = fs::read_dir(d)?;\n}\nfn b() {\n    all.flatten();\n}\n";
    assert_eq!(scan(text).unwrap(), []);
}

const TOOL: &str = "tools/paddock-dev/src";

/// The findings of a tool with these modules, each as its file from `src/` and its text, beside the list of those that are not held.
fn of_the_tool(modules: &[(&str, &str)], list: Option<&str>) -> Vec<(String, usize, String)> {
    let mut files: Vec<(String, &str)> = modules.iter().map(|(f, text)| (format!("{TOOL}/{f}"), *text)).collect();
    files.extend(list.map(|text| (CONFIG.to_string(), text)));
    found(&files.iter().map(|(f, text)| (f.as_str(), *text)).collect::<Vec<_>>())
}

/// Held and not held modules, against the list.
#[test]
fn the_modules_that_are_not_held_are_those_that_the_list_names() {
    let (good, bad) = (format!("{HEAD}fn f() {{}}\n"), "fn f() {\n    look().ok();\n}\n");
    let dropped = format!("{HEAD}{bad}");
    let two = [
        ("a.rs", good.as_str()),
        ("b/mod.rs", bad),
        ("b/part.rs", bad),
        ("lib.rs", "mod a;\nmod b;\n"),
    ];
    assert_eq!(
        of_the_tool(&two, Some("not_held = [\"b\", \"lib\"]\n")),
        [],
        "what is not held is only named"
    );
    let new = "that are not held and don't stand here, so they are new, renamed or lost their line: ";
    let done = "that stand here and are held or gone: ";
    let red = |list: Option<&str>| {
        let got = of_the_tool(&two, list);
        assert!(got.iter().all(|f| f.0 == CONFIG), "{list:?}: {got:?}");
        got.into_iter().map(|f| f.2).collect::<Vec<_>>()
    };
    let ends = |list: Option<&str>, says: &[String]| {
        let got = red(list);
        let same = got.len() == says.len() && got.iter().zip(says).all(|(got, says)| got.ends_with(says));
        assert!(same, "{list:?}: {got:?}");
    };
    // Only the names that are wrong are said, never all.
    ends(Some("not_held = [\"lib\"]\n"), &[format!("{new}b")]);
    ends(None, &[format!("{new}b, lib")]);
    ends(Some("not_held = [\"a\", \"b\", \"gone\", \"lib\"]\n"), &[format!("{done}a, gone")]);
    // One goes and another one comes: a number would stay right.
    ends(Some("not_held = [\"a\", \"lib\"]\n"), &[format!("{new}b"), format!("{done}a")]);
    for (list, says) in [
        ("not_held = 2\n", "it lacks the list"),
        ("not_held = [\"lib\", \"b\"]\n", "`b` stands behind `lib`"),
        ("not_held = [\"b\", \"b\"]\n", "`b` stands behind `b`"),
        ("held = []\n", "nothing here is called `held`"),
        ("not_held = \n", "is not known"),
    ] {
        let got = red(Some(list));
        assert!(got.len() == 1 && got[0].contains(says), "{list:?}: {got:?}");
    }
    // The mark stands at the head of the module's own file, nowhere below it.
    let below = [("a/mod.rs", bad), ("a/part.rs", dropped.as_str())];
    assert_eq!(of_the_tool(&below, Some("not_held = [\"a\"]\n")), []);
    let held = [
        ("a/mod.rs", good.as_str()),
        ("a/part.rs", bad),
        ("b.rs", good.as_str()),
        ("b/part/deep.rs", bad),
    ];
    let got: Vec<(String, usize)> = of_the_tool(&held, Some("not_held = []\n"))
        .into_iter()
        .map(|f| (f.0, f.1))
        .collect();
    assert_eq!(got, [(format!("{TOOL}/a/part.rs"), 2), (format!("{TOOL}/b/part/deep.rs"), 2)]);
    // Without its own file nobody knows whether it is held.
    let headless = of_the_tool(&[("a/part.rs", "fn f() {}\n")], Some("not_held = []\n"));
    assert!(
        headless.len() == 1 && headless[0].2.contains("this module is held is not known"),
        "{headless:?}"
    );
    // The whole mark taken back.
    let lifted = format!("{HEAD}#![allow(clippy::let_underscore_must_use, reason = \"nobody waits\")]\nfn f() {{}}\n");
    let got = of_the_tool(&[("a.rs", &lifted)], Some("not_held = []\n"));
    assert!(
        got.len() == 1 && got[0].1 == 2 && got[0].2.contains("for the whole module"),
        "{got:?}"
    );
}

/// The list of a commit is compared with the one before it: it gets no new name, also when another one goes.
#[test]
fn the_list_never_gets_a_new_name() {
    let list = |names: &[&str]| format!("not_held = {names:?}\n");
    for (before, red) in [
        (None, Some("lacks where this branch began: a, b")),
        (Some(vec!["a"]), Some("lacks where this branch began: b")),
        (Some(vec!["a", "gone"]), Some("lacks where this branch began: b")),
        (Some(vec!["a", "b"]), None),
        (Some(vec!["a", "b", "c"]), None),
    ] {
        let d = tempfile::tempdir().unwrap();
        let write = |rel: &str, text: &str| {
            let to = d.path().join(rel);
            std::fs::create_dir_all(to.parent().unwrap()).unwrap();
            std::fs::write(to, text).unwrap();
        };
        let commit = || {
            git(d.path(), &["add", "."]);
            let who = ["-c", "user.name=t", "-c", "user.email=t@example.invalid"];
            git(d.path(), &[&who[..], &["commit", "-q", "-m", "x"]].concat());
        };
        git(d.path(), &["init", "-q", "-b", "main"]);
        write("a.md", "");
        if let Some(names) = &before {
            write(CONFIG, &list(names));
        }
        commit();
        write(CONFIG, &list(&["a", "b"]));
        for m in ["a", "b"] {
            write(&format!("{TOOL}/{m}.rs"), "fn f() {}\n");
        }
        commit();
        let mut o = options(d.path(), "fixture");
        o.base_ref = Some("main".into());
        let r = run_checks_at(&o, &registry(), Stage::Landing).unwrap();
        let got: Vec<&str> = r.findings.iter().map(|f| f.message.as_str()).collect();
        match red {
            None => assert_eq!(got, [] as [&str; 0], "{before:?}"),
            Some(says) => assert!(got.len() == 1 && got[0].contains(says), "{before:?}: {got:?}"),
        }
    }
}

/// A list that is there and can't be read (a folder in its place, for root too) is not an empty one: that is "not measured", no finding.
#[test]
fn a_list_that_cannot_be_read_is_not_measured() {
    let d = tempfile::tempdir().unwrap();
    std::fs::create_dir_all(d.path().join(CONFIG)).unwrap();
    std::fs::create_dir_all(d.path().join(TOOL)).unwrap();
    std::fs::write(d.path().join(TOOL).join("a.rs"), "fn f() {}\n").unwrap();
    assert!(std::fs::read(d.path().join(CONFIG)).is_err(), "the look fails here");
    let r = run_checks_at(&options(d.path(), "fixture"), &registry(), Stage::Landing).unwrap();
    let said: Vec<_> = r.findings.iter().map(|f| (f.message.as_str(), f.outcome)).collect();
    assert!(
        matches!(said[..], [(says, Some(Outcome::NotMeasured))] if says.ends_with("is not known: the file can't be read")),
        "{said:?}"
    );
}

/// Asked for one file of the tool, or for the list alone, the check still counts every module.
#[test]
fn a_run_over_some_files_counts_every_module() {
    let d = tempfile::tempdir().unwrap();
    for (rel, text) in [
        (format!("{TOOL}/a.rs"), format!("{HEAD}fn f() {{}}\n")),
        (format!("{TOOL}/b.rs"), "fn f() {}\n".into()),
        (CONFIG.into(), "not_held = []\n".into()),
        ("crates/a/src/lib.rs".into(), format!("{HEAD}fn f() {{}}\n")),
    ] {
        let to = d.path().join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    for (file, red) in [(format!("{TOOL}/a.rs"), 1), (CONFIG.into(), 1), ("crates/a/src/lib.rs".into(), 0)] {
        let mut some = options(d.path(), "fixture");
        some.files = Some(vec![file.clone()]);
        let run = run_checks_at(&some, &registry(), Stage::Landing).unwrap();
        assert_eq!(run.findings.len(), red, "{file}: {:?}", run.findings);
    }
}

/// A file that was not looked at is named, never passed over.
#[test]
fn a_file_that_does_not_parse_is_a_finding() {
    let files = [("crates/a/src/lib.rs", HEAD), ("crates/a/src/x.rs", "fn f( {\n")];
    let outcomes: Vec<_> = report(&files, Stage::Landing).findings.into_iter().map(|f| f.outcome).collect();
    assert_eq!(outcomes, [Some(Outcome::NotMeasured)]);
    let got = found(&files);
    assert!(
        got.len() == 1 && got[0].0 == "crates/a/src/x.rs" && got[0].2.contains("not looked at"),
        "{got:?}"
    );
}

/// Code that some shipped build has is read, whatever else its `cfg` names; code that needs `test` is not.
#[test]
fn what_a_shipped_build_can_hold_is_read() {
    for (cfg, read) in [
        ("any(target_os = \"linux\", test)", true),
        ("any(target_os = \"linux\", all(test, unix))", true),
        ("not(test)", true),
        ("any(windows, not(test))", true),
        ("feature = \"latest\"", true),
        ("not(all(test, windows))", true),
        ("test", false),
        ("all(test, unix)", false),
        ("all(unix, any(test, feature = \"test-support\"))", false),
        ("not(any(not(test), windows))", false),
    ] {
        for item in [
            "fn f() {\n    look().ok();\n}\n",
            "mod m {\n    fn f() { look().ok(); }\n}\n",
            "impl T {\n    fn f() { look().ok(); }\n}\n",
            "const C: Option<u8> = look().ok();\n",
            "trait T {\n    fn f() { look().ok(); }\n}\n",
            "make! { look().ok() }\n",
        ] {
            let got = scan(&format!("#[cfg({cfg})]\n{item}")).unwrap();
            assert_eq!(got.len(), usize::from(read), "{cfg}: {item}");
        }
        for part in [
            "let a = look().ok();",
            "let Ok(a) = look() else { return };",
            "{ look().ok(); }",
            "look().ok();",
            "say!(look().ok());",
            "x = look().ok();",
            "a.b = look().ok();",
            "x += look().ok().unwrap_or(0);",
            "x[0].b = look().ok();",
        ] {
            let got = scan(&format!("fn f() {{\n    #[cfg({cfg})]\n    {part}\n}}\n")).unwrap();
            assert_eq!(got.len(), usize::from(read), "{cfg}: {part}");
        }
        for (before, after) in [
            ("trait T {", "fn f() { look().ok(); } }"),
            ("impl T {", "const C: Option<u8> = look().ok(); }"),
            ("fn f() { match x {", "A => look().ok(), } }"),
            ("fn f() { S {", "a: look().ok() }; }"),
        ] {
            let got = scan(&format!("{before}\n#[cfg({cfg})]\n{after}\n")).unwrap();
            assert_eq!(got.len(), usize::from(read), "{cfg}: {before} {after}");
        }
    }
}

/// Words are no lint level, and one that holds on one system only is none for the others.
#[test]
fn only_a_deny_that_holds_everywhere_makes_a_crate_held() {
    let lint = "clippy::let_underscore_must_use";
    for (head, held) in [
        (format!("#![deny({lint})]"), true),
        (format!("#![deny(clippy::all, {lint}, reason = \"it hides\")]"), true),
        (format!("#![cfg_attr(not(test), deny({lint}))]"), true),
        (format!("//! We deny({lint}) here."), false),
        (format!("#![doc = \"deny {lint}\"]"), false),
        (format!("#![cfg_attr(windows, deny({lint}))]"), false),
        (format!("#![cfg_attr(all(not(test), windows), deny({lint}))]"), false),
        (format!("#![warn({lint})]"), false),
        ("#![deny(clippy::let_unit_value)]".into(), false),
    ] {
        let got = found(&[("crates/a/src/lib.rs", &format!("{head}\nfn f() {{}}\n"))]);
        assert_eq!(got.is_empty(), held, "{head}: {got:?}");
    }
}

/// The lint is taken back only with a reason, at one place, and never for the whole crate.
#[test]
fn an_exception_to_the_lint_says_why_and_never_covers_a_crate() {
    let lint = "clippy::let_underscore_must_use";
    let of = |file: &str, attr: &str| {
        let body = format!("{attr}\nfn f() {{}}\n");
        let files = [("crates/a/src/lib.rs", HEAD.to_owned()), (file, format!("{HEAD}{body}"))];
        let files: Vec<(&str, &str)> = files.iter().map(|(rel, text)| (*rel, text.as_str())).collect();
        found(&files).into_iter().map(|f| f.1).collect::<Vec<_>>()
    };
    let (root, below) = ("crates/a/src/lib.rs", "crates/a/src/x.rs");
    for (attr, red) in [
        (format!("#[allow({lint})]"), true),
        (format!("#[expect({lint}, {lint}_untyped)]"), true),
        (format!("#[expect({lint}, reason = \" \")]"), true),
        (format!("#[expect({lint}, reason = r\" \")]"), true),
        (format!("#[expect({lint}, reason = \"\\t\")]"), true),
        (format!("#[expect({lint}, reason = r\"nobody waits\")]"), false),
        (format!("#[cfg_attr(windows, allow({lint}))]"), true),
        (format!("#[cfg_attr(true, allow({lint}))]"), true),
        ("#[allow(clippy::restriction)]".into(), true),
        (format!("#[expect({lint}, reason = \"nobody waits\")]"), false),
        (format!("#[cfg_attr(windows, allow({lint}, reason = \"nobody waits\"))]"), false),
        (format!("#[cfg_attr(test, allow({lint}))]"), false),
        (format!("#[cfg(test)]\n#[allow({lint})]"), false),
        ("#[allow(clippy::unwrap_used)]".into(), false),
        (format!("#[deny({lint})]"), false),
    ] {
        let want: &[usize] = if red { &[2] } else { &[] };
        assert_eq!(of(root, &attr), want, "{attr}");
        assert_eq!(of(below, &attr), want, "{attr}");
    }
    let whole = format!("#![allow({lint}, reason = \"nobody waits\")]");
    assert_eq!(of(root, &whole), [2], "with a reason too");
    assert!(of(below, &whole).is_empty(), "one file is one place");
    let bare = format!("#![allow({lint})]");
    assert_eq!((of(root, &bare), of(below, &bare)), (vec![2], vec![2]));
}

/// `syn` does not parse a macro's arguments; an exception in them needs its reason all the same.
#[test]
fn an_exception_in_a_macro_says_why() {
    let lint = "clippy::let_underscore_must_use";
    for (attr, red) in [
        (format!("#[allow({lint})]"), true),
        (format!("#![allow({lint})]"), true),
        (format!("#[allow({lint}, reason = \"nobody waits\")]"), false),
        ("#[$meta]".into(), false),
    ] {
        for (open, close) in [("make! {", "}"), ("macro_rules! m { () => {", "}; }")] {
            let body = format!("{HEAD}{open}\n{attr}\nfn f() {{}}\n{close}\n");
            let got: Vec<usize> = found(&[("crates/a/src/lib.rs", &body)]).into_iter().map(|f| f.1).collect();
            assert_eq!(got, if red { vec![3] } else { vec![] }, "{open} {attr}");
        }
    }
}

/// The bans of `crates/clippy.toml` hold in tests and examples too, so an exception says why there as well.
#[test]
fn an_exception_to_a_ban_says_why_in_every_file() {
    let (ban, root) = ("clippy::disallowed_methods", ("crates/a/src/lib.rs", HEAD));
    for (attr, red) in [
        (format!("#[allow({ban})]"), true),
        (format!("#[expect({ban}, reason = \" \")]"), true),
        (format!("#![allow({ban})]"), true),
        (format!("#[cfg_attr(test, allow({ban}))]"), true),
        (format!("#[cfg(test)] #[allow({ban})]"), true),
        ("#[allow(clippy::style)]".into(), true),
        (format!("#[expect({ban}, reason = \"measured\")]"), false),
        (format!("#[deny({ban})]"), false),
        ("#[allow(clippy::unwrap_used)]".into(), false),
    ] {
        let want: &[usize] = if red { &[1] } else { &[] };
        let body = format!("{attr}\nfn f() {{}}\n");
        for file in [
            "crates/a/tests/it/x.rs",
            "crates/a/examples/x.rs",
            "crates/a/fuzz/fuzz_targets/x.rs",
        ] {
            let all = found(&[root, (file, &body)]);
            let got: Vec<usize> = all.iter().map(|f| f.1).collect();
            assert_eq!(got, want, "{file} {attr} {all:?}");
        }
        let in_a_macro = format!("make! {{\n{attr}\nfn f() {{}}\n}}\n");
        let got = found(&[root, ("crates/a/tests/it/x.rs", &in_a_macro)]);
        assert_eq!(got.len(), usize::from(red), "{attr}");
    }
}

/// Asked for one file, the check still knows its crate: the root that denies the lint, and the module that only tests see.
#[test]
fn a_run_over_some_files_reads_the_roots_of_their_crates() {
    let d = tempfile::tempdir().unwrap();
    let bad = "fn f() {\n    look().ok();\n}\n";
    for (rel, text) in [
        ("lib.rs", format!("{HEAD}#[cfg(test)]\nmod fake;\nmod real;\nmod other;\n")),
        ("fake.rs", bad.into()),
        ("real.rs", bad.into()),
        ("other.rs", bad.into()),
    ] {
        let to = d.path().join("crates/a/src").join(rel);
        std::fs::create_dir_all(to.parent().unwrap()).unwrap();
        std::fs::write(to, text).unwrap();
    }
    let mut some = options(d.path(), "fixture");
    some.files = Some(["real", "fake"].map(|f| format!("crates/a/src/{f}.rs")).into());
    let run = run_checks_at(&some, &registry(), Stage::Landing).unwrap();
    let got: Vec<(&str, usize)> = run.findings.iter().map(|f| (f.file.as_str(), f.line)).collect();
    assert_eq!(got, [("crates/a/src/real.rs", 2)], "{:?}", run.findings);
}

/// Each helper stands in the tree: a name that is gone would leave its successor unread.
#[test]
fn every_named_helper_is_there() {
    for (h, _) in HELPERS {
        repo_root().join(h).metadata().unwrap_or_else(|e| panic!("{h}: {e}"));
    }
}

/// The check over this working tree.
fn live() -> RunResult {
    let root = repo_root();
    paddock_testkit::guarded("C202 over the live tree", LIVE_STALL, move |progress| {
        let tree = Tree::open(&root).with_progress(move || progress.tick());
        let mut opts = options(&root, "paddock");
        opts.base_ref = Some(live_base(&root));
        run_checks_in_at(&tree, &opts, &registry(), Stage::BranchPush).unwrap()
    })
}

const PORTS: &str = "apps/debrief/crates/debrief-core/src/ports/query.rs";
const QUESTIONS: &str = "pub trait Query {\n    fn summary(&self) -> StoreResult<SummaryReply>;\n    fn read(&self, req: &ReadQuery) -> StoreResult<ReadReply>;\n    fn dir(&self) -> PathBuf;\n}\n";

/// The lines that C202 names in one file of Debrief with this body, beside ports with the questions `summary` and `read`. The file stands
/// in the app's folder, but not where the app has its code today: code that moves is still read.
fn in_debrief(body: &str) -> Vec<usize> {
    let file = "apps/debrief/app/src/notes.rs";
    let text = format!("fn f(store: &dyn Store) {{\n{body}\n}}\n");
    let found = found(&[(PORTS, QUESTIONS), (file, &text)]);
    found.into_iter().inspect(|f| assert_eq!(f.0, file, "{f:?}")).map(|f| f.1).collect()
}

#[test]
fn debrief_never_throws_away_why_its_store_did_not_answer() {
    for body in [
        "store.summary().ok();",
        "self.engine.store.read(&q).unwrap_or_default();",
        "win.store()?.summary().unwrap_or(none);",
        "found_store.as_ref().summary().map_or(0, |s| s.count);",
        "store.with(|s| s.summary()).map(|s| s.fields).ok();",
        "store.with(|s| { let q = q(); s.read(&q) }).map_err(AiError::from).unwrap_or_default();",
        "let Ok(s) = store.summary() else { return };",
        "if let Ok(s) = store.summary() {}",
        "match store.summary() { Ok(s) => s, Err(_) => none() };",
        "match store.summary() { Ok(s) => s, _ => none() };",
        "let found = store.summary().is_ok_and(|s| s.count > 0);",
        "let there = store.read(&q).is_ok();",
        "let s = store.summary().unwrap_or_else(|_| none());",
        "let s = store.summary().unwrap_or_else(|_why| none());",
        "let _ = store.summary();",
        // The rows without what is missing among them.
        "let n = fields.parts().0.len();",
        "let (rows, _) = found.into_parts();",
        "let (rows, _cuts) = found.parts();",
    ] {
        assert_eq!(in_debrief(body), [2], "{body}");
    }
    for body in [
        // The error goes on, or somebody reads it.
        "let s = store.summary()?;",
        "let s = store.summary().unwrap_or_else(|why| said(why));",
        "match store.summary() { Ok(s) => s, Err(why) => said(why) };",
        // The option inside an answer is no error.
        "let to = store.summary()?.to.unwrap_or(0);",
        "let to = store.summary()?.to.unwrap_or_default();",
        // No question to the store: another thing that is read, a method that answers without a result, and any other error of Debrief.
        "file.read(&mut bytes).ok();",
        "let d = store.dir().metadata().ok();",
        "text.parse().unwrap_or_default();",
        "let (rows, cuts) = found.parts();",
        "let (_, cuts) = found.parts();",
        "let rows = found.without_cuts(\"only counted\");",
        "std::fs::read_to_string(p).ok();",
        "// conformance: dropped-error — only a suggestion, and the next question says why\nstore.summary().ok();",
    ] {
        assert_eq!(in_debrief(body), [0_usize; 0], "{body}");
    }
}

/// A folder of Debrief that can't be listed is not taken for an empty one.
#[test]
fn debrief_never_takes_a_folder_that_cannot_be_listed_for_an_empty_one() {
    for body in [
        "let Ok(entries) = std::fs::read_dir(d) else { return };",
        "for e in std::fs::read_dir(d)?.flatten() {}",
        "let e = dir.read_dir().ok();",
        "let e = paddock_env::list_folder(d, |_| ());",
        "let e = list_folder(d, |_why| {});",
        "let e = paddock_env::list_whole_folder(&d).ok();",
        "let empty = paddock_env::list_whole_folder(&d).is_ok_and(|e| e.is_empty());",
        "let e = std::fs::read_dir(d).map_or(0, |e| e.count());",
        "let e = list_whole_folder(&d).unwrap_or_default();",
        "let e = list_whole_folder(&d).unwrap_or_else(|_| Vec::new());",
        "let there = list_whole_folder(&d).is_ok();",
    ] {
        assert_eq!(in_debrief(body), [2], "{body}");
    }
    for body in [
        "for e in std::fs::read_dir(d)? { e?; }",
        "let e = list_whole_folder(&d).unwrap_or_else(|why| said(why));",
        "let n = text.parse().unwrap_or(1);",
        "let e = paddock_env::list_folder(d, |why| seen.push(why));",
        "// conformance: dropped-error — only the words of a hint hang on it\nlet e = paddock_env::list_folder(d, |_| ());",
    ] {
        assert_eq!(in_debrief(body), [0_usize; 0], "{body}");
    }
}

#[test]
fn debrief_without_the_questions_of_its_store_is_not_measured() {
    let other = "pub trait Query {\n    fn summary(&self) -> Answer;\n}\n";
    let file = ("apps/debrief/crates/debrief-ai/src/lib.rs", "fn f() {}\n");
    for files in [vec![file], vec![file, (PORTS, other)]] {
        let found = report(&files, Stage::Landing).findings;
        assert!(found.iter().any(|f| f.outcome == Some(Outcome::NotMeasured)), "{found:?}");
    }
    // Ports that can't be read are said to be so, and never taken for a store without questions.
    let found = report(&[file, (PORTS, "pub trait Query {")], Stage::Landing).findings;
    assert!(found.iter().any(|f| f.file == PORTS), "{found:?}");
}

#[test]
fn debrief_without_its_app_or_its_crates_is_not_measured() {
    let of = |files: &[(&str, &str)]| -> Vec<String> {
        let found = report(files, Stage::Landing).findings.into_iter();
        found.filter(|f| f.outcome == Some(Outcome::NotMeasured)).map(|f| f.file).collect()
    };
    let (ports, app) = ((PORTS, QUESTIONS), ("apps/debrief/app/src/main.rs", "fn main() {}\n"));
    assert_eq!(of(&[ports]), ["apps/debrief/app/"]);
    assert_eq!(of(&[ports, app]), [""; 0]);
    let elsewhere = ("apps/debrief/window/src/main.rs", "fn main() {}\n");
    assert_eq!(of(&[ports, elsewhere]), ["apps/debrief/app/"]);
}

#[test]
fn live_c202_debrief_drops_no_answer_of_its_store() {
    let found = live();
    let of_debrief: Vec<_> = found.findings.iter().filter(|f| f.file.starts_with("apps/debrief/")).collect();
    assert!(of_debrief.is_empty(), "{of_debrief:#?}");
}

/// The positive control on the real modules: with one dropped error in it, each that is held is red, and without its mark each one is counted.
#[test]
fn live_c202_every_held_module_of_the_tool_is_red_with_one_dropped_error() {
    let src = repo_root().join(TOOL);
    let mut heads = Vec::new();
    for entry in std::fs::read_dir(&src).unwrap() {
        let entry = entry.unwrap();
        let name = entry.file_name().into_string().unwrap();
        let file = if entry.file_type().unwrap().is_dir() {
            format!("{name}/mod.rs")
        } else {
            name
        };
        match std::fs::read_to_string(src.join(&file)) {
            Ok(text) => heads.push((file, text)),
            // `<name>.rs` beside `<name>/` is the head then.
            Err(why) => assert_eq!(why.kind(), std::io::ErrorKind::NotFound, "{file}"),
        }
    }
    let held: Vec<&(String, String)> = heads.iter().filter(|(_, text)| text.contains(HEAD.trim_end())).collect();
    println!("{} of {} files at the top of the tool have the mark", held.len(), heads.len());
    assert!(!held.is_empty() && heads.len() > 100, "{} of {}", held.len(), heads.len());
    for (file, text) in held {
        let planted = format!("{text}\nfn planted() {{\n    look().ok();\n}}\n");
        let line = planted.lines().count() - 1;
        let red = of_the_tool(&[(file, &planted)], Some("not_held = []\n"));
        assert!(red.iter().any(|f| f.0.ends_with(file) && f.1 == line), "{file}: {red:?}");
        let unmarked = text.replace(HEAD.trim_end(), "");
        let red = of_the_tool(&[(file, &unmarked)], Some("not_held = []\n"));
        assert!(
            red.iter().any(|f| f.0 == CONFIG && f.2.contains("lost their line: ")),
            "{file}: {red:?}"
        );
    }
}

/// Every crate of this working tree denies the lint, the modules of the tool that the list leaves out do, and none of them drops an error
/// without its reason.
#[test]
fn live_c202_no_crate_has_a_finding() {
    let r = live();
    let record = &r.runs.iter().find(|x| x.record.check == "C202").expect("a run record").record;
    assert!(record.control, "the control found its planted places");
    assert!(record.probes > 500, "only {} files were read", record.probes);
    // A shallow checkout has no base to compare the number with, and says so.
    let own = split_base_findings(&r).1;
    let left: Vec<_> = own.iter().filter(|f| f.inline_waiver.is_none()).collect();
    assert!(left.is_empty(), "{left:?}");
}
