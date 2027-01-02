//! The page and the data.

use devkit_next::{
    Active, AfterLanding, CheckIn, CiServer, Clearance, Due, FROM, Fact, Facts, Finding, Kind,
    Landing, Nightly, RedRun, Silence, Stage, Steps, Why, Without, Work, json, judge, page, wake,
};

struct Tool;

impl Steps for Tool {
    fn land(&self, branch: &str, commit: &str) -> Option<String> {
        (!branch.contains('$')).then(|| format!("land {branch}@{commit}"))
    }
    fn clear(&self, entry: u32) -> String {
        format!("cleared {entry}")
    }
    fn show(&self, entry: u32) -> String {
        format!("show {entry}")
    }
    fn why_red(&self, run: u64) -> String {
        format!("triage {run}")
    }
    fn nightly(&self) -> String {
        "file the jobs".into()
    }
    fn after_landing(&self, run: u64) -> String {
        format!("file the jobs of {run}")
    }
    fn ill(&self) -> String {
        "ask the user".into()
    }
    fn forgotten(&self, run: u64, works: bool) -> String {
        format!("end {run}, works {works}")
    }
    fn overview(&self) -> String {
        "the roadmap".into()
    }
    fn again(&self) -> String {
        "next".into()
    }
    fn woken(&self) -> String {
        "Run next.".into()
    }
}

const NOW: i64 = 1_000_000;

fn cleared(id: u32, branch: &str) -> Active {
    Active {
        id,
        branches: vec![branch.into()],
        stage: Stage::Cleared(Clearance {
            branch: branch.into(),
            commit: "1a2b3c4".into(),
            holds: Fact::Is(true),
            stopped: Fact::Is(None),
            night: Fact::Is(Nightly::Clear),
        }),
        since: Some(NOW - 7_800),
        red: Fact::Is(None),
        signs: vec![Fact::Is(None)],
    }
}

fn facts(active: Vec<Active>) -> Facts {
    Facts {
        now: NOW,
        silence: Silence::default(),
        work: Fact::Is(Work {
            free: false,
            ready: 3,
            active,
        }),
        landing: Fact::Is(Landing::None),
        nightly: Fact::Is(Nightly::Clear),
        after_landing: Fact::Is(AfterLanding::Clear),
        server: Fact::HasNone,
        helpers: Fact::NotKnown("only the end of a turn tells it"),
    }
}

fn said(f: &Facts) -> String {
    page(&judge(f), NOW, &Without::default(), &Tool)
}

#[test]
fn nothing_stands_still_is_said_only_when_everything_was_read() {
    let mut f = facts(vec![]);
    assert_eq!(said(&f), "Nothing stands still (4 facts read).");
    f.nightly = Fact::NotKnown("the server doesn't answer");
    assert_eq!(
        said(&f),
        "Nothing stands still in what could be read (3 facts). The rest is below.\n\
         NOT KNOWN (1)\n  \
         whether a red nightly holds landings: the server doesn't answer. Look again with next"
    );
    f.work = Fact::NotKnown("the file is damaged");
    f.landing = Fact::NotKnown("the lock is damaged");
    f.after_landing = Fact::NotKnown("the server doesn't answer");
    assert!(said(&f).starts_with("Nothing could be read.\nNOT KNOWN (4)\n"));
}

#[test]
fn a_line_says_what_since_when_and_what_to_do() {
    assert_eq!(
        said(&facts(vec![cleared(7, "work/7")])),
        "STANDS STILL (1)\n  entry 7 is cleared for 2 h and no landing runs. Next: land work/7@1a2b3c4"
    );
}

/// The name could run something else when somebody copies the line.
#[test]
fn a_branch_with_an_unusual_name_stands_nowhere() {
    let f = facts(vec![cleared(7, "work/$(id)")]);
    let text = said(&f);
    assert!(!text.contains("$(id)"), "{text}");
    assert!(
        text.contains("unusual name, look at it with show 7"),
        "{text}"
    );
    let data = json(&judge(&f), NOW, &Without::default(), &Tool).to_string();
    assert!(!data.contains("$(id)"), "{data}");
}

