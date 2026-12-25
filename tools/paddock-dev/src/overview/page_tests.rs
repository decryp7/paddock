// ci-runs-reader: looks for the links to runs in a page of invented facts; it asks no server
//! The page on invented facts: whole, with each source taken away, with hostile texts in every place, and with more than a list shows.

use super::*;
use crate::ci_runs::role::Role;
use crate::overview::facts::{EntryBranch, JobsNow, LandingCi, Part};
use sha2::{Digest, Sha256};
use std::cell::RefCell;

/// 2026-03-02 09:00 in a zone 8 hours ahead of UTC.
const NOW: Micros = 1_772_413_200 * SECOND;

/// Makes the texts of the facts. A hostile one gets signs that mean something in HTML and a number, by which it is found again.
#[derive(Default)]
struct Texts {
    hostile: bool,
    made: RefCell<Vec<String>>,
}

impl Texts {
    fn s(&self, text: &'static str) -> Safe {
        if !self.hostile {
            return text.into();
        }
        let mut made = self.made.borrow_mut();
        let text = format!("\"'></p><script>alert({})</script>&amp;", made.len());
        made.push(text.clone());
        Safe::from(&*text.leak())
    }
}

fn run(t: &Texts, id: u64, branch: &'static str, age: Micros, state: RunState) -> Run {
    Run {
        id,
        workflow: t.s("ci.yml"),
        branch: t.s(branch),
        made: NOW - age,
        state,
        part: Part::Full,
        role: Role::Other,
        scheduled: false,
        measurement: false,
        on_main: Ok(false),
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

fn red_job(t: &Texts, name: &'static str, step: Known<Safe>, error: Known<Safe>, cause: Cause) -> RedJob {
    RedJob {
        name: t.s(name),
        step,
        error,
        failed: vec![t.s("orders::total_is_rounded")],
        flaky: vec![t.s("room::two_guests_at_once")],
        tests_cut: Some(t.s("the log ends in the middle of a line")),
        seen_before: t.s("in run 890 of 28 Feb"),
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

/// Every part of the page has something to show.
fn full(t: &Texts) -> Facts {
    let mut weekly = run(t, 916, "main", 3 * DAY, RunState::Red);
    (weekly.role, weekly.scheduled, weekly.on_main) = (Role::Main, true, Ok(true));
    let mut unsure = run(t, 912, "fix/lamp", 4 * DAY, RunState::Unknown(t.s("exploded")));
    unsure.on_main = Err(t.s("git log ended with 128"));
    let mut again = run(t, 914, "feat/door", 80 * MINUTE, RunState::Green);
    again.part = Part::Since(913);
    let mut measured = run(t, 905, "measure/heat", 5 * DAY, RunState::Red);
    measured.measurement = true;
    let mut installer = run(t, 904, "throwaway/x", 5 * DAY, RunState::Red);
    installer.role = Role::Rule54;
    let mut landed = run(t, 903, "fix/step", 6 * DAY, RunState::Red);
    landed.on_main = Ok(true);
    let mut some = run(t, 902, "feat/key", 6 * DAY, RunState::Green);
    some.part = Part::Some;
    let runs = vec![
        run(t, 920, "feat/lift", 5 * MINUTE, RunState::Going),
        run(t, 919, "fix/roof", 21 * MINUTE, RunState::Green),
        run(t, 918, "feat/lift", 70 * MINUTE, RunState::Red),
        again,
        run(t, 913, "feat/door", 2 * HOUR, RunState::Red),
        run(t, 911, "feat/lift", DAY, RunState::Red),
        run(t, 910, "fix/roof", 2 * DAY, RunState::Red),
        weekly,
        unsure,
        measured,
        installer,
        landed,
        some,
        run(t, 901, "feat/key", 7 * DAY, RunState::Red),
        run(t, 900, "", 7 * DAY, RunState::Cancelled),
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
            name: runs[0].branch.clone(),
            last: Ok(Some(NOW - 9 * MINUTE)),
        },
        EntryBranch {
            name: t.s("feat/shaft"),
            last: Err(t.s("another repository")),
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
            .chain([(910, Err(t.s("the server has no end of it")))])
            .collect(),
        going: Ok(vec![Going {
            id: 920,
            workflow: t.s("ci.yml"),
            branch: t.s("feat/lift"),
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
                            Cause::NotKnown(t.s("the log shows no fault of a machine")),
                        ),
                        red_job(
                            t,
                            "roof",
                            Err(t.s("the server names none")),
                            Err(t.s("the log is gone")),
                            Cause::Machine(t.s("the disk was full")),
                        ),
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

/// The two files are also what a person looks at.
#[test]
fn the_page_with_everything_and_with_nothing() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/overview");
    paddock_testkit::assert_golden(&folder.join("full.html"), &page(&plain()));
    paddock_testkit::assert_golden(&folder.join("unknown.html"), &page(&unknown()));
}

/// One source after the other: its reason stands there, nothing of it, and all of the others as before.
#[test]
fn a_source_that_failed_leaves_its_reason_and_the_other_parts_whole() {
    type Take = fn(&mut Facts, Safe);
    // What only this source shows, and what would stand there had it been read and found empty.
    let sources: [(Take, &str, &str); 10] = [
        (|f, e| f.fetched = Err(e), "from: 12 min ago", "from: ."),
        (|f, e| f.runs = Err(e), "Red, but not in this list: 6", "No red run is open"),
        (|f, e| f.going = Err(e), "3 of 5 jobs over", "No CI run goes on"),
        (|f, e| f.commands = Err(e), "2 commands of ours run now", "0 commands of ours"),
        (|f, e| f.landing = Err(e), "land-7", "Landing: none"),
        (|f, e| f.landings = Err(e), "line 7 is cut off", "No landing is in what"),
        (|f, e| f.nightly = Err(e), "the cellar: its runner was away", "green run 915"),
        (|f, e| f.today = Err(e), "8,877 commands ended", "0 commands ended"),
        (|f, e| f.flaky = Err(e), "line 3 has no run", "there is no note"),
        (|f, e| f.roadmap = Err(e), "Choose the colour of the door", "For you (0)"),
    ];
    let whole = read_as(&page(&plain()));
    for (i, (take, shown, empty)) in sources.iter().enumerate() {
        assert!(whole.contains(shown), "{shown}: {whole}");
        let mut facts = plain();
        take(&mut facts, "it was taken away".into());
        let text = read_as(&page(&facts));
        assert!(text.contains("not known it was taken away"), "{shown}: {text}");
        assert!(!text.contains(shown) && !text.contains(empty), "{shown}: {text}");
        for (j, (_, other, _)) in sources.iter().enumerate() {
            assert!(i == j || text.contains(other), "without {shown} there is no {other}");
        }
        assert!(text.contains("sources could not be read"), "{shown}");
        let named = not_read(&facts);
        assert!(
            !named.is_empty() && named.iter().all(|(_, why)| why.as_str() == "it was taken away"),
            "{named:?}"
        );
    }
}

#[test]
fn the_head_counts_what_failed_and_what_was_read_in_part() {
    let text = read_as(&page(&unknown()));
    // Nothing that is asked run by run was read either.
    assert!(text.contains("14 of 14 sources could not be read"), "{text}");
    let text = read_as(&page(&plain()));
    assert!(
        text.contains("Read only in part which commits are on main, the lengths of runs, "),
        "{text}"
    );
    let mut good = unknown();
    good.fetched = Ok(NOW);
    good.runs = Ok(vec![]);
    good.going = Ok(vec![]);
    good.commands = Ok(Commands::default());
    good.landing = Ok(None);
    good.landings = Ok(Landings::default());
    good.nightly = Ok(None);
    good.today = Ok(Today::default());
    good.flaky = Ok(None);
    good.roadmap = Ok(Waiting::default());
    let text = read_as(&page(&good));
    assert!(text.contains("All 14 sources were read."), "{text}");
    // No nightly is no green one, and an empty source says that it is empty.
    assert!(text.contains("not known No nightly was found") && !text.contains("green"), "{text}");
    for empty in [
        "No CI run goes on.",
        "Landing: none runs",
        "No red run is open.",
        "For you (0)\nNothing.",
    ] {
        assert!(text.contains(empty), "{empty}: {text}");
    }
}

/// Every text of the facts is on the page, and each as a text.
#[test]
fn a_hostile_text_stays_a_text_in_every_place() {
    let texts = Texts {
        hostile: true,
        ..Texts::default()
    };
    let facts = full(&texts);
    let html = page(&facts);
    let made = texts.made.borrow();
    // The only ones that stand nowhere: runs that are not red and older than the newest ten. A run that goes on is shown from `going`.
    let runs = facts.runs.as_ref().unwrap();
    let old = runs.iter().filter(|r| r.state != RunState::Going).skip(RUNS);
    let old: Vec<&Run> = old.filter(|r| !crate::overview::open::is_red(r)).collect();
    assert_eq!(old.len(), 3);
    let mut nowhere: Vec<&str> = old.iter().flat_map(|r| [r.workflow.as_str(), r.branch.as_str()]).collect();
    nowhere.push(runs[0].workflow.as_str());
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
    let html = page(&plain());
    for sign in ["src=", "<link", "<img", "<iframe", "url(", "@import"] {
        assert!(!html.contains(sign), "{sign}");
    }
    assert_eq!(
        html.matches("://").count(),
        html.matches("href=\"https://ci.invalid/example/house/actions/runs/").count()
    );
    assert_eq!(html.matches("://").count(), html.matches("<a ").count());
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
    let html = page(&facts);
    let part = part(&html, "Errors still open");
    assert!(part.starts_with("<h2>Errors still open (4)"), "{part}");
    let first = |text: &str| -> Vec<u64> {
        // The run a line begins with.
        let ids = text
            .split("<li>")
            .skip(1)
            .filter_map(|l| l.split_once("actions/runs/")?.1.split_once('"'));
        ids.map(|(id, _)| id.parse().unwrap()).collect()
    };
    assert_eq!(first(&part), [918, 913, 916, 912, 911, 910, 905, 904, 903, 901]);
    let red = facts.runs.unwrap().iter().filter(|r| crate::overview::open::is_red(r)).count();
    assert_eq!(first(&part).len(), red);
    assert!(read_as(&part).contains("Its failed jobs are green in 914, the full run is missing."));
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
    facts.errors = open_errors(&runs).to_read().map(|r| (r.id, Ok(errors()))).collect();
    facts.lengths = shown_runs(&runs).map(|r| (r.id, Ok(MINUTE))).collect();
    facts.runs = Ok(runs);
    facts.landings = Ok(Landings {
        ended: (0..23_i64).map(|i| landing(&t, branches(i), i * HOUR, 10)).collect(),
        unread: vec![],
    });
    let waiting = facts.roadmap.as_mut().unwrap();
    waiting.for_you = (1..=7).map(|id| entry(&t, id, "a question")).collect();
    let html = page(&facts);
    let between = |from: &str, to: &str| html.split_once(from).unwrap().1.split_once(to).unwrap().0.to_string();
    let rows = |text: &str| text.matches("<li>").count();
    assert_eq!(rows(&between("<h3>Landings, ", "<h3>")), 5);
    assert_eq!(rows(&between("<h3>CI runs, ", "<h3>")), 10);
    assert!(!between("<h3>CI runs, ", "<h3>").contains("was not read"));
    assert_eq!(rows(&part(&html, "CI time")), 20);
    let open = part(&html, "Errors still open (23)");
    assert_eq!(rows(&open), 23, "all of them, also those that were not read");
    assert_eq!(open.matches("Not read: only the newest 20 are.").count(), 3);
    let for_you = between("<h3>For you (7)", "<h3>");
    let (seen, folded) = for_you.split_once("<summary>2 more</summary>").unwrap();
    assert_eq!((rows(seen), rows(folded)), (5, 2));
}

#[test]
fn times_and_numbers_are_written_for_a_person() {
    assert_eq!(
        [0, 59 * SECOND, 90 * MINUTE, 50 * HOUR].map(|t| ago(NOW, NOW - t)),
        ["0 min", "0 min", "1 h", "2 d"]
    );
    assert_eq!(ago(NOW, NOW + HOUR), "0 min", "a clock that is ahead");
    let lengths = [42 * SECOND, 10 * MINUTE + 59 * SECOND, 125 * MINUTE].map(length);
    assert_eq!(lengths, ["42 s", "10.9 min", "2 h 05 min"]);
    assert_eq!([0, 999, 1000, 1_234_567].map(number), ["0", "999", "1,000", "1,234,567"]);
    assert_eq!([8 * 3600, -12_600, 0].map(zone), ["UTC+8", "UTC-3:30", "UTC+0"]);
    let show = plain();
    assert!(page(&show).contains("datetime=\"2026-03-02T01:00:00Z\">2 Mar 09:00</time> (UTC+8)"));
}
