// ci-runs-reader: writes the address of a run's web page into a link; it asks no server
//! The page of `./dev overview`, pure: from [`Facts`] alone to one HTML file for a phone.
//!
//! - What is not known stands in its own place with its reason, through [`not_known`] only; nothing else on the page gets shorter by it. The
//!   head counts these marks, so that it can't call a page complete that has one.
//! - A list shows its first lines and folds the others: nothing that was read is left out.
//! - A text from outside is a [`Safe`] and gets onto the page through [`said`] only, which sets it apart from the words around it.

use super::facts::{
    Cause, Commands, Entry, EntryBranch, Errors, Facts, Flaky, Going, Known, Landing, LandingEnd, LandingNow, Landings, Mentions, Night,
    Part, Place, RedJob, Run, RunState, Server, Today, Waiting,
};
use super::open::{About, Folded, MOST_READ, OpenRun, RedRuns, branch, open_errors};
use crate::runs::model::Micros;
use devkit_roadmap::{Attribute, Frame, Html, Script};
use paddock_run::safe::Safe;
use std::collections::BTreeMap;

/// The first line of every overview, by which a file is known to be one.
pub const OVERVIEW_MARK: &str = "<!doctype html><!-- dev overview -->";
/// How many days of CI runs the page is about.
pub const DAYS: i64 = 7;
/// The most CI runs that ended and are shown.
pub const RUNS: usize = 10;
/// The most landings that are shown with their end.
pub const LANDINGS: usize = 5;
/// The most landings that are shown with the time of their CI run.
pub const BARS: usize = 20;
/// The lines of any other list that are open to see; the others are one tap away.
const FIRST: usize = 5;

const SECOND: Micros = 1_000_000;
const MINUTE: Micros = 60 * SECOND;
const HOUR: Micros = 60 * MINUTE;

/// Writes how old the page is beside its date, and again every half minute. Without it the date still stands there.
const AGE: Script = Script {
    text: "const made=document.getElementById(\"made\"),age=document.getElementById(\"age\");\
           const show=()=>{const m=Math.max(0,Math.floor((Date.now()-Date.parse(made.dateTime))/60000));\
           age.textContent=\", \"+(m<60?m+\" min\":m<1440?Math.floor(m/60)+\" h\":Math.floor(m/1440)+\" d\")+\" ago\"};\
           show();setInterval(show,30000);",
    sha256: "SVYqdSGgJjHoJK01AEl8lIIM0Ua9WGgQiwkd8cOV8+A=",
};

const FRAME: Frame = Frame {
    mark: OVERVIEW_MARK,
    title: "Work now",
    look: include_str!("page.css"),
    script: Some(AGE),
};

/// The runs of the list "CI runs": the newest ones that are over. Each is shown with its length.
pub fn shown_runs(runs: &[Run]) -> impl Iterator<Item = &Run> {
    runs.iter().filter(|r| r.state != RunState::Going).take(RUNS)
}

/// The landings of the bars: the newest ones that landed.
pub fn bars(landings: &[Landing]) -> impl Iterator<Item = &Landing> {
    landings.iter().filter(|l| l.end == LandingEnd::Landed).take(BARS)
}

/// The page and what is missing on it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Page {
    /// The whole file.
    pub html: String,
    /// How many values on it are not known.
    pub not_known: usize,
}

/// Makes the page.
pub fn page(facts: &Facts) -> Page {
    let show = Show {
        now: facts.now,
        offset: facts.offset,
        server: &facts.server,
    };
    let sorted = facts.runs.as_ref().map(|runs| open_errors(runs, &facts.landings));
    let main: Html = [
        show.what_ran(facts),
        show.errors(facts, &sorted),
        show.what_waits(facts),
        show.ci_time(&facts.landings),
    ]
    .into();
    let fetched = known(&facts.fetched, |at| words(show.when(*at)));
    let footer: Html = [Html::fixed("The view of git on the server is from: "), fetched, Html::fixed(".")].into();
    let not_known = main.count(NOT_KNOWN) + footer.count(NOT_KNOWN);
    Page {
        html: FRAME.page(&show.head(facts, &sorted, not_known), &main, &footer),
        not_known,
    }
}

/// The sources that could not be read, each with its reason. The page's head names them; the command prints them too.
pub fn not_read(facts: &Facts) -> Vec<(&'static str, &Safe)> {
    let failed = |(name, why): (_, Option<_>)| Some((name, why?));
    sources(facts).into_iter().filter_map(failed).collect()
}

