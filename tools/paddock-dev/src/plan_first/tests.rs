use super::*;
use crate::plan_since::{FailedTest, Leg};
use serde_json::json;

fn red(job: &str, os: &str, part: Option<&str>, app: Option<&str>, scope: Scope) -> Rerun {
    Rerun {
        id: 1,
        name: format!("{job} ({os})"),
        key: Some(job.into()),
        leg: Leg {
            os: Some(os.into()),
            app: app.map(String::from),
            part_label: part.map(String::from),
            ..Leg::default()
        },
        scope,
        vitest: Vec::new(),
    }
}

fn tests(filter: &str) -> Scope {
    Scope::Tests {
        filter: filter.into(),
        tests: vec![FailedTest {
            binary: "b".into(),
            test: "t".into(),
        }],
    }
}

fn plan(reruns: Vec<Rerun>, everything: Option<&str>) -> SincePlan {
    SincePlan {
        run: 41,
        workflow: "ci.yml".into(),
        head: String::new(),
        reruns,
        not_rerun: 0,
        everything: everything.map(String::from),
        full_ran: false,
        expected: Default::default(),
    }
}

fn outputs() -> Vec<(String, String)> {
    let split = |job: &str| {
        json!([
            {"os": "ubuntu-latest", "part_label": ", 1/2", "filter": ""},
            {"os": "ubuntu-latest", "part_label": ", 2/2", "filter": ""},
            {"os": "windows-latest", "filter": job},
        ])
        .to_string()
    };
    vec![
        ("crate_legs".into(), split("crate")),
        ("paddock_dev_legs".into(), split("dev")),
        (
            "apps".into(),
            json!([{"app": "dyno", "os": "ubuntu-latest"}, {"app": "spotter", "os": "ubuntu-latest"}]).to_string(),
        ),
        ("rerun_jobs".into(), String::new()),
    ]
}

/// The field `first` of each leg of `name`.
fn firsts(out: &[(String, String)], name: &str) -> Vec<String> {
    let text = &out.iter().find(|(n, _)| n == name).unwrap().1;
    let legs: Vec<Value> = serde_json::from_str(text).unwrap();
    legs.iter().map(|l| l[FIELD].as_str().unwrap_or("-").to_string()).collect()
}

#[test]
fn each_leg_gets_its_own_failed_tests_and_nothing_else_changes() {
    let mut out = outputs();
    let linux = "ubuntu-latest";
    let said = add(
        &mut out,
        &plan(
            vec![
                red("crate", linux, Some(", 2/2"), None, tests("A")),
                red("crate", "windows-latest", None, None, tests("W")),
                // Split another way than now: every part on that machine gets it.
                red("paddock-dev", linux, Some(", 1/3"), None, tests("D")),
                red("app", linux, None, Some("spotter"), tests("S")),
                // Not only tests failed, or the job is not in this run.
                red("app", linux, None, Some("dyno"), Scope::Job("step \"Clippy\" failed".into())),
                red("kit", linux, None, None, tests("K")),
            ],
            None,
        ),
    );
    assert_eq!(firsts(&out, "crate_legs"), ["-", "A", "W"]);
    assert_eq!(firsts(&out, "paddock_dev_legs"), ["D", "D", "-"]);
    assert_eq!(firsts(&out, "apps"), ["-", "S"]);
    assert!(
        said.iter().any(|l| l.contains("Clippy")) && said.iter().any(|l| l.contains("is no job of this run")),
        "{said:?}"
    );
    // Without the field the plan is what it was: a leg still runs everything.
    for ((name, had), (_, has)) in outputs().iter().zip(&out).filter(|((_, had), _)| !had.is_empty()) {
        let mut legs: Vec<Value> = serde_json::from_str(has).unwrap();
        for leg in &mut legs {
            leg.as_object_mut().unwrap().remove(FIELD);
        }
        assert_eq!(json!(legs), serde_json::from_str::<Value>(had).unwrap(), "{name}");
    }
}

#[test]
fn a_run_that_says_nothing_of_its_tests_puts_nothing_first() {
    let mut out = outputs();
    let said = add(
        &mut out,
        &plan(
            vec![red("crate", "windows-latest", None, None, tests("W"))],
            Some("the plan job failed"),
        ),
    );
    assert_eq!(out, outputs());
    assert!(
        said[0].starts_with("::warning::") && said[0].contains("the plan job failed"),
        "{said:?}"
    );
}

/// A list that no command line takes puts nothing first, and the plan says so; the leg runs everything as always.
#[test]
fn a_list_that_is_too_long_for_a_command_puts_nothing_first() {
    let linux = |filter: String| red("crate", "ubuntu-latest", Some(", 1/2"), None, tests(&filter));
    let of = |lists: Vec<String>| {
        let mut out = outputs();
        let said = add(&mut out, &plan(lists.into_iter().map(linux).collect(), None));
        (firsts(&out, "crate_legs")[0].len(), said)
    };
    assert_eq!(of(vec!["x".repeat(MAX_FILTER)]).0, MAX_FILTER);
    let (left, said) = of(vec!["x".repeat(MAX_FILTER + 1)]);
    assert_eq!(left, 1, "only the - of no list");
    assert!(
        said.iter().any(|l| l.starts_with("::warning::") && l.contains("24001 characters")),
        "{said:?}"
    );
    // Two jobs of the run give to one leg: what the first gave stays.
    assert_eq!(of(vec!["x".repeat(MAX_FILTER - 2), "y".into()]).0, MAX_FILTER - 2);
}
