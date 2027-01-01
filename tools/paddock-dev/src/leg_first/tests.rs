use super::*;
use serde_json::json;

const FIRST: &str = "(binary_id(=a::it) & (test(=x) | test(=y))) | (binary_id(=b) & test(=z))";

fn args(filter: &str, packages: &str) -> FirstArgs {
    FirstArgs {
        workspace: "crates".into(),
        first: FIRST.into(),
        packages: packages.into(),
        filter: filter.into(),
        must_look: true,
        obey_file_rights: true,
        display: false,
        more: vec!["--locked".into()],
    }
}

/// A listing that holds `tests` (`binary`, `test`, whether the filter takes it).
fn listing(tests: &[(&str, &str, bool)]) -> String {
    let mut suites = serde_json::Map::new();
    for (binary, test, taken) in tests {
        let suite = suites
            .entry((*binary).to_string())
            .or_insert_with(|| json!({"status": "listed", "binary-id": binary, "testcases": {}}));
        let status = if *taken { "matches" } else { "mismatch" };
        suite["testcases"][*test] = json!({"ignored": false, "filter-match": {"status": status}});
    }
    json!({"rust-suites": suites, "test-count": tests.len()}).to_string()
}

/// Answers with `codes` in turn, and keeps each command.
struct Fake {
    codes: Vec<i32>,
    text: Result<String, String>,
    ran: Vec<String>,
    failed: Result<bool, String>,
}

impl Runs for Fake {
    fn step(&mut self, args: &StepArgs) -> i32 {
        let how = if args.must_look && args.obey_file_rights { "strict " } else { "" };
        self.ran
            .push(format!("{how}{}: {}", args.name.as_deref().unwrap(), args.command.join(" ")));
        self.codes.remove(0)
    }
    fn text(&mut self, words: &[String]) -> Result<String, String> {
        self.ran.push(words.join(" "));
        self.text.clone()
    }
    fn failed(&mut self) -> Result<bool, String> {
        self.failed.clone()
    }
}

fn play(a: &FirstArgs, codes: &[i32], text: Result<String, String>) -> (First, Vec<String>) {
    play_with(a, codes, text, Ok(true))
}

fn play_with(a: &FirstArgs, codes: &[i32], text: Result<String, String>, failed: Result<bool, String>) -> (First, Vec<String>) {
    let mut fake = Fake {
        codes: codes.to_vec(),
        text,
        ran: Vec::new(),
        failed,
    };
    let ended = first(a, &["--all-features".to_string()], &mut fake);
    (ended, fake.ran)
}

const ALL: [(&str, &str, bool); 3] = [("a::it", "x", true), ("a::it", "y", true), ("b", "z", true)];

#[test]
fn only_a_test_that_ran_and_failed_ends_the_job() {
    let a = args("", "");
    let go = |f: &First| matches!(f, First::GoOn(_));
    let unknown = |f: &First| matches!(f, First::NotKnown(_));
    assert!(go(&play(&a, &[0, 0], Ok(listing(&ALL))).0));
    assert!(matches!(play(&a, &[0, 100], Ok(listing(&ALL))).0, First::Red(100, _)));
    // nextest did not get as far as a test, or something ended it.
    for code in [94, 96, 127, 143, -1] {
        assert!(unknown(&play(&a, &[0, code], Ok(listing(&ALL))).0), "{code}");
    }
    // A test that could not look, tests that do not compile, a list that nobody can read, or no test left.
    assert!(unknown(&play(&a, &[0, 6], Ok(listing(&ALL))).0));
    let (ended, ran) = play(&a, &[101], Ok(listing(&ALL)));
    assert!(unknown(&ended) && ran.len() == 1, "{ran:?}");
    assert!(unknown(&play(&a, &[0], Err("signal 9".into())).0));
    assert!(unknown(&play(&a, &[0], Ok("{}".into())).0));
    let (ended, ran) = play(&a, &[0], Ok(listing(&[("a::it", "other", true)])));
    assert!(go(&ended) && ran.len() == 2, "{ran:?}");
}

