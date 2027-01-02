// ci-runs-reader: looks for the links to runs in a page of invented facts; it asks no server
//! The page on invented facts: whole, with each source taken away, with hostile texts in every place, and with more than a list shows.

use super::*;
use crate::ci_runs::role::Role;
use crate::overview::facts::{Job, JobsNow, LandingCi};
use sha2::{Digest, Sha256};
use std::cell::RefCell;

/// 2026-03-02 09:00 in a zone 8 hours ahead of UTC.
const NOW: Micros = 1_772_413_200 * SECOND;
const MINUTE: Micros = 60 * SECOND;
const HOUR: Micros = 60 * MINUTE;
const DAY: Micros = 24 * HOUR;

/// Makes the texts of the facts. A hostile one gets signs that mean something in HTML and a number, by which it is found again.
#[derive(Default)]
struct Texts {
    hostile: bool,
    made: RefCell<Vec<String>>,
}

impl Texts {
    fn s(&self, text: &'static str) -> Shown {
        if !self.hostile {
            return text.into();
        }
        let mut made = self.made.borrow_mut();
        let text = format!("\"'></p><script>alert({})</script>&amp;", made.len());
        made.push(text.clone());
        Shown::from(&*text.leak())
    }
}

fn run(t: &Texts, id: u64, branch: &'static str, age: Micros, state: RunState) -> Run {
    Run {
        id,
        workflow: t.s("ci.yml"),
        place: if branch.is_empty() {
            Place::NotKnown("the test sets it".into())
        } else {
            Place::Branch(t.s(branch))
        },
        made: NOW - age,
        jobs: Ok(match state {
            RunState::Red | RunState::Unknown(_) => vec![ended(t, "rooms", 0, 1), ended(t, "roof", 1, 0)],
            _ => vec![ended(t, "roof", 1, 0)],
        }),
        state,
        part: Part::Full,
        role: Role::Other,
        scheduled: false,
        measurement: false,
        plain: Ok(()),
        complete: Err("it was not asked for".into()),
    }
}

/// A later run of the workflow and the branch of `r`.
fn later(r: &Run, id: u64, age: Micros, state: RunState, jobs: Vec<Job>) -> Run {
    Run {
        id,
        made: NOW - age,
        state,
        jobs: Ok(jobs),
        ..r.clone()
    }
}

fn ended(t: &Texts, name: &'static str, green: usize, red: usize) -> Job {
    // The jobs of several runs have one name, so a hostile one has no number.
    let hostile = || Shown::from(&*format!("<script>{name}</script>").leak());
    Job {
        name: if t.hostile { hostile() } else { name.into() },
        green,
        red,
    }
}

fn landing(t: &Texts, branch: &'static str, age: Micros, minutes: i64) -> Landing {
    let ci = LandingCi {
        run: 900,
        length: Ok(minutes * MINUTE + 54 * SECOND),
        jobs: Ok(12),
    };
    Landing {
        branch: t.s(branch),
        at: NOW - age,
        end: LandingEnd::Landed,
        whole: Ok((minutes + 6) * MINUTE),
        ci: Ok(Some(ci)),
    }
}

fn red_job(t: &Texts, name: &'static str, step: Known<Shown>, error: Known<Shown>, cause: Cause) -> RedJob {
    let seen_before = if step.is_ok() {
        Ok(t.s("SEEN BEFORE in 890 rooms"))
    } else {
        Err(t.s("the list of failed jobs is gone"))
    };
    RedJob {
        name: t.s(name),
        step,
        error,
        failed: vec![t.s("orders::total_is_rounded")],
        flaky: vec![t.s("room::two_guests_at_once")],
        tests_cut: Some(t.s("the log ends in the middle of a line")),
        seen_before,
        cause,
    }
}

fn entry(t: &Texts, id: u32, title: &'static str) -> Entry {
    Entry {
        id,
        title: t.s(title),
        hours: None,
        note: None,
        branches: vec![],
    }
}