/// Every source of the page, with the reason when it could not be read.
fn sources(facts: &Facts) -> [(&'static str, Option<&Safe>); 10] {
    // Without `..`: a new source does not compile until it is counted here.
    let Facts {
        now: _,
        offset: _,
        server: _,
        fetched,
        runs,
        // Asked run by run, and only when the runs were read: what is missing of them is a value that is not known.
        lengths: _,
        errors: _,
        mentions: _,
        going,
        commands,
        landing,
        landings,
        nightly,
        today,
        flaky,
        roadmap,
    } = facts;
    [
        ("the CI runs", runs.as_ref().err()),
        ("the CI runs that go on", going.as_ref().err()),
        ("the commands that run on this Mac", commands.as_ref().err()),
        ("the landing that runs", landing.as_ref().err()),
        ("the landings", landings.as_ref().err()),
        ("the nightly", nightly.as_ref().err()),
        ("the logs of this Mac", today.as_ref().err()),
        ("the note of flaky tests", flaky.as_ref().err()),
        ("the roadmap", roadmap.as_ref().err()),
        ("when git read the server", fetched.as_ref().err()),
    ]
}

/// What every part of the page needs to say when and to link a run.
struct Show<'a> {
    now: Micros,
    offset: i64,
    server: &'a Server,
}