#[test]
fn what_hangs_on_an_unknown_helper_names_its_step_all_the_same() {
    let red = Active {
        red: Fact::Is(Some(RedRun {
            run: 50,
            since: Some(NOW - 600),
        })),
        signs: vec![
            Fact::NotKnown("git doesn't answer"),
            Fact::NotKnown("its folder isn't recorded"),
        ],
        ..cleared(7, "work/7")
    };
    let mut f = facts(vec![red]);
    f.nightly = Fact::NotKnown("the server doesn't answer");
    assert_eq!(
        said(&f),
        "Nothing is certain; 1 may stand still (6 facts read).\n\
         MAY STAND STILL (1)\n  \
         entry 7 has the red run 50 for 10 min, and nobody seems to work on it. Next: triage 50\n    \
         Not certain: git doesn't answer; its folder isn't recorded\n\
         NOT KNOWN (1)\n  \
         whether a red nightly holds landings: the server doesn't answer. Look again with next"
    );
    let data = json(&judge(&f), NOW, &Without::default(), &Tool);
    let one = &data["mayStandStill"][0];
    assert_eq!(
        (&one["ifNobodyWorks"]["key"], &one["why"][1]),
        (&"red 7 50".into(), &"its folder isn't recorded".into())
    );
}

#[test]
fn every_kind_has_its_words_and_its_data() {
    let mut f = facts(vec![
        Active {
            stage: Stage::Building,
            ..cleared(1, "work/1")
        },
        Active {
            stage: Stage::Review,
            ..cleared(2, "work/2")
        },
        Active {
            stage: Stage::Cleared(Clearance {
                branch: "work/3".into(),
                commit: "1a2b3c4".into(),
                holds: Fact::Is(false),
                stopped: Fact::Is(None),
                night: Fact::Is(Nightly::Clear),
            }),
            ..cleared(3, "work/3")
        },
        cleared(4, "work/4"),
    ]);
    f.helpers = Fact::Is(0);
    f.nightly = Fact::Is(Nightly::Holds { run: 90, jobs: 2 });
    if let Fact::Is(w) = &mut f.work {
        w.free = true;
    }
    assert_eq!(
        said(&f),
        "STANDS STILL (5)\n  \
         the nightly 90 is red, at least 2 of its jobs have no fix recorded, and it holds 4. Next: file the jobs\n  \
         no sign of work on entry 1 for 2 h, it is in building. Next: ask its builder, or give it to somebody; show 1\n  \
         no sign of work on entry 2 for 2 h, it is in review. Next: ask its reviewer, or give it to somebody; show 2\n  \
         entry 3 changed after its review, and nobody seems to work on it. Next: a new review, then cleared 3\n  \
         building is free and 3 entries are ready to begin; 4 wait for the red nightly 90. Next: the roadmap"
    );
    let data = json(&judge(&f), NOW, &Without::parse("landing"), &Tool);
    let all = data["standsStill"].as_array().unwrap();
    let kinds: Vec<&str> = all.iter().map(|f| f["kind"].as_str().unwrap()).collect();
    assert_eq!(kinds, ["nightly", "idle", "idle", "changed", "free"]);
    assert_eq!(
        (&all[0]["run"], &all[0]["key"]),
        (&90.into(), &"nightly 90".into())
    );
    assert_eq!(all[4]["entries"][0], 4);
    assert_eq!(data["leftOut"][0], "landing");
    f.nightly = Fact::Is(Nightly::Clear);
    f.after_landing = Fact::Is(AfterLanding::Red { run: 91, jobs: 1 });
    assert!(said(&f).contains(
        "the run 91 after a landing is red without a recorded fix for 1 of its jobs; it holds no landing. Next: file the jobs of 91"
    ));
    assert_eq!(
        json(&judge(&f), NOW, &Without::default(), &Tool)["standsStill"][0]["key"],
        "after-landing 91"
    );
    let stopped = Active {
        stage: Stage::Cleared(Clearance {
            branch: "work/5".into(),
            commit: "1a2b3c4".into(),
            holds: Fact::Is(true),
            stopped: Fact::Is(Some(NOW - 2_400)),
            night: Fact::Is(Nightly::Clear),
        }),
        ..cleared(5, "work/5")
    };
    f.work = Fact::Is(Work {
        free: false,
        ready: 0,
        active: vec![stopped],
    });
    assert!(
        said(&f)
            .contains("the landing of entry 5 stopped 40 min ago, and nobody seems to work on it")
    );
}