/// Every part of the page has something to show, and most sources miss a value.
fn full(t: &Texts) -> Facts {
    let trial = |r: &mut Run, of| r.place = Place::Trial(t.s(of));
    let mut weekly = run(t, 916, "main", 3 * DAY, RunState::Red);
    (weekly.role, weekly.scheduled) = (Role::Main, true);
    let odd = run(t, 912, "fix/lamp", 4 * DAY, RunState::Unknown(t.s("exploded")));
    let mut half = run(t, 913, "feat/door", 2 * HOUR, RunState::Red);
    half.jobs = Ok(vec![ended(t, "rooms", 0, 1), ended(t, "stairs", 0, 1)]);
    let mut again = later(&half, 914, 80 * MINUTE, RunState::Green, vec![ended(t, "rooms", 1, 0)]);
    again.part = Part::Since(913);
    let mut measured = run(t, 905, "measure/heat", 5 * DAY, RunState::Red);
    measured.measurement = true;
    let mut installer = run(t, 904, "", 5 * DAY, RunState::Red);
    (installer.role, installer.place) = (Role::Rule54, Place::Tag(t.s("house-v1.2.0")));
    installer.jobs = Err(t.s("the list of its jobs is gone"));
    let some_tests = |id, age, of| {
        let mut r = later(&odd, id, age, RunState::Red, vec![ended(t, "one", 0, 1)]);
        (r.workflow, r.place, r.part) = ("run-test.yml".into(), Place::Branch(t.s(of)), Part::Some);
        r
    };
    let landed = some_tests(903, 6 * DAY, "fix/window");
    let mut tried = run(t, 901, "", 7 * DAY, RunState::Red);
    trial(&mut tried, "fix/roof");
    (tried.part, tried.plain) = (Part::Narrowed, Err("it tested only what its branch changed".into()));
    let mut by_hand = later(&odd, 902, 3 * DAY + HOUR, RunState::Green, vec![ended(t, "rooms", 1, 0)]);
    (by_hand.part, by_hand.plain) = (Part::Some, Err(t.s("its inputs are not in its title")));
    let mut roof = run(t, 919, "fix/roof", 21 * MINUTE, RunState::Green);
    roof.complete = Ok(true);
    roof.jobs = Ok(vec![ended(t, "rooms", 1, 0)]);
    let single = some_tests(897, 7 * DAY, "feat/key");
    let mut whole = later(&landed, 898, 7 * DAY, RunState::Red, vec![ended(t, "one", 0, 1)]);
    whole.place = roof.place.clone();
    let mut cancelled = run(t, 900, "", 7 * DAY, RunState::Cancelled);
    cancelled.place = Place::NotKnown(t.s("its title is empty"));
    let runs = vec![
        run(t, 920, "feat/lift", 5 * MINUTE, RunState::Going),
        roof,
        run(t, 918, "feat/lift", 70 * MINUTE, RunState::Red),
        again,
        half,
        run(t, 911, "feat/lift", DAY, RunState::Red),
        run(t, 910, "fix/roof", 2 * DAY, RunState::Red),
        weekly,
        by_hand,
        odd,
        measured,
        installer,
        landed,
        tried,
        cancelled,
        whole,
        single,
        run(t, 899, "feat/key", 7 * DAY, RunState::Skipped),
    ];
    let mut stopped = landing(t, "batch/one", DAY, 3);
    stopped.end = LandingEnd::NotLanded {
        word: t.s("stopped"),
        why: Ok((t.s("push-check"), t.s("the tool of main is not built here"))),
    };
    stopped.ci = Ok(None);
    let mut older = landing(t, "feat/wall", 2 * DAY, 27);
    older.whole = Err(t.s("its event file is gone"));
    let mut slow = landing(t, "feat/tap", 3 * DAY, 71);
    slow.ci = Err(t.s("the run is not on the server"));
    let going = JobsNow {
        all: 5,
        over: 3,
        red: vec![t.s("crates (linux)")],
        running: vec![
            (t.s("build (windows)"), Ok(NOW - 4 * MINUTE)),
            (t.s("lint"), Err(t.s("it has no start"))),
        ],
        waiting: vec![t.s("build (macos)")],
    };
    let mut lift = entry(t, 41, "The lift stops between two floors");
    lift.hours = Some(20.5);
    lift.note = Some(t.s("Building. The doors come next."));
    lift.branches = vec![
        EntryBranch {
            name: branch(&runs[0].place).unwrap().clone(),
            elsewhere: false,
            last: Ok(Some(NOW - 9 * MINUTE)),
        },
        EntryBranch {
            name: t.s("feat/shaft"),
            elsewhere: false,
            last: Err(t.s("git does not know it")),
        },
        EntryBranch {
            name: t.s("tools:feat/hammer"),
            elsewhere: true,
            last: Err("it is a branch of another repository".into()),
        },
    ];
    Facts {
        now: NOW,
        offset: 8 * 3600,
        server: Server {
            address: "https://ci.invalid/".into(),
            repo: t.s("example/house"),
        },
        fetched: Ok(NOW - 12 * MINUTE),
        lengths: runs
            .iter()
            .filter(|r| r.id != 916)
            .map(|r| (r.id, Ok(14 * MINUTE)))
            .chain([(912, Err(t.s("the server has no end of it")))])
            .collect(),
        going: Ok(vec![Going {
            id: 920,
            workflow: t.s("ci.yml"),
            place: Place::Branch(t.s("feat/lift")),
            jobs: Ok(going),
        }]),
        commands: Ok(Commands {
            running: vec![
                (t.s("overview"), Ok(t.s("cargo-test")), NOW - 40 * SECOND),
                (t.s("roof"), Err(t.s("not recorded")), NOW - 3 * HOUR),
            ],
            unread: vec![t.s("runs/old: permission denied")],
        }),
        landing: Ok(Some(LandingNow {
            id: t.s("land-7"),
            steps: vec![(t.s("ci"), t.s("fix/roof"), NOW - 6 * MINUTE)],
        })),
        landings: Ok(Landings {
            ended: vec![landing(t, "fix/window", HOUR, 10), stopped, older, slow],
            unread: vec![t.s("line 7 is cut off")],
        }),
        nightly: Ok(Some(Night {
            run: 915,
            made: Ok(NOW - 4 * HOUR),
            red: vec![(t.s("heating"), t.s("error[E0425]: cannot find value `x`"))],
            not_tested: vec![t.s("the cellar: its runner was away")],
        })),
        today: Ok(Today {
            ended: 8877,
            not_zero: 1167,
            hung: 1,
            no_end: 20,
            unread: vec![t.s("runs/new: it is no folder")],
        }),
        errors: [
            (
                918,
                Ok(Errors {
                    jobs: vec![
                        red_job(
                            t,
                            "rooms",
                            Ok(t.s("Coverage")),
                            Ok(t.s("command failed (exit 100)")),
                            Cause::NotKnown(t.s("the log is cut")),
                        ),
                        red_job(
                            t,
                            "roof",
                            Err(t.s("the server names none")),
                            Err(t.s("the log is gone")),
                            Cause::Machine(t.s("the disk was full")),
                        ),
                        red_job(t, "stairs", Ok(t.s("Tests")), Ok(t.s("a step is missing")), Cause::NoFaultFound),
                    ],
                    cancelled: 2,
                }),
            ),
            (
                913,
                Ok(Errors {
                    jobs: vec![],
                    cancelled: 0,
                }),
            ),
            (916, Err(t.s("the server answered 502"))),
        ]
        .into(),
        mentions: [
            (
                918,
                Mentions {
                    entries: vec![41],
                    notes: vec![t.s("plan-lift.md")],
                    commits: vec![(t.s("98ecb7f4f8"), t.s("fix(lift): stop at the floor"))],
                    unread: vec![t.s("notes/old: it is no text")],
                },
            ),
            (913, Mentions::default()),
        ]
        .into(),
        runs: Ok(runs),
        flaky: Ok(Some(Flaky {
            tests: vec![(t.s("room::two_guests_at_once"), 890)],
            unread: vec![t.s("line 3 has no run")],
        })),
        roadmap: Ok(Waiting {
            broken: Some(t.s("line 12 has no title")),
            for_you: vec![entry(t, 50, "Choose the colour of the door")],
            building: vec![lift],
            review: vec![entry(t, 42, "The roof is tight")],
            landing: vec![entry(t, 43, "The windows open")],
        }),
    }
}