impl Show<'_> {
    fn head(&self, facts: &Facts, sorted: &Result<RedRuns<'_>, &Safe>, not_known: usize) -> Html {
        let made = [(Attribute::Id, "made"), (Attribute::DateTime, &moment(self.now))];
        let errors = match sorted {
            Ok(red) => {
                let all = format!("{} still open", count(red.open.len(), "error", "errors"));
                words(match red.groups().1.len() {
                    0 => all,
                    1 => format!("{all}, 1 of them a run of single tests"),
                    n => format!("{all}, {} of them runs of single tests", number(n)),
                })
            }
            // conformance: dropped-error — the page's own part about errors says why
            Err(_) => Html::fixed("Errors still open: not known"),
        };
        let for_you = match &facts.roadmap {
            Ok(w) => words(format!("{} for you", count(w.for_you.len(), "thing waits", "things wait"))),
            Err(_) => Html::fixed("What waits for you: not known"),
        };
        [
            Html::fixed("<h1>Work now</h1>\n<p>Made "),
            Html::element("time", &made, words(self.when(self.now))),
            words(format!(" ({})", zone(self.offset))),
            Html::fixed("<span id=\"age\"></span></p>\n<div class=\"line\"><a href=\"#errors\">"),
            errors,
            Html::fixed("</a> <a href=\"#waits\">"),
            for_you,
            Html::fixed("</a></div>\n"),
            paragraph(how_much_was_read(facts, not_known)),
        ]
        .into()
    }

    fn what_ran(&self, facts: &Facts) -> Html {
        // The list below its heading says why it is not known.
        let landings = facts.landings.as_ref().ok();
        let ended = facts
            .runs
            .as_ref()
            .map(|runs| runs.iter().filter(|r| r.state != RunState::Going).count());
        // conformance: dropped-error — the list below its heading says why
        let ended = ended.ok();
        section(
            "ran",
            "What ran",
            [
                Html::fixed("<h3>When this page was made</h3>\n"),
                labelled("CI: ", known(&facts.going, |g| self.going(g))),
                labelled("This Mac: ", known(&facts.commands, |c| self.commands(c))),
                labelled("Landing: ", known(&facts.landing, |l| self.landing_now(l.as_ref()))),
                heading("h3", newest("Landings", LANDINGS, landings.map(|l| l.ended.len()))),
                known(&facts.landings, |l| self.landings(l)),
                heading("h3", newest("CI runs", RUNS, ended)),
                known(&facts.runs, |runs| self.runs(runs, &facts.lengths)),
                Html::fixed("<h3>Nightly</h3>\n"),
                known(&facts.nightly, |n| self.nightly(n.as_ref())),
                Html::fixed("<h3>This Mac since midnight</h3>\n"),
                known(&facts.today, today),
            ],
        )
    }

    fn going(&self, going: &[Going]) -> Html {
        let rows = going.iter().map(|g| {
            let mut out = paragraph(self.run_name(g.id, &g.workflow, &g.place));
            let jobs = known(&g.jobs, |j| {
                let running = j.running.iter().map(|(name, start)| {
                    let since = known(start, |s| words(self.when(*s)));
                    [said(name), Html::fixed(" since "), since].into()
                });
                let mut line = words(format!("{} of {} over. ", number(j.over), number(j.all)));
                line.push(listed(running));
                if !j.waiting.is_empty() {
                    line.push(Html::fixed(". Without a machine: "));
                    line.push(listed(j.waiting.iter().map(said)));
                }
                line
            });
            out.push(soft([Html::fixed("Jobs: "), jobs]));
            out
        });
        // says-none: the list of the runs that go on was read.
        list(rows, FIRST, "no run goes on")
    }

    fn commands(&self, commands: &Commands) -> Html {
        let running = commands.running.iter().map(|(who, what, start)| {
            let since = words(format!(" since {}: ", self.when(*start)));
            [said(who), since, known(what, said)].into()
        });
        let mut out = words(format!(
            "{} of ours run now. ",
            count(commands.running.len(), "command", "commands")
        ));
        out.push(listed(running));
        out.push(unread(&commands.unread));
        out
    }

    fn landing_now(&self, landing: Option<&LandingNow>) -> Html {
        let Some(l) = landing else {
            // says-none: the folder of the landings was read.
            return Html::fixed("none runs");
        };
        let mut out: Html = [said(&l.id), Html::fixed(": ")].into();
        if l.steps.is_empty() {
            out.push(Html::fixed("between two steps"));
        }
        out.push(listed(l.steps.iter().map(|(step, branch, start)| {
            let since = words(format!(" since {}", self.when(*start)));
            [Html::fixed("step "), said(step), Html::fixed(" of "), said(branch), since].into()
        })));
        out
    }

    fn landings(&self, landings: &Landings) -> Html {
        let rows = landings.ended.iter().take(LANDINGS).map(|l| {
            let mut out = Html::new();
            match &l.end {
                LandingEnd::Landed => {
                    out.push(paragraph([
                        said(&l.branch),
                        Html::fixed(" "),
                        mark("good", "landed"),
                        self.at(l.at),
                    ]));
                }
                LandingEnd::NotLanded { word, why } => {
                    let word = Html::element("span", &[(Attribute::Class, "mark bad")], said(word));
                    out.push(paragraph([said(&l.branch), Html::fixed(" "), word, self.at(l.at)]));
                    let why = known(why, |(step, text)| {
                        [Html::fixed("step "), said(step), Html::fixed(": "), said(text)].into()
                    });
                    out.push(soft([Html::fixed("It ended in "), why]));
                }
            }
            let ci = known(&l.ci, |ci| match ci {
                // says-none: the record of this landing was read.
                None => Html::fixed("none"),
                // How long it took is asked only for those that landed.
                Some(ci) if l.end != LandingEnd::Landed => self.run_link(ci.run),
                Some(ci) => [self.run_link(ci.run), Html::fixed(" "), known(&ci.length, |t| words(length(*t)))].into(),
            });
            out.push(soft([
                Html::fixed("CI run: "),
                ci,
                Html::fixed(". In all: "),
                known(&l.whole, |t| words(length(*t))),
                Html::fixed("."),
            ]));
            out
        });
        // says-none: the lines that could not be read stand behind it.
        let mut out = list(rows, LANDINGS, "No landing is in what was read of the record.");
        out.push(unread_line(&landings.unread));
        out
    }

    fn runs(&self, runs: &[Run], lengths: &BTreeMap<u64, Known<Micros>>) -> Html {
        let rows = shown_runs(runs).map(|r| {
            let took = match lengths.get(&r.id) {
                Some(Ok(t)) => words(length(*t)),
                Some(Err(why)) => [Html::fixed("length: "), not_known(why)].into(),
                None => [Html::fixed("length: "), not_known(&NOT_READ.into())].into(),
            };
            paragraph([self.name_of(r), Html::fixed(" "), self.how(r), Html::fixed(" "), took])
        });
        // says-none: the runs were read.
        list(rows, RUNS, "No CI run ended in these days.")
    }

    fn nightly(&self, night: Option<&Night>) -> Html {
        let Some(n) = night else {
            // says-none: a nightly that measured nothing is no green one.
            return paragraph(not_known(&"no nightly was found that measured something".into()));
        };
        let state = match (n.red.is_empty(), n.not_tested.is_empty()) {
            (false, _) => mark("bad", "red"),
            (true, false) => mark("you", "not tested whole"),
            (true, true) => mark("good", "green"),
        };
        let made = known(&n.made, |at| words(self.when(*at)));
        let mut out = paragraph([state, Html::fixed(" run "), self.run_link(n.run), Html::fixed(" of "), made]);
        let red = n
            .red
            .iter()
            .map(|(job, error)| paragraph([said(job), Html::fixed(": "), said(error)]));
        out.push(rows(red, FIRST));
        let not = n.not_tested.iter().map(|what| paragraph([Html::fixed("Not tested: "), said(what)]));
        out.push(rows(not, FIRST));
        out
    }

    fn errors(&self, facts: &Facts, sorted: &Result<RedRuns<'_>, &Safe>) -> Html {
        let flaky = labelled("Flaky tests noted at landings: ", known(&facts.flaky, |f| self.flaky(f.as_ref())));
        let red = match sorted {
            Err(why) => return section("errors", "Errors still open", [paragraph(not_known(why)), flaky]),
            Ok(red) => red,
        };
        let all = facts.runs.as_ref().map_or(0, Vec::len);
        let mut open: Vec<Html> = red.open.iter().enumerate().map(|(i, o)| self.open_run(i, o, facts)).collect();
        let single = open.split_off(red.groups().0.len());
        let empty = match single.len() {
            // says-none: every run of these days was read.
            0 => "No red run is open.",
            _ => "Only runs of single tests are open.",
        };
        let mut out: Html = [
            soft(words(format!("Of {} in the last {DAYS} days", count(all, "CI run", "CI runs")))),
            list(open.into_iter(), usize::MAX, empty),
        ]
        .into();
        if !single.is_empty() {
            let title = format!("Runs of single tests: {}", number(single.len()));
            out.push(fold(words(title), rows(single.into_iter(), usize::MAX)));
        }
        out.push(self.folded(&red.folded));
        if !red.cancelled.is_empty() {
            // says-none: the jobs of these runs were read.
            let title = format!("Cancelled, with no red job: {}", number(red.cancelled.len()));
            let runs = red.cancelled.iter().map(|r| paragraph(self.name_of(r)));
            out.push(fold(words(title), rows(runs, red.cancelled.len())));
        }
        out.push(flaky);
        section("errors", &format!("Errors still open ({})", red.open.len()), [out])
    }

    fn open_run(&self, place: usize, open: &OpenRun<'_>, facts: &Facts) -> Html {
        let r = open.run;
        let by = if r.scheduled { "by the schedule, " } else { "" };
        let made = words(format!(" {by}{}", self.when(r.made)));
        let mut head: Html = [Html::element("span", &[(Attribute::Class, "head")], self.name_of(r)), made].into();
        if r.state != RunState::Red || r.part != Part::Full {
            head.push([Html::fixed(" "), self.how(r)]);
        }
        let mut out = paragraph(head);
        if !open.green.is_empty() {
            let green = open.green.iter();
            let green = green.map(|(job, by)| [said(job), Html::fixed(" in "), self.run_link(*by)].into());
            out.push(soft([Html::fixed("Green since then: "), listed(green)]));
        }
        if !open.not_again.is_empty() {
            let these = if open.not_again.len() == 1 { "this job" } else { "these jobs" };
            // says-none: only of a job that stands in no later run, and the jobs of each of them were read.
            let never = words(format!("No later run had {these}: "));
            out.push(soft([never, listed(open.not_again.iter().map(|job| said(job)))]));
        }
        out.push(self.doubts(open));
        if place >= MOST_READ {
            let limit = words(format!(": only those of the first {MOST_READ} in this list are read"));
            out.push(soft([Html::fixed("Its errors: "), Html::fixed(NOT_KNOWN), limit]));
            return out;
        }
        let missing = || not_known(&NOT_READ.into());
        out.push(match facts.errors.get(&r.id) {
            Some(Ok(errors)) => self.why_red(errors),
            Some(Err(why)) => soft([Html::fixed("Its errors: "), not_known(why)]),
            None => soft([Html::fixed("Its errors: "), missing()]),
        });
        out.push(soft([
            Html::fixed("Mentioned in: "),
            facts.mentions.get(&r.id).map_or_else(missing, mentioned),
        ]));
        out
    }

    /// What may have settled it, one line for each reason why that is not known.
    fn doubts(&self, open: &OpenRun<'_>) -> Html {
        let mut later: BTreeMap<&str, (&Safe, Vec<u64>)> = BTreeMap::new();
        let mut out = Html::new();
        for d in &open.doubts {
            match d.about {
                About::Later(id) => later.entry(d.why.as_str()).or_insert((d.why, vec![])).1.push(id),
                About::ItsJobs => out.push(soft([Html::fixed("Which of its jobs are red: "), not_known(d.why)])),
                About::TheLanding => out.push(soft([Html::fixed("Whether its branch landed: "), not_known(d.why)])),
            }
        }
        for (why, ids) in later.into_values() {
            let runs = listed(ids.into_iter().map(|id| self.run_link(id)));
            out.push(soft([
                Html::fixed("Whether it is settled by "),
                runs,
                Html::fixed(": "),
                not_known(why),
            ]));
        }
        out
    }

    fn why_red(&self, errors: &Errors) -> Html {
        let mut out = Html::new();
        if errors.jobs.is_empty() {
            // says-none: the server gave the list of the jobs.
            out.push(soft(Html::fixed(
                "The server lists no failed job that ran something itself, though the run is red.",
            )));
        }
        let jobs = errors
            .jobs
            .iter()
            .map(|j| Html::element("div", &[(Attribute::Class, "job")], job(j)));
        out.push(folding(jobs, FIRST, |all| all));
        if errors.cancelled > 0 {
            out.push(soft(words(format!(
                "{} cancelled.",
                count(errors.cancelled, "job was", "jobs were")
            ))));
        }
        out
    }

    /// Every red run that is not open, one line each: none disappears.
    fn folded(&self, folded: &[(&Run, Folded)]) -> Html {
        let mut kinds: BTreeMap<&str, usize> = BTreeMap::new();
        for (_, why) in folded {
            let kind = match why {
                Folded::Green(_) => "repaired",
                Folded::Complete(_) => "of some tests with a complete green run after it",
                Folded::Landed(_) => "of some tests with its branch landed",
                Folded::Again(_) => "red again in a newer run",
                Folded::Measurement => "for a measurement",
            };
            *kinds.entry(kind).or_default() += 1;
        }
        let kinds: Vec<String> = kinds.iter().map(|(kind, n)| format!("{} {kind}", number(*n))).collect();
        let lines = folded.iter().map(|(r, why)| {
            // The inputs of a red run are not asked where the same job settles it: who reads it sees what that rests on.
            let inputs = match (why, &r.plain) {
                (Folded::Green(_) | Folded::Again(_), Err(_)) => "; the inputs of the red run are not recorded",
                _ => "",
            };
            let why = match why {
                Folded::Green(by) => [
                    Html::fixed("its red jobs were green in "),
                    listed(by.iter().map(|id| self.run_link(*id))),
                ]
                .into(),
                Folded::Complete(by) => [
                    Html::fixed("it ran only some tests; a complete run of its branch was green, "),
                    self.run_link(*by),
                ]
                .into(),
                Folded::Landed(at) => words(format!("it ran only some tests; its branch landed {}", self.when(*at))),
                Folded::Again(by) => [Html::fixed("the same jobs are red in "), self.run_link(*by)].into(),
                Folded::Measurement => Html::fixed("its branch is only for a measurement"),
            };
            let made = words(format!(" {}: ", self.when(r.made)));
            soft([self.name_of(r), made, why, Html::fixed(inputs)])
        });
        if folded.is_empty() {
            return paragraph(Html::fixed("Red, but not in this list: 0."));
        }
        [
            fold(
                words(format!("Red, but not in this list: {}", number(folded.len()))),
                rows(lines, folded.len()),
            ),
            soft(words(format!("{}.", kinds.join(", ")))),
        ]
        .into()
    }

    fn flaky(&self, flaky: Option<&Flaky>) -> Html {
        let Some(f) = flaky else {
            // says-none: the place of the note was read.
            return Html::fixed("there is no note");
        };
        let mut out = words(format!("{}. ", number(f.tests.len())));
        let tests = f
            .tests
            .iter()
            .map(|(test, run)| [said(test), Html::fixed(" in "), self.run_link(*run)].into());
        out.push(listed(tests));
        out.push(unread(&f.unread));
        out
    }

    fn what_waits(&self, facts: &Facts) -> Html {
        let runs = facts.runs.as_deref();
        section(
            "waits",
            "What waits",
            [
                known(&facts.roadmap, |w| self.waiting(w, runs)),
                labelled("CI jobs without a machine: ", known(&facts.going, |g| without_machine(g))),
                paragraph(Html::fixed("This page can't say whether an agent is idle.")),
            ],
        )
    }

    fn waiting(&self, waiting: &Waiting, runs: Result<&[Run], &Safe>) -> Html {
        let Waiting {
            broken,
            for_you,
            building,
            review,
            landing,
        } = waiting;
        let mut out = Html::new();
        if let Some(why) = broken {
            let since = Html::fixed(". This is the last committed version.");
            out.push(paragraph([mark("bad", "broken file"), Html::fixed(" "), said(why), since]));
        }
        for (name, entries) in [
            ("For you", for_you),
            ("Building", building),
            ("In review", review),
            ("Landing", landing),
        ] {
            out.push(heading("h3", format!("{name} ({})", entries.len())));
            let entries = entries.iter().map(|e| self.entry(e, runs));
            // says-none: the roadmap was read.
            out.push(list(entries, FIRST, "Nothing."));
        }
        out
    }

    fn entry(&self, e: &Entry, runs: Result<&[Run], &Safe>) -> Html {
        let mut title: Html = [words(format!("{} ", e.id)), said(&e.title)].into();
        if let Some(hours) = e.hours {
            title.push(words(format!(", about {hours} h of work")));
        }
        let mut out = paragraph(title);
        out.push(e.branches.iter().map(|b| self.branch(b, runs)).collect::<Html>());
        if let Some(note) = &e.note {
            out.push(soft([Html::fixed("Next: "), said(note)]));
        }
        out
    }

    fn branch(&self, b: &EntryBranch, runs: Result<&[Run], &Safe>) -> Html {
        if b.elsewhere {
            return soft([said(&b.name), Html::fixed(": in another repository, whose server nobody asked")]);
        }
        let commit = known(&b.last, |at| match at {
            Some(at) => words(self.when(*at)),
            // says-none: git compared the branch with main.
            None => Html::fixed("none that is not on main"),
        });
        let run = match runs {
            Err(why) => not_known(why),
            Ok(runs) => match runs.iter().find(|r| branch(&r.place) == Some(&b.name)) {
                Some(r) => [self.run_link(r.id), Html::fixed(" "), self.how(r)].into(),
                None => self.no_run(runs),
            },
        };
        soft([
            said(&b.name),
            Html::fixed(": last commit: "),
            commit,
            Html::fixed(", last CI run: "),
            run,
        ])
    }

    /// What is said of a branch that no run names: a run without a known branch may be one of it.
    fn no_run(&self, runs: &[Run]) -> Html {
        let unknown = runs.iter().filter(|r| matches!(r.place, Place::NotKnown(_)));
        let unknown = listed(unknown.map(|r| self.run_link(r.id)));
        if unknown.is_empty() {
            // says-none: every run of these days was read, and each names its branch.
            return words(format!("none in {DAYS} days"));
        }
        [
            not_known(&"it may be a run without a known branch".into()),
            Html::fixed(": "),
            unknown,
        ]
        .into()
    }

    fn ci_time(&self, landings: &Known<Landings>) -> Html {
        let landings = match landings {
            Err(why) => return section("time", "CI time of landings", [not_known(why)]),
            Ok(landings) => landings,
        };
        let landed = landings.ended.iter().filter(|l| l.end == LandingEnd::Landed).count();
        // conformance: dropped-error — the line of the landing says why its length is not known
        let took = |l: &Landing| l.ci.as_ref().ok()?.as_ref()?.length.as_ref().ok().copied();
        let longest = bars(&landings.ended).filter_map(took).max().unwrap_or(0).max(1);
        let lines = bars(&landings.ended).map(|l| {
            // says-none: a class of the look and no sentence.
            let none = |why: Html| Html::element("span", &[(Attribute::Class, "none soft")], why);
            let mut line: Html = words(self.when(l.at));
            match &l.ci {
                Err(why) => line.push(none([Html::fixed("CI run: "), not_known(why)].into())),
                Ok(None) => line.push(none(Html::fixed("no CI run of its own"))),
                Ok(Some(ci)) => match &ci.length {
                    Err(why) => line.push(none([Html::fixed("length: "), not_known(why)].into())),
                    Ok(t) => {
                        let wide = format!("width: {}%", (*t).max(0) * 100 / longest);
                        let bar = [(Attribute::Class, "bar"), (Attribute::Style, &wide)];
                        let number = |text| Html::element("span", &[(Attribute::Class, "number")], words(text));
                        line.push([
                            Html::element("div", &[], Html::element("div", &bar, Html::new())),
                            number(length(*t)),
                        ]);
                        line.push(match &ci.jobs {
                            Ok(n) => number(count(*n, "job", "jobs")),
                            Err(why) => none([Html::fixed("jobs: "), not_known(why)].into()),
                        });
                    }
                },
            }
            line
        });
        // says-none: the lines that could not be read stand behind it.
        let lines = list(lines, BARS, "No branch landed in what was read of the record.");
        let mut out = Html::element("div", &[(Attribute::Class, "bars")], lines);
        out.push(unread_line(&landings.unread));
        section("time", &newest("CI time of landings", BARS, Some(landed)), [out])
    }

    /// A run by its number, its workflow and what it ran on. All of it is the link, so that a thumb hits it.
    fn run_name(&self, id: u64, workflow: &Safe, place: &Place) -> Html {
        let of = match place {
            Place::Branch(b) => said(b),
            Place::Trial(b) => [Html::fixed("trial of "), said(b)].into(),
            Place::Tag(t) => [Html::fixed("tag "), said(t)].into(),
            Place::NotKnown(why) => [Html::fixed("branch "), not_known(why)].into(),
        };
        let name = [words(format!("{id} ")), said(workflow), Html::fixed(", "), of];
        Html::link(&self.run_address(id), Html::element("span", &[], name))
    }

    fn name_of(&self, r: &Run) -> Html {
        self.run_name(r.id, &r.workflow, &r.place)
    }

    /// How a run ended, and that it ran only a part when it did.
    fn how(&self, r: &Run) -> Html {
        let mut out = state(&r.state);
        match r.part {
            Part::Full => {}
            Part::Narrowed => out.push(Html::fixed(" only what its branch changed")),
            Part::Since(of) => out.push(words(format!(" only the failed jobs of {of}"))),
            Part::Some => out.push(Html::fixed(" only some tests")),
        }
        out
    }

    fn run_link(&self, id: u64) -> Html {
        Html::link(&self.run_address(id), words(id.to_string()))
    }

    /// The page of a run: the one place that knows where it is.
    fn run_address(&self, id: u64) -> String {
        let Server { address, repo } = self.server;
        format!("{}/{repo}/actions/runs/{id}", address.as_str().trim_end_matches('/'))
    }

    fn at(&self, at: Micros) -> Html {
        words(format!(" {}", self.when(at)))
    }

    /// A moment in local time: `25 Dec 22:10`.
    fn when(&self, at: Micros) -> String {
        let local = at.saturating_add(self.offset.saturating_mul(SECOND));
        jiff::Timestamp::from_microsecond(local)
            .map_or_else(|_| "a time outside the calendar".into(), |t| t.strftime("%-d %b %H:%M").to_string())
    }
}