#[test]
fn only_a_test_that_failed_at_both_tries_ends_the_job() {
    let a = args("", "");
    for (failed, why) in [
        (Ok(false), "passed at its second try"),
        (Err("no report".to_string()), "is not known: no report"),
    ] {
        let (ended, _) = play_with(&a, &[0, 100], Ok(listing(&ALL)), failed);
        assert!(matches!(&ended, First::RedGoesOn(100, _, w) if w.contains(why)), "{ended:?}");
    }
    // A pass needs no report.
    assert!(matches!(
        play_with(&a, &[0, 0], Ok(listing(&ALL)), Err("no report".into())).0,
        First::GoOn(_)
    ));

    let d = tempfile::tempdir().unwrap();
    let report = |name: &str, body: &str| {
        let file = d.path().join(name);
        std::fs::write(
            &file,
            format!("<testsuites><testsuite name=\"a::it\">{body}</testsuite></testsuites>"),
        )
        .unwrap();
        file.display().to_string()
    };
    let passed = r#"<testcase name="x" classname="a::it"/>"#;
    let flaky = r#"<testcase name="y" classname="a::it"><flakyFailure message="m" type="t"/></testcase>"#;
    let red = r#"<testcase name="z" classname="a::it"><failure message="m" type="t"/></testcase>"#;
    let (only_flaky, both) = (
        report("flaky.xml", &format!("{passed}{flaky}")),
        report("both.xml", &format!("{flaky}{red}")),
    );
    assert_eq!(failed_in(&json!([&only_flaky])), Ok(false));
    assert_eq!(failed_in(&json!([&only_flaky, &both])), Ok(true));
    let cut = d.path().join("cut.xml");
    std::fs::write(&cut, "<testsuites><testsuite name=\"a").unwrap();
    for not_known in [json!([]), json!(null), json!([cut]), json!([d.path().join("gone.xml")])] {
        assert!(failed_in(&not_known).is_err(), "{not_known}");
    }
}

#[test]
fn the_leg_runs_its_own_tests_of_those_that_are_still_there() {
    let (ended, ran) = play(
        &args("package(=a)", "a b"),
        &[0, 100],
        Ok(listing(&[("a::it", "x", true), ("a::it", "new", true), ("b", "z", false)])),
    );
    let of_leg = "-p a -p b --all-features --locked";
    assert_eq!(
        ran,
        [
            format!("Failed last time, the build: cargo nextest run --no-run {of_leg}"),
            format!("cargo nextest list --message-format json {of_leg} -E package(=a)"),
            "strict Failed last time: cargo nextest run --profile ci --no-fail-fast -p a -p b --all-features --locked -E (binary_id(=a::it) & test(=x))".into(),
        ]
    );
    // The readers of a red app job take a line of this shape for a failure of tests.
    let First::Red(100, shown) = ended else { panic!("{ended:?}") };
    assert!(shown.starts_with("cargo nextest run "), "{shown}");
}

#[test]
fn a_red_job_tells_its_later_steps_to_do_nothing_and_no_other_does() {
    let d = tempfile::tempdir().unwrap();
    let later = d.path().join("env");
    assert_eq!(say(&First::GoOn("fine".into()), Some(&later)), 0);
    assert_eq!(say(&First::NotKnown("no list".into()), Some(&later)), 0);
    assert_eq!(
        say(&First::RedGoesOn(100, "cargo nextest run".into(), "flaky".into()), Some(&later)),
        5
    );
    assert!(!later.try_exists().unwrap());
    assert_eq!(say(&First::Red(100, "cargo nextest run".into()), Some(&later)), 5);
    assert_eq!(std::fs::read_to_string(&later).unwrap(), "PADDOCK_JOB_ABORTED=1\n");
}