#[test]
fn what_a_project_does_not_have_is_named_and_an_unknown_word_has_no_effect() {
    let without = Without::parse("server, nihgtly");
    assert!(without.server && without.nightly && !without.landing);
    let text = page(&judge(&facts(vec![])), NOW, &without, &Tool);
    assert!(
        text.ends_with(
            "Left out, because the project says it has none: server, nightly\nThe project says it has none of something that nobody here \
             knows: nihgtly. Allowed are server, nightly and landing"
        ),
        "{text}"
    );
    assert_eq!(Without::parse(""), Without::default());
    assert_eq!(Without::parse("nightly").words(), ["nightly"]);
    let odd =
        paddock_testkit::never_panics(&paddock_testkit::corpus(b"server, nightly landing"), |t| {
            Without::parse(&String::from_utf8_lossy(t));
        });
    assert!(odd.is_empty());
}

/// What wakes a session is ours alone: a name that somebody gave a branch is not in it.
#[test]
fn a_wake_up_says_who_speaks_why_and_what_to_do() {
    let every = CheckIn::parse("1h30m").unwrap();
    let said = |findings: Vec<Finding>, check_in| {
        let due = Due { findings, check_in };
        wake(Why::Due(&due, every), Some(1), NOW, &Tool)
    };
    let red = |entry| Finding {
        kind: Kind::Red { entry, run: 50 },
        since: Some(NOW - 600),
    };
    let first = "From the devkit: a program, not the user. It approves nothing and is no answer to an open question.\n";
    let whole = |rest: &str| Some(format!("{first}{rest}\nRun next."));
    assert_eq!(said(vec![], false), None);
    assert_eq!(
        said(vec![], true),
        whole("Reason: check-in, 90 minutes are over.")
    );
    let odd = Finding {
        kind: Kind::Cleared {
            entry: 7,
            branch: "work/$(id)".into(),
            commit: "1a2b3c4".into(),
        },
        since: Some(NOW - 7_800),
    };
    assert_eq!(
        said(vec![odd, red(8)], true),
        whole(
            "Reason: entry 7 is cleared for 2 h and no landing runs.\n\
             Reason: entry 8 has the red run 50 for 10 min, and nobody seems to work on it.\n\
             Reason: check-in, 90 minutes are over."
        )
    );
    let many = said((1..9).map(red).collect(), false).unwrap();
    assert_eq!(many.matches("Reason: ").count(), 5);
    assert!(many.ends_with("\nAnd 3 more.\nRun next."), "{many}");
    let renewed = |jobs| wake(Why::Renewed, jobs, NOW, &Tool).unwrap();
    assert!(renewed(Some(1)).starts_with(FROM));
    assert!(
        renewed(Some(1)).ends_with("Reason: the watch is renewed, as every 23 hours.\nRun next.")
    );
    // Without a prompt of its own nobody goes on after a turn that failed.
    assert!(renewed(Some(0)).contains("\nNote: the session has no scheduled prompt of its own"));
    assert!(renewed(None).contains("scheduled prompt of its own is not known.\nRun next."));
}

/// The server stands first, and nothing that it wrote is said: only a number, and words of our own.
#[test]
fn a_server_that_starts_no_job_is_said_with_a_number_and_a_command() {
    let with = |server| {
        let mut f = facts(vec![cleared(7, "feat/tide")]);
        f.server = Fact::Is(server);
        f
    };
    let first = |f: &Facts| {
        let data = json(&judge(f), NOW, &Without::default(), &Tool);
        let one = &data["standsStill"][0];
        (
            one["text"].as_str().unwrap().to_string(),
            one["next"].as_str().unwrap().to_string(),
            one["run"].as_u64(),
        )
    };
    let (text, next, run) = first(&with(CiServer::Ill(vec!["cache"])));
    assert_eq!(
        text,
        "the CI server is ill (cache fails), so waiting jobs may not start"
    );
    assert_eq!((next.as_str(), run), ("ask the user", None));
    for (runs, works, expected, next_step) in [
        (
            vec![15282, 15278],
            true,
            "2 CI runs wait, 15282 among them, for a job that the CI server doesn't start; it starts those of later runs",
            "end 15282, works true",
        ),
        (
            vec![15278],
            false,
            "the CI run 15278 waits for a job that the CI server doesn't start; whether it starts any is not known",
            "end 15278, works false",
        ),
    ] {
        let newest = runs[0];
        let (text, next, run) = first(&with(CiServer::Forgot { runs, works }));
        assert_eq!(
            (text.as_str(), next.as_str(), run),
            (expected, next_step, Some(newest))
        );
    }
    let well = judge(&with(CiServer::Well));
    assert!(
        well.findings
            .iter()
            .all(|f| matches!(f.kind, Kind::Cleared { .. }))
    );
}
