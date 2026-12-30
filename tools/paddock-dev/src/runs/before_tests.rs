use super::super::report_file::RanJob;
use super::*;

const LINUX: &str = "ubuntu-latest";

fn asked(test: &'static str, job: &'static str, on: &'static str) -> Asked {
    Asked {
        test: test.into(),
        job: job.into(),
        labels: vec![on.into()],
        why: "no gauge on box 1".into(),
        places: Places { looked: 0, blind: 1 },
        unread: false,
    }
}

fn job(name: &'static str, on: &'static str, blind: &[&'static str]) -> RanJob {
    RanJob {
        name: name.into(),
        labels: vec![on.into()],
        blind: blind
            .iter()
            .map(|t| RanBlind {
                test: (*t).into(),
                why: "no gauge on box 2".into(),
                places: Places { looked: 0, blind: 1 },
            })
            .collect(),
        maybe_more: false,
    }
}

fn run(run: u64, jobs: Vec<RanJob>) -> Earlier {
    let ran = Ran { jobs, every_log: true };
    Earlier { run, ran: Ok(Some(ran)) }
}

fn say(test: &Asked, seen: Vec<Earlier>) -> String {
    match of(test, &Ok(seen)) {
        Ok(Before::Also(run)) => format!("also {run}"),
        Ok(Before::NotNamed(run)) => format!("not {run}"),
        Ok(Before::Better((run, p))) => format!("better {run}: {} and {}", p.looked, p.blind),
        Ok(Before::OtherReason((run, why))) => format!("other {run}: {}", why.as_str()),
        Err(why) => why,
    }
}

/// The three tests that never can on our machines, and what else may be there.
#[test]
fn only_what_the_newest_run_that_tells_does_not_name_is_new() {
    let parts = || {
        vec![
            job("crate (ubuntu-latest, 1/3)", LINUX, &["a", "b"]),
            job("crate (ubuntu-latest, 2/3)", LINUX, &[]),
            job("tool (macos-latest)", "macos-latest", &["c"]),
        ]
    };
    let usual = [
        asked("a", "crate (ubuntu-latest, 1/3)", LINUX),
        asked("b", "crate (ubuntu-latest, 1/3)", LINUX),
        asked("c", "tool (macos-latest)", "macos-latest"),
    ];
    let last = || run(7, parts());
    for test in &usual {
        assert_eq!(say(test, vec![last()]), "also 7", "the same three: {test:?}");
    }
    // It moved: to another part, to a job without parts, to another job of the system.
    for to in ["crate (ubuntu-latest, 3/3)", "crate (ubuntu-latest)", "tool (ubuntu-latest)"] {
        assert_eq!(say(&asked("a", to, LINUX), vec![last()]), "also 7", "{to}");
    }
    let windows = || job("crate (windows-latest)", "windows-latest", &[]);
    let there = run(7, parts().into_iter().chain([windows()]).collect());
    for (what, test) in [
        ("one more, or another one", asked("d", "crate (ubuntu-latest, 2/3)", LINUX)),
        ("a new name of the test", asked("a2", "crate (ubuntu-latest, 1/3)", LINUX)),
        ("another system", asked("a", "crate (windows-latest)", "windows-latest")),
    ] {
        assert_eq!(
            say(
                &test,
                vec![there.clone(), run(6, vec![job("crate (ubuntu-latest)", LINUX, &["d", "a2"])])]
            ),
            "not 7",
            "{what}"
        );
    }

    let a = &usual[0];
    let torn = |run| Earlier {
        run,
        ran: Err("it is no JSON".into()),
    };
    let bare = |run| Earlier { run, ran: Ok(None) };
    let docs = |of| run(of, vec![job("conformance", LINUX, &[])]);
    // One without the job and one without a page tell nothing: the next one does. A page that can't be read may be the one that knows better.
    assert_eq!(say(a, vec![docs(10), bare(9), last()]), "also 7");
    assert_eq!(
        say(a, vec![bare(9), torn(8), last()]),
        "the page of run 8 can't be read: it is no JSON"
    );
    assert_eq!(say(a, vec![last(), torn(6)]), "also 7");
    for (seen, why) in [
        (vec![], "no earlier run that it can be compared with has passed"),
        (vec![bare(9), bare(8)], "no earlier run has a page yet"),
        (vec![docs(10), bare(9)], "its job did not run in the last run with a page"),
        (vec![docs(10), docs(9)], "its job did not run in the last 2 runs with a page"),
    ] {
        assert_eq!(say(a, seen), why);
    }
    // Two jobs whose machines are not known are not on the same system.
    let mut unlabelled = (asked("c", "crate", ""), job("tool", "", &["c"]));
    (unlabelled.0.labels, unlabelled.1.labels) = (Vec::new(), Vec::new());
    let of_it = say(&unlabelled.0, vec![run(7, vec![unlabelled.1, job("crate", LINUX, &[])])]);
    assert_eq!(of_it, "not 7");
    // A run that does not know everything of its own tests says nothing of one that it does not name.
    let unknown = "run 7 does not know of all its tests whether they could";
    let d = asked("d", "crate (ubuntu-latest, 1/3)", LINUX);
    let change = |change: fn(&mut Ran)| {
        let mut e = last();
        if let Ok(Some(ran)) = &mut e.ran {
            change(ran);
        }
        vec![e]
    };
    let more = change(|r| r.jobs[1].maybe_more = true);
    assert_eq!((say(&d, more.clone()), say(a, more)), (unknown.into(), "also 7".into()));
    let unread = change(|r| r.every_log = false);
    let lost = "run 7 could not read all its logs";
    assert_eq!(
        (say(&d, unread.clone()), say(a, unread)),
        (unknown.into(), lost.into()),
        "it may have looked there"
    );
    assert_eq!(say(&d, change(|r| r.jobs[2].maybe_more = true)), "not 7", "that is another job");
    assert_eq!(
        of(a, &Err("HTTP 502".into())),
        Err("the earlier runs can't be read: HTTP 502".into())
    );
}

/// The guard of a step's programs can't be tested as root, so a second step does it as a user. Only there it looks.
#[test]
fn a_test_that_looks_in_fewer_places_than_before_is_new_although_it_was_blind_in_one() {
    let mut last = run(7, vec![job("crate (ubuntu-latest)", LINUX, &["a"]), job("lint", LINUX, &[])]);
    let mut there = |looked, blind| {
        let Ok(Some(ran)) = &mut last.ran else { panic!() };
        ran.jobs[0].blind[0].places = Places { looked, blind };
        let one = ran.jobs[0].blind[0].clone();
        ran.jobs[0].blind = vec![one; blind];
        vec![last.clone()]
    };
    let now = |looked, blind| Asked {
        places: Places { looked, blind },
        ..asked("a", "crate (ubuntu-latest)", LINUX)
    };
    // (looked, blind) before and now
    for (before, after, want) in [
        ((1, 1), (1, 1), "also 7"),
        ((1, 1), (0, 2), "better 7: 1 and 1"),
        ((1, 1), (0, 1), "better 7: 1 and 1"),
        ((1, 1), (1, 2), "better 7: 1 and 1"),
        ((0, 2), (0, 1), "also 7"),
        ((0, 2), (1, 1), "also 7"),
        ((0, 1), (2, 1), "also 7"),
    ] {
        assert_eq!(say(&now(after.0, after.1), there(before.0, before.1)), want, "{before:?} {after:?}");
    }
    // The place where it looked may be in the log that this run lost.
    let unread = |looked, blind| Asked {
        unread: true,
        ..now(looked, blind)
    };
    let why = "it looked in more places in run 7, and a log of this run is missing";
    assert_eq!(say(&unread(0, 1), there(1, 1)), why);
    assert_eq!(say(&unread(1, 1), there(1, 1)), "also 7");
}

#[test]
fn another_reason_is_new_and_another_number_in_it_is_not() {
    let last = || vec![run(7, vec![job("crate", LINUX, &["a"])])];
    let mut test = asked("a", "crate", LINUX);
    assert_eq!(say(&test, last()), "also 7", "control: box 1 and box 2");
    test.why = "the folder could not be made".into();
    assert_eq!(say(&test, last()), "other 7: no gauge on box 2");
}

#[test]
fn the_parts_of_a_job_are_one_job() {
    for (name, want) in [
        ("crate (ubuntu-latest, 1/3)", "crate (ubuntu-latest)"),
        ("crate (ubuntu-latest)", "crate (ubuntu-latest)"),
        ("tests (12/30)", "tests"),
        ("reference apps (shard 1/2)", "reference apps"),
        ("a / b (x, 2/3, y)", "a / b (x, y)"),
        ("lint (a/b, 1/x, /)", "lint (a/b, 1/x, /)"),
        ("plan", "plan"),
        (")", ")"),
    ] {
        assert_eq!(whole(name), want, "{name}");
    }
}

/// Which earlier green runs of the same file are the measure, by what started the run and on which ref.
#[test]
fn a_run_has_the_measure_of_its_kind_and_never_a_run_of_a_branch() {
    let run = |file: &str, on: &str, event: &str, title: &str| RunInfo {
        id: 1,
        path: format!("{file}@refs/{on}"),
        event: event.into(),
        status: "completed".into(),
        conclusion: "success".into(),
        head_sha: "a".repeat(40),
        head_branch: String::new(),
        created_at: String::new(),
        completed_at: String::new(),
        run_attempt: 1,
        title: title.into(),
    };
    const LANDING: &str = "ci [dispatch 0123456789abcdef.full.landing]";
    let earlier = |file: &str| {
        [
            ("landing", run(file, "heads/feat/x", "workflow_dispatch", LANDING)),
            ("push to main", run(file, "heads/main", "push", "a commit")),
            ("by hand on main", run(file, "heads/main", "workflow_dispatch", "a commit")),
            ("scheduled", run(file, "heads/main", "schedule", "a commit")),
            ("branch", run(file, "heads/feat/x", "push", "a commit")),
            ("trial", run(file, "heads/trial/feat/x", "workflow_dispatch", "a commit")),
            ("tag", run(file, "tags/v1", "push", "a commit")),
        ]
    };
    let of_main = ["push to main", "by hand on main", "scheduled"];
    for (file, own, want) in [
        ("ci.yml", "landing", vec!["landing"]),
        ("ci.yml", "trial", vec!["landing"]),
        ("ci.yml", "push to main", vec!["landing"]),
        ("nightly.yml", "scheduled", vec!["scheduled"]),
        ("debrief.yml", "scheduled", vec!["scheduled"]),
        ("debrief.yml", "push to main", of_main.to_vec()),
        ("debrief.yml", "branch", of_main.to_vec()),
        ("debrief.yml", "tag", of_main.to_vec()),
    ] {
        let all = earlier(file);
        let own_run = &all.iter().find(|(name, _)| *name == own).unwrap().1;
        let found: Vec<&str> = all.iter().filter(|(_, r)| measures(own_run, r)).map(|(name, _)| *name).collect();
        assert_eq!(found, want, "{file} {own}");
    }
}
