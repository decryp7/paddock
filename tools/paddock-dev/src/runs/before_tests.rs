use super::super::report_file::RanJob;
use super::*;

const LINUX: &str = "ubuntu-latest";

fn asked(test: &'static str, job: &'static str, on: &'static str) -> Asked {
    Asked {
        test: test.into(),
        job: job.into(),
        labels: vec![on.into()],
    }
}

fn job(name: &'static str, on: &'static str, blind: &[&'static str]) -> RanJob {
    RanJob {
        name: name.into(),
        labels: vec![on.into()],
        blind: blind.iter().map(|t| Shown::from(*t)).collect(),
        maybe_more: false,
    }
}

fn run(run: u64, jobs: Vec<RanJob>) -> Earlier {
    let ran = Ran { jobs, every_log: true };
    Earlier { run, ran: Ok(Some(ran)) }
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
    let say = |test: &Asked, seen: Vec<Earlier>| match of(test, &Ok(seen)) {
        Ok(Before::Also(run)) => format!("also {run}"),
        Ok(Before::NotNamed(run)) => format!("not {run}"),
        Err(why) => why,
    };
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
    // One that does not have the job, no page, or a file that can't be read tells nothing: the next one does.
    assert_eq!(say(a, vec![docs(10), bare(9), torn(8), last()]), "also 7");
    for (seen, why) in [
        (vec![], "no earlier run that it can be compared with has passed"),
        (vec![bare(9), bare(8)], "no earlier run has a page yet"),
        (vec![bare(9), torn(8)], "the page of run 8 can't be read: it is no JSON"),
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
    for seen in [change(|r| r.every_log = false), change(|r| r.jobs[1].maybe_more = true)] {
        assert_eq!((say(&d, seen.clone()), say(a, seen)), (unknown.into(), "also 7".into()));
    }
    assert_eq!(say(&d, change(|r| r.jobs[2].maybe_more = true)), "not 7", "that is another job");
    assert_eq!(
        of(a, &Err("HTTP 502".into())),
        Err("the earlier runs can't be read: HTTP 502".into())
    );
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