/// A failed job.
fn job(j: &RedJob) -> Html {
    let RedJob {
        name,
        step,
        error,
        failed,
        flaky,
        tests_cut,
        seen_before,
        cause,
    } = j;
    let place = [said(name), Html::fixed(", step "), known(step, said)];
    let mut out = paragraph(place);
    out.push(paragraph([Html::fixed("First error: "), known(error, said)]));
    for (label, tests) in [("Failed: ", failed), ("Flaky: ", flaky)] {
        if !tests.is_empty() {
            out.push(paragraph([Html::fixed(label), listed(tests.iter().map(said))]));
        }
    }
    if let Some(why) = tests_cut {
        out.push(paragraph([Html::fixed("Whether more tests failed: "), not_known(why)]));
    }
    // The sentence of the reader begins with these words itself.
    out.push(soft(match seen_before {
        Ok(line) => said(line),
        Err(why) => [Html::fixed("Whether it was seen before: "), not_known(why)].into(),
    }));
    out.push(soft(match cause {
        Cause::Machine(text) => [Html::fixed("Cause: a fault of the machines, "), said(text)].into(),
        // says-none: its log was read as a whole.
        Cause::NoFaultFound => Html::fixed("No fault of the machines in its log."),
        Cause::NotKnown(why) => [Html::fixed("Cause: "), not_known(why)].into(),
    }));
    out
}

