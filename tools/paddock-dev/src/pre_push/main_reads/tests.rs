//! Every sentence of the row, from answers that main's tool really gave (30 December 2026, commit 2844d08895, on one invented commit each),
//! and the call itself with stand-ins for the two tools.

use super::*;
use paddock_testkit::stand_in::Actions;
use paddock_testkit::{Scratch, StandIn};

const MODEL_OK: &str = r#"{"ok":true,"new":0,"onBase":2,"atTip":2}"#;
const PLAN_OK: &str = r#"{"ok":true,"dry_run":true,"gates":[{"id":"registrations","action":"run","command":"dev check registrations","heavy":false},{"id":"doctests","action":"skip","reason":"off","skip_reason":"not-here"}]}"#;
/// A new key in `docs/ci-active-apps.toml`: only the plan refuses it, in a row.
const ACTIVE_KEY: &str = r#"{"ok":true,"dry_run":true,"gates":[{"id":"active-apps","action":"broken","reason":"docs/ci-active-apps.toml: unknown key \"new_key\" (keys: active, nightly_demos, decided, by, reason, next)"},{"id":"fmt crates","action":"run","command":"cargo fmt","heavy":false}]}"#;
/// A new key in a `graph` of a `paddock.ci.json`: both questions refuse it.
const GRAPH_KEY_MODEL: &str = r#"{"ok":false,"error":"::error::unresolved-imports: the model of the pushed tip could not be read: tools/paddock-dev/paddock.ci.json: unknown field `graph.new_key` (tests, smoke, whole, reads)","hint":"This is not a finding in your change.","exit":6,"kind":"not-measured"}"#;
const GRAPH_KEY_PLAN: &str = r#"{"ok":false,"error":"The planner could not plan this change: the repository model could not be read: tools/paddock-dev/paddock.ci.json: unknown field `graph.new_key` (tests, smoke, whole, reads). Check that the file is tracked and readable.","hint":"Run `./dev plan --files <a,b>` to see the same error.","exit":1,"kind":"failure"}"#;
/// A job of `ci.yml` that belongs to no project: only the model refuses it.
const LONELY_JOB: &str = r#"{"ok":false,"error":"::error::unresolved-imports: the model of the pushed tip could not be read: 1 reader(s) could not read a file, so the model has a hole: ci could not read .gitea/workflows/ci.yml: its jobs do not model: line 1791: the job runs for no project","hint":"This is not a finding in your change.","exit":6,"kind":"not-measured"}"#;
const TOO_OLD: &str =
    r#"{"ok":false,"error":"unrecognized subcommand 'unresolved'","hint":"Run `./dev --help` for the commands.","exit":2,"kind":"usage"}"#;

const RANGE: &str = "abc..HEAD";
const NEXT: &str = "::warning::main-reads: Next: land the code that reads it first, in a branch of its own and without the new data (rule 135), then merge main here. If this branch brings nothing new, merge origin/main: main's reader is newer than yours.";

/// One tool as a program: what it answers to the two questions, with the exit code.
fn tool(dir: &Path, name: &str, model: (&str, i32), plan: (&str, i32)) -> paddock_testkit::stand_in::Installed {
    std::fs::create_dir_all(dir).unwrap();
    let says = |(text, code): (&str, i32)| Actions::new().stdout(text).stderr("a warning of the tool").exit(code);
    StandIn::new(dir, name)
        .when_args(&["--json", "check", "unresolved"], says(model))
        .when_args(&["--json", "check", "--pre-push"], says(plan))
        .exit(99)
        .records_args()
        .install()
        .unwrap()
}

fn look_with(dir: &Path, main: Result<PathBuf, String>, own: &Path) -> Report {
    let env = paddock_env::vars().collect();
    look(dir, RANGE, Some("2844d088953eddd2"), &main, &Ok(own.to_path_buf()), &env).unwrap()
}