/// Every source was read, and many values are not known.
fn gaps() -> Facts {
    let t = &Texts::default();
    let mut facts = full(t);
    for r in facts.runs.as_mut().unwrap().iter_mut().filter(|r| r.id != 920) {
        r.jobs = Err("the server answered 502 for the list of its jobs".into());
        r.plain = Err("its inputs are not in its title".into());
    }
    facts.errors.clear();
    facts.mentions.clear();
    facts.lengths.clear();
    facts.nightly = Ok(None);
    for l in &mut facts.landings.as_mut().unwrap().ended {
        l.whole = Err("its event file is gone".into());
        l.ci = Ok(Some(LandingCi {
            run: 900,
            length: Err("the server has no end of it".into()),
            jobs: Err("the server answered 502".into()),
        }));
    }
    facts.going.as_mut().unwrap()[0].jobs = Err("the server answered 502".into());
    facts
}

/// No source could be read.
fn unknown() -> Facts {
    Facts {
        now: NOW,
        offset: 8 * 3600,
        server: Server {
            address: "https://ci.invalid".into(),
            repo: "example/house".into(),
        },
        fetched: Err("git has no record of it".into()),
        runs: Err("the server did not answer in 30 s".into()),
        lengths: BTreeMap::new(),
        going: Err("the server did not answer in 30 s".into()),
        commands: Err("the list of processes could not be read".into()),
        landing: Err("the folder of the landings could not be read".into()),
        landings: Err("the record of the landings could not be read".into()),
        nightly: Err("the server did not answer in 30 s".into()),
        today: Err("the folder of the logs could not be read".into()),
        errors: BTreeMap::new(),
        mentions: BTreeMap::new(),
        flaky: Err("the note could not be read".into()),
        roadmap: Err("the files of the roadmap could not be read".into()),
    }
}