fn mentioned(m: &Mentions) -> Html {
    let Mentions {
        entries,
        notes,
        commits,
        unread: not,
    } = m;
    let mut places: Vec<Html> = Vec::new();
    places.extend(entries.iter().map(|id| words(format!("entry {id}"))));
    places.extend(notes.iter().map(|n| [Html::fixed("note "), said(n)].into()));
    places.extend(
        commits
            .iter()
            .map(|(id, subject)| [Html::fixed("commit "), said(id), Html::fixed(" "), said(subject)].into()),
    );
    if places.is_empty() && not.is_empty() {
        // says-none: every place was searched.
        return Html::fixed("no entry, note or commit");
    }
    [listed(places.into_iter()), unread(not)].into()
}

fn today(t: &Today) -> Html {
    let Today {
        ended,
        not_zero,
        hung,
        no_end,
        unread: not,
    } = t;
    let ends = format!(
        // says-none: the logs were read, and those that were not are counted behind it.
        "{} ended, {} of them with an error code; many tests do that on purpose. {} stopped because nothing moved. {} no end written. ",
        count(*ended, "command", "commands"),
        number(*not_zero),
        number(*hung),
        count(*no_end, "log has", "logs have"),
    );
    [paragraph([words(ends), unread(not)])].into()
}

fn without_machine(going: &[Going]) -> Html {
    let jobs = || going.iter().filter_map(|g| g.jobs.as_ref().ok());
    let waiting: usize = jobs().map(|j| j.waiting.len()).sum();
    let unread = going.len() - jobs().count();
    if unread == 0 {
        return words(number(waiting));
    }
    let of = count(unread, "run that goes on", "runs that go on");
    let read = format!("; {} without those of {of}", number(waiting));
    [not_known(&"the jobs of a run could not be read".into()), words(read)].into()
}