/// What the row says for each pair of answers, with real programs: the text is written out here.
#[test]
fn each_answer_of_the_two_tools_has_its_own_sentence() {
    let ok = ((MODEL_OK, 0), (PLAN_OK, 0));
    let refuses =
        "::warning::main-reads: main's tool (origin/main 2844d088953e) can't read what this branch brings, so ./dev land would stop: ";
    let not_known = "::warning::main-reads: not known whether main's tool (origin/main 2844d088953e) can read this branch: ";
    let again = "::warning::main-reads: Next: run `./dev check main-reads --range abc..HEAD` again.";
    let active =
        r#"row active-apps: docs/ci-active-apps.toml: unknown key "new_key" (keys: active, nightly_demos, decided, by, reason, next)"#;
    let graph = "unresolved-imports: the model of the pushed tip could not be read: tools/paddock-dev/paddock.ci.json: unknown field `graph.new_key` (tests, smoke, whole, reads) (and 1 more, all of them with --json)";
    let job = "unresolved-imports: the model of the pushed tip could not be read: 1 reader(s) could not read a file, so the model has a hole: ci could not read .gitea/workflows/ci.yml: its jobs do not model: line 1791: the job runs for no project";
    let both = "main-reads: no warning for what this branch's own tool refuses too; its own row says it: ";
    let old = "it is too old for the question (unrecognized subcommand 'unresolved')";
    type Answers<'a> = ((&'a str, i32), (&'a str, i32));
    let cases: Vec<(&str, Answers, Answers, Exit, Vec<String>)> = vec![
        (
            "an ordinary branch",
            ok,
            ok,
            Exit::Ok,
            vec!["main-reads: main's tool (origin/main 2844d088953e) can read this branch.".into()],
        ),
        (
            "a new key in docs/ci-active-apps.toml",
            ((MODEL_OK, 0), (ACTIVE_KEY, 0)),
            ok,
            Exit::Findings,
            vec![format!("{refuses}{active}"), NEXT.into()],
        ),
        (
            "a new key in a graph",
            ((GRAPH_KEY_MODEL, 6), (GRAPH_KEY_PLAN, 1)),
            ok,
            Exit::Findings,
            vec![format!("{refuses}{graph}"), NEXT.into()],
        ),
        (
            "a job of no project",
            ((LONELY_JOB, 6), (PLAN_OK, 0)),
            ok,
            Exit::Findings,
            vec![format!("{refuses}{job}"), NEXT.into()],
        ),
        (
            "both refuse",
            ((LONELY_JOB, 6), (ACTIVE_KEY, 0)),
            ((LONELY_JOB, 6), (ACTIVE_KEY, 0)),
            Exit::Ok,
            vec![format!("{both}{job} (and 1 more, all of them with --json)")],
        ),
        (
            "the own tool refuses another thing",
            ((LONELY_JOB, 6), (ACTIVE_KEY, 0)),
            ((LONELY_JOB, 6), (PLAN_OK, 0)),
            Exit::Findings,
            vec![format!("{refuses}{active}"), NEXT.into(), format!("{both}{job}")],
        ),
        (
            "main's tool is too old",
            ((TOO_OLD, 2), (PLAN_OK, 0)),
            ok,
            Exit::NotMeasured,
            vec![
                format!("{not_known}{old}"),
                "::warning::main-reads: Next: run `git fetch origin`, which may bring a newer main, then `./dev check main-reads --range abc..HEAD`."
                    .into(),
            ],
        ),
        (
            "an answer that is cut off",
            ((MODEL_OK, 0), (&PLAN_OK[..80], 0)),
            ok,
            Exit::NotMeasured,
            vec![
                format!("{not_known}its answer can't be read (exit 0): EOF while parsing a string at line 1 column 80"),
                again.into(),
            ],
        ),
        (
            "no answer at all, as after a crash",
            (("", 101), (PLAN_OK, 0)),
            ok,
            Exit::NotMeasured,
            vec![
                format!("{not_known}its answer can't be read (exit 101): EOF while parsing a value at line 1 column 0"),
                again.into(),
            ],
        ),
        (
            "the own tool gives no answer",
            ((LONELY_JOB, 6), (PLAN_OK, 0)),
            (("", 101), (PLAN_OK, 0)),
            Exit::NotMeasured,
            vec![String::new(), again.into()],
        ),
    ];
    for (name, main, own, exit, want) in cases {
        let dir = Scratch::new();
        let m = tool(&dir.path("main"), "main-tool", main.0, main.1);
        let o = tool(&dir.path("own"), "own-tool", own.0, own.1);
        let rep = look_with(&dir.work(), Ok(m.program().to_path_buf()), o.program());
        assert_eq!(rep.exit, exit, "{name}: {}", rep.text);
        let got: Vec<&str> = rep.text.lines().collect();
        if name == "the own tool gives no answer" {
            assert!(
                got[0].starts_with(not_known) && got[0].contains("line 1791") && got[0].contains("whether this branch's own tool does too"),
                "{name}: {got:?}"
            );
            assert_eq!(got[1..], want[1..], "{name}");
        } else {
            assert_eq!(got, want, "{name}");
        }
        assert!(
            got.iter().all(|l| l.chars().count() <= 600),
            "{name}: the table shows it whole: {got:?}"
        );
    }
}

/// Main's tool gets both questions, about the pushed range, and never `gates check`; the own one is asked only after a refusal, the same.
#[test]
fn main_is_asked_two_questions_and_the_own_tool_only_after_a_refusal() {
    let model = ["--json", "check", "unresolved", "--range", "abc..HEAD"];
    let plan = ["--json", "check", "--pre-push", "--base", "abc", "--set", "land", "--dry-run"];
    for (answer, own_calls) in [(PLAN_OK, vec![]), (ACTIVE_KEY, vec![plan.to_vec()])] {
        let dir = Scratch::new();
        let m = tool(&dir.path("main"), "main-tool", (MODEL_OK, 0), (answer, 0));
        let o = tool(&dir.path("own"), "own-tool", (MODEL_OK, 0), (PLAN_OK, 0));
        look_with(&dir.work(), Ok(m.program().to_path_buf()), o.program());
        let mut asked = m.calls().unwrap();
        asked.sort();
        assert_eq!(asked, [plan.to_vec(), model.to_vec()]);
        assert_eq!(o.calls().unwrap(), own_calls);
    }
}