fn plain() -> Facts {
    full(&Texts::default())
}

/// The page as it is read: without its head, its tags and its signs for signs.
fn read_as(html: &str) -> String {
    let body = html.split_once("<body>").map_or(html, |(_, b)| b);
    let body = body.split_once("<script>").map_or(body, |(b, _)| b);
    let text: String = body.split('<').map(|p| p.split_once('>').map_or(p, |(_, t)| t)).collect();
    text.replace("&#39;", "'")
        .replace("&quot;", "\"")
        .replace("&lt;", "<")
        .replace("&gt;", ">")
        .replace("&amp;", "&")
}

/// The part of the page under the heading `title`.
fn part(html: &str, title: &str) -> String {
    let at = html.find(&format!("<h2>{title}")).unwrap_or_else(|| panic!("no part {title}"));
    html[at..].split_once("</section>").unwrap().0.to_string()
}

/// The files are also what a person looks at.
#[test]
fn the_page_with_everything_with_gaps_and_with_nothing() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/overview");
    for (name, facts) in [("full", plain()), ("gaps", gaps()), ("unknown", unknown())] {
        paddock_testkit::assert_golden(&folder.join(format!("{name}.html")), &page(&facts).html);
    }
}

/// One source after the other: its reason stands there, nothing of it, and all of the others as before.
#[test]
fn a_source_that_failed_leaves_its_reason_and_the_other_parts_whole() {
    type Take = fn(&mut Facts, Shown);
    // What only this source shows, and what would stand there had it been read and found empty.
    let sources: [(Take, &str, &str); 10] = [
        (|f, e| f.fetched = Err(e), "from: 2 Mar 08:48", "from: ."),
        (|f, e| f.runs = Err(e), "Red, but not in this list: ", "No red run is open"),
        (|f, e| f.going = Err(e), "3 of 5 over", "no run goes on"),
        (|f, e| f.commands = Err(e), "2 commands of ours run now", "0 commands of ours"),
        (|f, e| f.landing = Err(e), "land-7", "Landing: none"),
        (|f, e| f.landings = Err(e), "line 7 is cut off", "No landing is in what"),
        (|f, e| f.nightly = Err(e), "the cellar: its runner was away", "green run 915"),
        (|f, e| f.today = Err(e), "8,877 commands ended", "0 commands ended"),
        (|f, e| f.flaky = Err(e), "line 3 has no run", "there is no note"),
        (|f, e| f.roadmap = Err(e), "Choose the colour of the door", "For you (0)"),
    ];
    let whole = read_as(&page(&plain()).html);
    for (i, (take, shown, empty)) in sources.iter().enumerate() {
        assert!(whole.contains(shown), "{shown}: {whole}");
        let mut facts = plain();
        take(&mut facts, "it was taken away".into());
        let text = read_as(&page(&facts).html);
        assert!(text.contains("not known: it was taken away"), "{shown}: {text}");
        assert!(!text.contains(shown) && !text.contains(empty), "{shown}: {text}");
        for (j, (_, other, _)) in sources.iter().enumerate() {
            assert!(i == j || text.contains(other), "without {shown} there is no {other}");
        }
        assert!(text.contains("9 of 10 sources read, "), "{shown}: {text}");
        let named = not_read(&facts);
        assert!(
            !named.is_empty() && named.iter().all(|(_, why)| why.as_str() == "it was taken away"),
            "{named:?}"
        );
    }
}