/// A run's state in a word, with a colour beside it.
fn state(state: &RunState) -> Html {
    match state {
        RunState::Going => mark("plain", "goes on"),
        RunState::Green => mark("good", "green"),
        RunState::Red => mark("bad", "red"),
        RunState::Cancelled => mark("plain", "cancelled"),
        RunState::Skipped => mark("plain", "left out"),
        RunState::Unknown(word) => {
            let said = [Html::fixed("ended with an unknown word: "), said(word)];
            Html::element("span", &[(Attribute::Class, "mark bad")], said)
        }
    }
}

/// A value, or why it is not known.
fn known<T>(value: &Known<T>, show: impl FnOnce(&T) -> Html) -> Html {
    match value {
        Ok(v) => show(v),
        Err(why) => not_known(why),
    }
}

/// The mark of every value that is not known; the head counts it.
const NOT_KNOWN: &str = "<span class=\"mark you\">not known</span>";
/// Why something is not known that should have been asked for and is not in the facts.
const NOT_READ: &str = "it was not read";

fn not_known(why: &Safe) -> Html {
    [Html::fixed(NOT_KNOWN), Html::fixed(": "), said(why)].into()
}

/// How complete the page is, in one sentence with one sum. It says that all was read only when no value is missing either.
fn how_much_was_read(facts: &Facts, missing: usize) -> Html {
    let all = sources(facts).len();
    let not: Vec<&str> = not_read(facts).into_iter().map(|(name, _)| name).collect();
    if not.is_empty() && missing == 0 {
        // says-none: the head has counted the marks of what is not known.
        return words(format!("All {all} sources were read, and no value is missing."));
    }
    let values = format!("{} not known", count(missing, "value", "values"));
    if not.len() == all {
        // says-none: every source gave its reason.
        return [mark("bad", "Nothing could be read"), words(format!(" {values}."))].into();
    }
    let look = if not.is_empty() { "you" } else { "bad" };
    let mut out = mark(look, format!("{} of {all} sources read, {values}", all - not.len()));
    if !not.is_empty() {
        out.push(words(format!(" Not read: {}.", not.join(", "))));
    }
    out
}