/// Main's tool that isn't there: the text of `tool_cache::of_main` names the next step, and nothing is started.
#[test]
fn a_missing_tool_is_not_known_with_the_step_that_builds_it() {
    let dir = Scratch::new();
    let own = tool(&dir.path("own"), "own-tool", (MODEL_OK, 0), (PLAN_OK, 0));
    let why = "main's tool 1559 is not built here (/x/bin/1559 has no paddock-dev binary): run `./dev self hash` once in a checkout of origin/main, which builds it, then run this again";
    let rep = look_with(&dir.work(), Err(why.into()), own.program());
    assert_eq!(rep.exit, Exit::NotMeasured);
    assert_eq!(
        rep.text,
        format!("::warning::main-reads: not known whether main's tool can read this branch: {why}")
    );
    assert!(own.calls().unwrap().is_empty());
    // A path where no program is: it could not be started.
    let rep = look_with(&dir.work(), Ok(dir.path("gone")), own.program());
    assert_eq!(rep.exit, Exit::NotMeasured, "{}", rep.text);
    assert!(rep.text.contains("it could not be started"), "{}", rep.text);
}

/// The ends that a stand-in can't show, and JSON of a form that nobody knows: never "it reads it".
#[test]
fn an_answer_that_is_not_whole_or_of_an_unknown_form_is_not_known() {
    let ran = |code: Option<i32>, stdout: Result<&str, &str>| {
        Ok(Ran {
            success: code == Some(0),
            code,
            how: code.map_or("signal 9".into(), |c| format!("exit {c}")),
            gave_up: false,
            stdout: stdout.map(String::from).map_err(String::from),
            stderr: String::new(),
        })
    };
    let q = Question::Plan;
    assert_eq!(q.read(&ran(Some(0), Ok(PLAN_OK))), Said::Reads, "the control");
    let row = |r: &str| format!(r#"{{"ok":true,"gates":[{r}]}}"#);
    for (name, given) in [
        ("ended by a signal, with a whole answer", ran(None, Ok(PLAN_OK))),
        ("ended by a signal, with a whole refusal", ran(None, Ok(GRAPH_KEY_PLAN))),
        ("more output than is kept", ran(Some(0), Err("it was cut"))),
        ("ok with a bad exit code", ran(Some(5), Ok(PLAN_OK))),
        ("an error with exit 0", ran(Some(0), Ok(GRAPH_KEY_PLAN))),
        ("an error without its text", ran(Some(1), Ok(r#"{"ok":false,"kind":"failure"}"#))),
        ("no rows", ran(Some(0), Ok(r#"{"ok":true}"#))),
        ("a row without an action", ran(Some(0), Ok(&row(r#"{"id":"x"}"#)))),
        (
            "an action that nobody knows",
            ran(Some(0), Ok(&row(r#"{"id":"x","action":"later"}"#))),
        ),
        ("no JSON", ran(Some(0), Ok("fine"))),
    ] {
        assert!(matches!(q.read(&given), Said::NotKnown(_)), "{name}: {:?}", q.read(&given));
    }
    assert!(matches!(
        Question::Model.read(&ran(Some(0), Ok(r#"{"ok":true}"#))),
        Said::NotKnown(_)
    ));
}

/// A refusal of the whole question by the own tool stands for every row; a row that it refuses doesn't stand for "no plan at all".
#[test]
fn an_own_refusal_covers_what_it_is_about_and_no_more() {
    let r = |row: Option<&str>| Refusal {
        row: row.map(String::from),
        why: row.unwrap_or("all").into(),
    };
    let all = |v: Vec<Refusal>| Said::Refuses(v);
    let both = |w: &str| Found::Both(vec![w.into()]);
    let only = |w: &str| Found::OnlyMain(vec![w.into()]);
    for (main, own, want) in [
        (r(Some("a")), r(None), both("a")),
        (r(Some("a")), r(Some("a")), both("a")),
        (r(Some("a")), r(Some("b")), only("a")),
        (r(None), r(Some("a")), only("all")),
        (r(None), r(None), both("all")),
    ] {
        assert_eq!(settle(all(vec![main.clone()]), || all(vec![own.clone()])), want, "{main:?} {own:?}");
    }
}

#[test]
fn a_range_of_another_form_is_refused_and_a_long_cause_is_cut() {
    let dir = Scratch::new();
    for range in ["abc", "..HEAD", "abc..", "abc...HEAD"] {
        let e = look(&dir.work(), range, None, &Err("x".into()), &Err("x".into()), &HashMap::new()).unwrap_err();
        assert_eq!(e.exit, Exit::Usage, "{range}");
    }
    let long = shown(&["é".repeat(5000)]);
    assert_eq!(long.chars().count(), CAUSE_MOST + 3);
}