/// Everything was read and there is nothing to show.
fn empty() -> Facts {
    Facts {
        fetched: Ok(NOW),
        runs: Ok(vec![]),
        going: Ok(vec![]),
        commands: Ok(Commands::default()),
        landing: Ok(None),
        landings: Ok(Landings::default()),
        nightly: Ok(Some(Night {
            run: 915,
            made: Ok(NOW),
            red: vec![],
            not_tested: vec![],
        })),
        today: Ok(Today::default()),
        flaky: Ok(None),
        roadmap: Ok(Waiting::default()),
        ..unknown()
    }
}

/// The head says "all" only when nothing on the page is missing, and its sum is what a reader counts below it.
#[test]
fn the_head_counts_every_value_that_is_not_known() {
    let mut no_night = empty();
    no_night.nightly = Ok(None);
    let mut no_runs = empty();
    no_runs.runs = Err("the server did not answer".into());
    let cases = [
        (empty(), "All 10 sources were read, and no value is missing.", 0),
        (no_night, "10 of 10 sources read, 1 value not known\n", 1),
        (no_runs, "9 of 10 sources read, 2 values not known Not read: the CI runs.", 2),
        (plain(), "10 of 10 sources read, 33 values not known\n", 33),
        (gaps(), "10 of 10 sources read, ", 0),
        (unknown(), "Nothing could be read 13 values not known.", 13),
    ];
    for (facts, said, sum) in cases {
        let page = page(&facts);
        let text = read_as(&page.html);
        assert!(text.contains(said), "{said}: {text}");
        let (_, below) = text.split_once("What ran").unwrap();
        assert_eq!(below.to_lowercase().matches("not known").count(), page.not_known, "{said}: {text}");
        assert!(sum == 0 || page.not_known == sum, "{said}: {}", page.not_known);
        assert_eq!(text.contains("All 10 sources"), not_read(&facts).is_empty() && page.not_known == 0);
    }
}

#[test]
fn an_empty_source_says_that_it_is_empty() {
    let text = read_as(&page(&empty()).html);
    for empty in [
        "CI: no run goes on",
        "Landing: none runs",
        "No red run is open.",
        "For you (0)\nNothing.",
        "Landings (0)",
        "CI runs (0)",
    ] {
        assert!(text.contains(empty), "{empty}: {text}");
    }
    // No nightly is no green one.
    let text = read_as(&page(&gaps()).html);
    assert!(text.contains("Nightly\nnot known: no nightly was found"), "{text}");
}

/// What waits for the reader stands in the first lines, and a tap on it goes there.
#[test]
fn the_head_says_what_is_open_and_links_to_it() {
    let head = |facts: &Facts| {
        let html = page(facts).html;
        for id in ["errors", "waits"] {
            assert_eq!(html.matches(&format!("<a href=\"#{id}\">")).count(), 1);
            assert_eq!(html.matches(&format!(" id=\"{id}\">")).count(), 1);
        }
        read_as(html.split_once("</header>").unwrap().0)
    };
    assert!(
        head(&plain()).contains("6 errors still open, 1 of them a run of single tests 1 thing waits for you"),
        "{}",
        head(&plain())
    );
    assert!(head(&empty()).contains("0 errors still open 0 things wait for you"));
    assert!(head(&unknown()).contains("Errors still open: not known What waits for you: not known"));
}