/// A text from outside. `bdi` keeps one that is written from right to left from turning the words around it.
fn said(text: &Safe) -> Html {
    Html::element("bdi", &[], Html::text(text.as_str()))
}

/// Words and numbers of ours.
fn words(text: impl AsRef<str>) -> Html {
    Html::text(text.as_ref())
}

fn mark(look: &'static str, text: impl AsRef<str>) -> Html {
    Html::element("span", &[(Attribute::Class, &format!("mark {look}"))], words(text))
}

fn paragraph(inner: impl Into<Html>) -> Html {
    [Html::element("div", &[(Attribute::Class, "line")], inner), Html::fixed("\n")].into()
}

fn soft(inner: impl Into<Html>) -> Html {
    [Html::element("div", &[(Attribute::Class, "soft")], inner), Html::fixed("\n")].into()
}

fn labelled(label: &'static str, value: Html) -> Html {
    paragraph([Html::fixed(label), value])
}

fn heading(level: &'static str, text: String) -> Html {
    [Html::element(level, &[], words(text)), Html::fixed("\n")].into()
}

/// `Landings, newest 5 of 38`: the total stands there when the list is shorter, and nowhere when it is not known.
fn newest(what: &str, most: usize, all: Option<usize>) -> String {
    match all {
        Some(all) if all > most => format!("{what}, newest {most} of {}", number(all)),
        Some(all) => format!("{what} ({all})"),
        None => what.into(),
    }
}