/// The page is a picture of one moment and is read hours later: only the head says how long ago something was, and its script renews that.
#[test]
fn nothing_below_the_head_is_an_age() {
    for facts in [plain(), gaps()] {
        let text = read_as(&page(&facts).html);
        assert!(!text.contains(" ago") && !text.contains("Now\n"), "{text}");
    }
    let text = read_as(&page(&plain()).html);
    for since in [
        "build (windows) since 2 Mar 08:56",
        "overview since 2 Mar 08:59: cargo-test",
        "step ci of fix/roof since 2 Mar 08:54",
    ] {
        assert!(text.contains(since), "{since}: {text}");
    }
}

#[test]
fn a_run_says_what_it_ran_on_and_that_it_was_only_a_part() {
    let mut facts = plain();
    facts.runs.as_mut().unwrap()[1].part = Part::Narrowed;
    let text = read_as(&page(&facts).html);
    for shown in [
        "914 ci.yml, feat/door green only the failed jobs of 913",
        "902 ci.yml, fix/lamp green only some tests",
        "919 ci.yml, fix/roof green only what its branch changed",
        "904 ci.yml, tag house-v1.2.0",
        "901 ci.yml, trial of fix/roof",
        "900 ci.yml, branch not known: its title is empty",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
}

/// A log that was read and shows no fault is an answer; the sentence of the reader is not said twice.
#[test]
fn a_failed_job_says_what_its_log_showed() {
    let text = read_as(&page(&plain()).html);
    for shown in [
        "\nSEEN BEFORE in 890 rooms\nNo fault of the machines in its log.\n",
        "\nWhether it was seen before: not known: the list of failed jobs is gone\n",
        "\nCause: not known: the log is cut\n",
    ] {
        assert!(text.contains(shown), "{shown}: {text}");
    }
}

/// It may be the run of any branch, so no branch is said to have none.
#[test]
fn a_run_of_an_unknown_branch_is_no_answer_for_the_others() {
    let mut facts = plain();
    let text = read_as(&page(&facts).html);
    assert!(
        text.contains("last CI run: not known: it may be a run without a known branch: 900"),
        "{text}"
    );
    facts.runs.as_mut().unwrap().retain(|r| r.id != 900);
    let text = read_as(&page(&facts).html);
    assert!(text.contains("last CI run: none in 7 days"), "{text}");
}

#[test]
fn a_going_run_is_called_a_tag_only_when_the_server_says_so() {
    let name = |place| {
        let mut facts = plain();
        facts.going.as_mut().unwrap()[0].place = place;
        let text = read_as(&page(&facts).html);
        text.split_once("CI: ").unwrap().1.split_once("Jobs:").unwrap().0.trim().to_string()
    };
    assert_eq!(name(Place::Tag("house-v1".into())), "920 ci.yml, tag house-v1");
    assert_eq!(
        name(Place::NotKnown("the server names none".into())),
        "920 ci.yml, branch not known: the server names none"
    );
}

/// A trial's inputs are not known: who reads that it is settled sees what that rests on.
#[test]
fn a_fold_says_when_the_inputs_of_the_red_run_are_not_known() {
    let mut facts = plain();
    let words = "its red jobs were green in 919; the inputs of the red run are not recorded";
    let text = read_as(&page(&facts).html);
    assert_eq!(text.matches(words).count(), 1, "the trial 901, and not the run 910: {text}");
    let red = facts.runs.as_mut().unwrap().iter_mut().find(|r| r.id == 910).unwrap();
    red.plain = Err("not in its title".into());
    let text = read_as(&page(&facts).html);
    assert_eq!(text.matches(words).count(), 2, "{text}");
}

/// Nobody asked the server of the other repository, so the page doesn't say that there was no run.
#[test]
fn a_branch_of_another_repository_says_that_nobody_asked() {
    let text = read_as(&page(&plain()).html);
    assert!(
        text.contains("tools:feat/hammer: in another repository, whose server nobody asked\n"),
        "{text}"
    );
    assert!(
        text.contains("feat/lift: last commit: 2 Mar 08:51, last CI run: 920 goes on"),
        "{text}"
    );
}

/// A trial's run is the last one of the branch that it tries.
#[test]
fn the_last_run_of_a_branch_can_be_its_trial() {
    let mut facts = plain();
    let runs = facts.runs.as_mut().unwrap();
    runs[0].place = Place::Trial("feat/lift".into());
    runs[0].state = RunState::Green;
    let text = read_as(&page(&facts).html);
    assert!(text.contains("last CI run: 920 green"), "{text}");
}

/// Every text of the facts is on the page, and each as a text.
#[test]
fn a_hostile_text_stays_a_text_in_every_place() {
    let texts = Texts {
        hostile: true,
        ..Texts::default()
    };
    let facts = full(&texts);
    let html = page(&facts).html;
    let made = texts.made.borrow();
    // The only ones that stand nowhere: runs that are not red and older than the newest ten. A run that goes on is shown from `going`.
    let runs = facts.runs.as_ref().unwrap();
    let old = runs.iter().filter(|r| r.state != RunState::Going).skip(RUNS);
    let old: Vec<&Run> = old.filter(|r| r.state == RunState::Skipped).collect();
    let mut nowhere: Vec<&str> = old.iter().map(|r| r.workflow.as_str()).collect();
    nowhere.extend(old.iter().filter_map(|r| branch(&r.place)).map(Shown::as_str));
    nowhere.push(runs[0].workflow.as_str());
    assert!(html.contains("&lt;script&gt;rooms&lt;/script&gt;"), "a job that was repaired");
    assert!(made.len() > 80, "{}", made.len());
    assert_eq!(html.matches("<script>").count(), 1, "only the page's own");
    for text in made.iter() {
        assert!(!html.contains(text.as_str()), "{text}");
        let escaped = text
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&#39;");
        assert!(
            nowhere.contains(&text.as_str()) != html.contains(&escaped),
            "{text} is not on the page"
        );
    }
}

/// The page loads nothing: the only addresses are links to runs, and the only script is the one its hash allows.
#[test]
fn the_page_loads_nothing_and_runs_one_script() {
    let html = page(&plain()).html;
    for sign in ["src=", "<link", "<img", "<iframe", "url(", "@import"] {
        assert!(!html.contains(sign), "{sign}");
    }
    let runs = html.matches("href=\"https://ci.invalid/example/house/actions/runs/").count();
    assert_eq!(html.matches("://").count(), runs);
    assert_eq!(html.matches("<a ").count(), runs + html.matches("href=\"#").count());
    let script = html.split_once("<script>").unwrap().1.split_once("</script>").unwrap().0;
    let hash = base64(&Sha256::digest(script));
    assert!(
        html.contains(&format!(
            "content=\"default-src 'none'; style-src 'unsafe-inline'; script-src 'sha256-{hash}'\""
        )),
        "{hash}"
    );
    // Every colour is one of the shared ones, which the board's test reads in both looks.
    assert!(!include_str!("page.css").contains('#'));
}

fn base64(bytes: &[u8]) -> String {
    const SIGNS: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::new();
    for three in bytes.chunks(3) {
        let bits = (0..3).fold(0_usize, |all, i| all << 8 | usize::from(*three.get(i).unwrap_or(&0)));
        for i in 0..4 {
            out.push(if i <= three.len() {
                char::from(SIGNS[bits >> (18 - 6 * i) & 63])
            } else {
                '='
            });
        }
    }
    out
}

#[test]
fn every_red_run_is_on_the_page_once() {
    let facts = plain();
    let html = page(&facts).html;
    let part = part(&html, "Errors still open");
    assert!(part.starts_with("<h2>Errors still open (6)"), "{part}");
    let first = |text: &str| -> Vec<u64> {
        // The run a line begins with.
        let ids = text
            .split("<li>")
            .skip(1)
            .filter_map(|l| l.split_once("actions/runs/")?.1.split_once('"'));
        ids.map(|(id, _)| id.parse().unwrap()).collect()
    };
    assert_eq!(first(&part), [918, 913, 916, 912, 904, 897, 911, 910, 905, 903, 901, 898, 900]);
    let text = read_as(&part);
    for why in [
        "Green since then: rooms in 914",
        "the same jobs are red in 918",
        "its red jobs were green in 919",
        "its branch is only for a measurement",
        "it ran only some tests; its branch landed 2 Mar 08:00",
        "it ran only some tests; a complete run of its branch was green, 919",
        "Whether it is settled by 902: not known: its inputs are not in its title",
        "Which of its jobs are red: not known: the list of its jobs is gone",
        "Cancelled, with no red job: 1",
        "Runs of single tests: 1\n",
        "No later run had this job: stairs\n",
    ] {
        assert!(text.contains(why), "{why}: {text}");
    }
}

/// More than a list shows: each keeps its limit, and what is over it is folded or says that it was not read.
#[test]
fn every_list_keeps_its_limit() {
    let t = Texts::default();
    let mut facts = plain();
    let branches = |n: i64| -> &'static str { format!("feat/{n}").leak() };
    let runs: Vec<Run> = (0..23_i64)
        .map(|i| run(&t, 500 - i.unsigned_abs(), branches(i), i * HOUR, RunState::Red))
        .collect();
    let errors = || Errors {
        jobs: vec![],
        cancelled: 0,
    };
    facts.errors = open_errors(&runs, &facts.landings)
        .to_read()
        .map(|r| (r.id, Ok(errors())))
        .collect();
    facts.lengths = shown_runs(&runs).map(|r| (r.id, Ok(MINUTE))).collect();
    facts.runs = Ok(runs);
    facts.landings = Ok(Landings {
        ended: (0..23_i64).map(|i| landing(&t, branches(i), i * HOUR, 10)).collect(),
        unread: vec![],
    });
    let waiting = facts.roadmap.as_mut().unwrap();
    waiting.for_you = (1..=7).map(|id| entry(&t, id, "a question")).collect();
    let html = page(&facts).html;
    let between = |from: &str, to: &str| html.split_once(from).unwrap().1.split_once(to).unwrap().0.to_string();
    let rows = |text: &str| text.matches("<li>").count();
    assert_eq!(rows(&between("<h3>Landings, newest 5 of 23", "<h3>")), 5);
    let runs = between("<h3>CI runs, newest 10 of 23", "<h3>");
    assert_eq!((rows(&runs), runs.contains("not known")), (10, false));
    assert_eq!(rows(&part(&html, "CI time of landings, newest 20 of 23")), 20);
    let open = part(&html, "Errors still open (23)");
    assert_eq!(rows(&open), 23, "all of them, also those that were not read");
    assert_eq!(
        read_as(&open)
            .matches("Its errors: not known: only those of the first 20 in this list are read")
            .count(),
        3
    );
    let for_you = between("<h3>For you (7)", "<h3>");
    let (seen, folded) = for_you.split_once("<summary>2 more</summary>").unwrap();
    assert_eq!((rows(seen), rows(folded)), (5, 2));
}

/// Forty of them must not hide the others; none disappears.
#[test]
fn runs_of_single_tests_are_folded_below_the_others() {
    let mut facts = plain();
    for r in facts.runs.as_mut().unwrap().iter_mut().filter(|r| [903, 898].contains(&r.id)) {
        r.place = Place::Branch(if r.id == 903 { "feat/bell" } else { "feat/gate" }.into());
    }
    let html = page(&facts).html;
    let part = part(&html, "Errors still open (8)");
    let (others, single) = part.split_once("<summary>Runs of single tests: 3</summary>").unwrap();
    let single = single.split_once("</details>").unwrap().0;
    assert!(
        ["903", "898", "897"]
            .iter()
            .all(|id| single.contains(&format!("runs/{id}")) && !others.contains(&format!("runs/{id}")))
    );
    assert!(read_as(&html).contains("8 errors still open, 3 of them runs of single tests"));
}

#[test]
fn times_and_numbers_are_written_for_a_person() {
    let lengths = [42 * SECOND, 10 * MINUTE + 59 * SECOND, 125 * MINUTE].map(length);
    assert_eq!(lengths, ["42 s", "10.9 min", "2 h 05 min"]);
    assert_eq!([0, 999, 1000, 1_234_567].map(number), ["0", "999", "1,000", "1,234,567"]);
    assert_eq!([8 * 3600, -12_600, 0].map(zone), ["UTC+8", "UTC-3:30", "UTC+0"]);
    let show = plain();
    assert!(
        page(&show)
            .html
            .contains("datetime=\"2026-03-02T01:00:00Z\">2 Mar 09:00</time> (UTC+8)")
    );
}