/// A part of the page; `id` is where the head's links jump to.
fn section(id: &'static str, title: &str, inner: impl Into<Html>) -> Html {
    let inner: Html = [Html::fixed("\n"), heading("h2", title.into()), inner.into()].into();
    [Html::element("section", &[(Attribute::Id, id)], inner), Html::fixed("\n")].into()
}

/// The things one behind the other: the first ones, and the others one tap away.
fn listed(items: impl Iterator<Item = Html>) -> Html {
    folding(items, FIRST, |all| {
        let mut out = Html::new();
        for (i, item) in all.into_iter().enumerate() {
            if i > 0 {
                out.push(Html::fixed("; "));
            }
            out.push(item);
        }
        [out]
    })
}

/// The rows of a list, or `none` when it was read and nothing is in it.
fn list(items: impl Iterator<Item = Html>, most: usize, none: &'static str) -> Html {
    let rows = rows(items, most);
    if rows.is_empty() { soft(Html::fixed(none)) } else { rows }
}

fn rows(items: impl Iterator<Item = Html>, most: usize) -> Html {
    let row = |item| [Html::element("li", &[], [Html::fixed("\n"), item]), Html::fixed("\n")].into();
    folding(items, most, |all| {
        let rows: Html = all.into_iter().map(row).collect();
        [Html::element("ul", &[], [Html::fixed("\n"), rows]), Html::fixed("\n")]
    })
}

/// The first `most` of `items` put together by `wrap`, and the others the same way in a fold.
fn folding<W: IntoIterator<Item = Html>>(items: impl Iterator<Item = Html>, most: usize, wrap: impl Fn(Vec<Html>) -> W) -> Html {
    let mut first: Vec<Html> = items.collect();
    let rest = first.split_off(first.len().min(most));
    let mut out = Html::new();
    if !first.is_empty() {
        out.push(wrap(first).into_iter().collect::<Html>());
    }
    if !rest.is_empty() {
        let summary = words(format!("{} more", number(rest.len())));
        out.push(fold(summary, wrap(rest).into_iter().collect()));
    }
    out
}

/// A part that a tap opens.
fn fold(summary: Html, inner: Html) -> Html {
    let summary = Html::element("summary", &[], summary);
    [
        Html::element("details", &[], [summary, Html::fixed("\n"), inner]),
        Html::fixed("\n"),
    ]
    .into()
}

/// What of a source could not be read, behind what was.
fn unread(what: &[Safe]) -> Html {
    if what.is_empty() {
        return Html::new();
    }
    [Html::fixed(" "), listed(what.iter().map(not_known))].into()
}

fn unread_line(what: &[Safe]) -> Html {
    if what.is_empty() { Html::new() } else { soft(unread(what)) }
}

/// A moment as a program reads it.
fn moment(at: Micros) -> String {
    jiff::Timestamp::from_microsecond(at).map_or_else(|_| String::new(), |t| t.to_string())
}

/// `UTC+8` or `UTC-3:30`.
fn zone(offset: i64) -> String {
    let sign = if offset < 0 { '-' } else { '+' };
    let minutes = offset.unsigned_abs() / 60;
    match minutes % 60 {
        0 => format!("UTC{sign}{}", minutes / 60),
        m => format!("UTC{sign}{}:{m:02}", minutes / 60),
    }
}

/// How long it took: `42 s`, `10.9 min`, `2 h 05 min`.
fn length(took: Micros) -> String {
    match took.max(0) {
        t @ ..MINUTE => format!("{} s", t / SECOND),
        t @ ..HOUR => format!("{}.{} min", t / MINUTE, t % MINUTE / (MINUTE / 10)),
        t => format!("{} h {:02} min", t / HOUR, t % HOUR / MINUTE),
    }
}

/// `n` with its thousands apart: `8,877`.
fn number(n: usize) -> String {
    let digits = n.to_string();
    let mut out = String::new();
    for (i, c) in digits.chars().enumerate() {
        if i > 0 && (digits.len() - i).is_multiple_of(3) {
            out.push(',');
        }
        out.push(c);
    }
    out
}

fn count(n: usize, one: &str, many: &str) -> String {
    format!("{} {}", number(n), if n == 1 { one } else { many })
}

#[cfg(test)]
#[path = "page_tests.rs"]
mod tests;
