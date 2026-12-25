// ci-runs-reader: writes the address of a run's web page into a link; it asks no server
//! The page of `./dev overview`, pure: from [`Facts`] alone to one HTML file for a phone.
//!
//! - What is not known stands in its own place with its reason; nothing else on the page gets shorter by it.
//! - A list shows its first lines and folds the others: nothing that was read is left out.
//! - A text from outside is a [`Safe`] and gets onto the page through [`said`] only, which sets it apart from the words around it.

use super::facts::{
    Cause, Commands, Entry, Errors, Facts, Flaky, Going, Known, Landing, LandingEnd, LandingNow, Landings, Mentions, Night, RedJob, Run,
    RunState, Server, Today, Waiting,
};
use super::open::{Folded, MOST_READ, OpenRun, RedRuns, open_errors};
use crate::runs::model::Micros;
use devkit_roadmap::{Frame, Html, Script};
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
const DAY: Micros = 24 * HOUR;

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

/// The whole file.
pub fn page(facts: &Facts) -> String {
    let show = Show {
        now: facts.now,
        offset: facts.offset,
        server: &facts.server,
    };
    let sorted = facts.runs.as_ref().map(|runs| open_errors(runs));
    let main = [
        show.what_ran(facts),
        show.errors(facts, &sorted),
        show.what_waits(facts),
        show.ci_time(&facts.landings),
    ];
    let fetched = known(&facts.fetched, |at| words(format!("{} ago", ago(facts.now, *at))));
    let footer = [Html::fixed("The view of git on the server is from: "), fetched, Html::fixed(".")];
    FRAME.page(&show.head(facts), &main.into(), &footer.into())
}

/// The sources that could not be read, each with its reason. The page's head names them; the command prints them too.
pub fn not_read(facts: &Facts) -> Vec<(&'static str, &Safe)> {
    let reason = |(name, read)| match read {
        Read::Not(why) => Some((name, why)),
        Read::Whole | Read::Partly => None,
    };
    sources(facts).into_iter().filter_map(reason).collect()
}

/// The sources of which a part could not be read. The place of the value says which part.
pub fn read_in_part(facts: &Facts) -> Vec<&'static str> {
    let partly = |(name, read)| matches!(read, Read::Partly).then_some(name);
    sources(facts).into_iter().filter_map(partly).collect()
}

/// How a source was read.
enum Read<'a> {
    Whole,
    /// A part of it could not be read; the place of the value says which.
    Partly,
    /// It could not, and why.
    Not(&'a Safe),
}

fn read<'a, T>(source: &'a Known<T>, partly: impl Fn(&T) -> bool) -> Read<'a> {
    match source {
        Ok(v) if partly(v) => Read::Partly,
        Ok(_) => Read::Whole,
        Err(why) => Read::Not(why),
    }
}

/// Every source of the page and how it was read.
fn sources(facts: &Facts) -> Vec<(&'static str, Read<'_>)> {
    // Without `..`: a new source does not compile until it is counted here.
    let Facts {
        now: _,
        offset: _,
        server: _,
        fetched,
        runs,
        lengths,
        going,
        commands,
        landing,
        landings,
        nightly,
        today,
        errors,
        mentions,
        flaky,
        roadmap,
    } = facts;
    // Asked run by run: without the runs nothing of it was asked.
    let of_runs = |partly: &dyn Fn() -> bool| read(runs, |_| partly());
    let unread_branch = |w: &Waiting| {
        let entries = [&w.building, &w.review, &w.landing].into_iter().flatten();
        entries.flat_map(|e| &e.branches).any(|b| b.last.is_err())
    };
    vec![
        ("the CI runs", read(runs, |_| false)),
        (
            "which commits are on main",
            of_runs(&|| runs.iter().flatten().any(|r| r.on_main.is_err())),
        ),
        ("the lengths of runs", of_runs(&|| lengths.values().any(|l| l.is_err()))),
        ("the CI runs that go on", read(going, |g| g.iter().any(|g| g.jobs.is_err()))),
        ("the commands that run on this Mac", read(commands, |c| !c.unread.is_empty())),
        ("the landing that runs", read(landing, |_| false)),
        ("the landings", read(landings, |l| !l.unread.is_empty())),
        ("the nightly", read(nightly, |_| false)),
        ("the logs of this Mac", read(today, |t| !t.unread.is_empty())),
        ("the logs of the red runs", of_runs(&|| errors.values().any(|e| e.is_err()))),
        (
            "where the red runs are mentioned",
            of_runs(&|| mentions.values().any(|m| !m.unread.is_empty())),
        ),
        (
            "the note of flaky tests",
            read(flaky, |f| f.as_ref().is_some_and(|f| !f.unread.is_empty())),
        ),
        ("the roadmap", read(roadmap, |w| w.broken.is_some() || unread_branch(w))),
        ("when git read the server", read(fetched, |_| false)),
    ]
}

/// What every part of the page needs to say when and to link a run.
struct Show<'a> {
    now: Micros,
    offset: i64,
    server: &'a Server,
}

impl Show<'_> {
    fn head(&self, facts: &Facts) -> Html {
        let made = [("id", "made"), ("datetime", &moment(self.now))];
        let mut out: Html = [
            Html::fixed("<h1>Work now</h1>\n<p>Made "),
            Html::element("time", &made, words(self.when(self.now))),
            words(format!(" ({})", zone(self.offset))),
            Html::fixed("<span id=\"age\"></span></p>\n"),
        ]
        .into();
        let all = sources(facts).len();
        let not: Vec<&str> = not_read(facts).into_iter().map(|(name, _)| name).collect();
        let partly = read_in_part(facts);
        let mut line = Html::new();
        if !not.is_empty() {
            line.push(mark("bad", format!("{} of {} sources could not be read", not.len(), all)));
            line.push(words(format!(" {}. ", not.join(", "))));
        }
        if !partly.is_empty() {
            line.push(mark("you", "Read only in part"));
            line.push(words(format!(" {}. ", partly.join(", "))));
        }
        if line.is_empty() {
            line = words(format!("All {all} sources were read."));
        }
        out.push(paragraph(line));
        out
    }

    fn what_ran(&self, facts: &Facts) -> Html {
        let runs = known(&facts.runs, |runs| self.runs(runs, &facts.lengths));
        let landing = known(&facts.landing, |l| self.landing_now(l.as_ref()));
        section(
            "What ran",
            [
                Html::fixed("<h3>Now</h3>\n"),
                known(&facts.going, |g| self.going(g)),
                labelled("This Mac: ", known(&facts.commands, |c| self.commands(c))),
                labelled("Landing: ", landing),
                heading("h3", format!("Landings, newest {LANDINGS}")),
                known(&facts.landings, |l| self.landings(l)),
                heading("h3", format!("CI runs, newest {RUNS}")),
                runs,
                Html::fixed("<h3>Nightly</h3>\n"),
                known(&facts.nightly, |n| self.nightly(n.as_ref())),
                Html::fixed("<h3>This Mac since midnight</h3>\n"),
                known(&facts.today, today),
            ],
        )
    }

    fn going(&self, going: &[Going]) -> Html {
        let rows = going.iter().map(|g| {
            let mut out = paragraph([self.run_name(g.id, &g.workflow, &g.branch)]);
            out.push(soft(known(&g.jobs, |j| {
                let running = j.running.iter().map(|(name, start)| {
                    let since = known(start, |s| words(length(self.now - s)));
                    [said(name), Html::fixed(" for "), since].into()
                });
                let mut line = words(format!("{} of {} over. ", j.over, count(j.all, "job", "jobs")));
                line.push(listed(running));
                if !j.waiting.is_empty() {
                    line.push(Html::fixed(". Without a machine: "));
                    line.push(listed(j.waiting.iter().map(said)));
                }
                line
            })));
            out
        });
        // says-none: the list of the runs that go on was read.
        list(rows, FIRST, "No CI run goes on.")
    }

    fn commands(&self, commands: &Commands) -> Html {
        let running = commands.running.iter().map(|(who, what, start)| {
            let since = words(format!(", for {}: ", length(self.now - start)));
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
        let mut out: Html = [said(&l.id), Html::fixed(" ")].into();
        if l.steps.is_empty() {
            out.push(Html::fixed("is between two steps"));
        }
        out.push(listed(l.steps.iter().map(|(step, branch, start)| {
            let since = words(format!(" for {}", length(self.now - start)));
            [said(step), Html::fixed(" of "), said(branch), since].into()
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
                    let word = Html::element("span", &[("class", "mark bad")], said(word));
                    out.push(paragraph([said(&l.branch), Html::fixed(" "), word, self.at(l.at)]));
                    out.push(soft(known(why, |(step, text)| {
                        [Html::fixed("at "), said(step), Html::fixed(": "), said(text)].into()
                    })));
                }
            }
            let ci = known(&l.ci, |ci| match ci {
                // says-none: the record of this landing was read.
                None => Html::fixed("It came to no CI run"),
                Some(ci) => {
                    let took = known(&ci.length, |t| words(length(*t)));
                    [Html::fixed("CI run "), self.run_link(ci.run), Html::fixed(": "), took].into()
                }
            });
            out.push(soft([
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
                Some(took) => known(took, |t| words(length(*t))),
                None => Html::fixed("its length was not read"),
            };
            paragraph([
                self.run_name(r.id, &r.workflow, &r.branch),
                Html::fixed(" "),
                state(&r.state),
                Html::fixed(" "),
                took,
            ])
        });
        // says-none: the runs were read.
        list(rows, RUNS, "No CI run ended in these days.")
    }

    fn nightly(&self, night: Option<&Night>) -> Html {
        let Some(n) = night else {
            return paragraph([
                mark("you", "not known"),
                // says-none: the nightlies were read.
                Html::fixed(" No nightly was found that measured something."),
            ]);
        };
        let state = match (n.red.is_empty(), n.not_tested.is_empty()) {
            (false, _) => mark("bad", "red"),
            (true, false) => mark("you", "not tested whole"),
            (true, true) => mark("good", "green"),
        };
        let made = known(&n.made, |at| words(self.when(*at)));
        let mut out = paragraph([state, Html::fixed(" run "), self.run_link(n.run), Html::fixed(", "), made]);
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
            Err(why) => return section("Errors still open", [not_known(why), flaky]),
            Ok(red) => red,
        };
        let all = facts.runs.as_ref().map_or(0, Vec::len);
        let open = red.open.iter().enumerate().map(|(i, o)| self.open_run(i, o, facts));
        let mut out: Html = [
            soft(words(format!("Of {} in the last {DAYS} days", count(all, "CI run", "CI runs")))),
            // says-none: every run of these days was read.
            list(open, red.open.len(), "No red run is open."),
        ]
        .into();
        out.push(self.folded(&red.folded));
        out.push(flaky);
        section(&format!("Errors still open ({})", red.open.len()), [out])
    }

    fn open_run(&self, place: usize, open: &OpenRun<'_>, facts: &Facts) -> Html {
        let r = open.run;
        let by = if r.scheduled { ", by the schedule" } else { "" };
        let age = words(format!("{by}, {} ago", ago(self.now, r.made)));
        let name = Html::element("span", &[("class", "head")], self.run_name(r.id, &r.workflow, &r.branch));
        let mut head: Html = [name, age].into();
        if r.state != RunState::Red {
            head.push([Html::fixed(" "), state(&r.state)]);
        }
        let mut out = paragraph(head);
        if let Some(again) = open.again {
            let of = if again.of == r.id {
                Html::fixed("Its failed jobs are green in ")
            } else {
                [
                    Html::fixed("The failed jobs of "),
                    self.run_link(again.of),
                    Html::fixed(" are green in "),
                ]
                .into()
            };
            out.push(soft([of, self.run_link(again.green), Html::fixed(", the full run is missing.")]));
        }
        if let Err(why) = &r.on_main {
            out.push(soft([Html::fixed("Whether its commit is on main: "), not_known(why)]));
        }
        out.push(match facts.errors.get(&r.id) {
            Some(errors) => known(errors, |e| self.why_red(e)),
            None if place >= MOST_READ => soft(words(format!("Not read: only the newest {MOST_READ} are."))),
            None => soft(Html::fixed("Its errors were not read.")),
        });
        out.push(soft(match facts.mentions.get(&r.id) {
            Some(m) => mentioned(m),
            None => Html::fixed("Where it is mentioned was not looked up."),
        }));
        out
    }

    fn why_red(&self, errors: &Errors) -> Html {
        let mut out = Html::new();
        if errors.jobs.is_empty() {
            // says-none: the server gave the list of the jobs.
            out.push(soft(Html::fixed("The server lists no failed job, though the run is red.")));
        }
        let jobs = errors.jobs.iter().map(|j| Html::element("div", &[("class", "job")], job(j)));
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
                Folded::Green(_) => "followed by a green run",
                Folded::Red(_) => "followed by a red run",
                Folded::SomeGreen(_) => "followed by a green run of some tests",
                Folded::Measurement => "for a measurement",
                Folded::InstallerTrial => "for the trial of an installer",
                Folded::OnMain => "with the commit on main",
            };
            *kinds.entry(kind).or_default() += 1;
        }
        let kinds: Vec<String> = kinds.iter().map(|(kind, n)| format!("{} {kind}", number(*n))).collect();
        let lines = folded.iter().map(|(r, why)| {
            let why = match why {
                Folded::Green(by) => [Html::fixed("followed by green run "), self.run_link(*by)].into(),
                Folded::Red(by) => [Html::fixed("followed by red run "), self.run_link(*by)].into(),
                Folded::SomeGreen(by) => {
                    let which = Html::fixed(" is green; whether it was the same test is not known");
                    [Html::fixed("a newer run of some tests, "), self.run_link(*by), which].into()
                }
                Folded::Measurement => Html::fixed("its branch is only for a measurement"),
                Folded::InstallerTrial => Html::fixed("a trial of an installer"),
                Folded::OnMain => Html::fixed("its commit is on main now"),
            };
            let age = words(format!(", {} ago: ", ago(self.now, r.made)));
            soft([self.run_name(r.id, &r.workflow, &r.branch), age, why])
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
            return Html::fixed("there is no note.");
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
            "What waits",
            [
                known(&facts.roadmap, |w| self.waiting(w, runs)),
                labelled("CI jobs without a machine: ", known(&facts.going, |g| without_machine(g))),
                paragraph(Html::fixed("Not known: whether an agent is idle.")),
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
            title.push(words(format!(" \u{b7} {hours} h (e)")));
        }
        let mut out = paragraph(title);
        for b in &e.branches {
            let commit = known(&b.last, |at| match at {
                Some(at) => words(format!("last commit {}", self.when(*at))),
                // says-none: git compared the branch with main.
                None => Html::fixed("no commit that is not on main"),
            });
            let run = match runs {
                Err(why) => [Html::fixed("last CI run "), not_known(why)].into(),
                Ok(runs) => match runs.iter().find(|r| r.branch == b.name) {
                    Some(r) => [Html::fixed("last CI run "), self.run_link(r.id), Html::fixed(" "), state(&r.state)].into(),
                    // says-none: every run of these days was read.
                    None => words(format!("no CI run in {DAYS} days")),
                },
            };
            out.push(soft([said(&b.name), Html::fixed(": "), commit, Html::fixed(", "), run]));
        }
        if let Some(note) = &e.note {
            out.push(soft([Html::fixed("Next: "), said(note)]));
        }
        out
    }

    fn ci_time(&self, landings: &Known<Landings>) -> Html {
        let title = format!("CI time of landings, newest {BARS}");
        let landings = match landings {
            Err(why) => return section(&title, [not_known(why)]),
            Ok(landings) => landings,
        };
        let took = |l: &Landing| l.ci.as_ref().ok()?.as_ref()?.length.as_ref().ok().copied();
        let longest = bars(&landings.ended).filter_map(took).max().unwrap_or(0).max(1);
        let lines = bars(&landings.ended).map(|l| {
            // says-none: a class of the look and no sentence.
            let none = |why: Html| Html::element("span", &[("class", "none soft")], why);
            let mut line: Html = words(self.when(l.at));
            match &l.ci {
                Err(why) => line.push(none(not_known(why))),
                Ok(None) => line.push(none(Html::fixed("no CI run of its own"))),
                Ok(Some(ci)) => match &ci.length {
                    Err(why) => line.push(none(not_known(why))),
                    Ok(t) => {
                        let wide = format!("width: {}%", (*t).max(0) * 100 / longest);
                        let jobs = match &ci.jobs {
                            Ok(n) => words(count(*n, "job", "jobs")),
                            Err(_) => Html::fixed("jobs?"),
                        };
                        let number = [("class", "number")];
                        line.push([
                            Html::element("div", &[], Html::element("div", &[("class", "bar"), ("style", &wide)], Html::new())),
                            Html::element("span", &number, Html::link(&self.run_address(ci.run), words(length(*t)))),
                            Html::element("span", &number, jobs),
                        ]);
                    }
                },
            }
            line
        });
        // says-none: the lines that could not be read stand behind it.
        let lines = list(lines, BARS, "No branch landed in what was read of the record.");
        let mut out = Html::element("div", &[("class", "bars")], lines);
        out.push(unread_line(&landings.unread));
        section(&title, [out])
    }

    /// A run by its number, its workflow and its branch.
    fn run_name(&self, id: u64, workflow: &Safe, branch: &Safe) -> Html {
        let mut out: Html = [self.run_link(id), Html::fixed(" "), said(workflow), Html::fixed(", ")].into();
        out.push(if branch.as_str().is_empty() {
            Html::fixed("a tag")
        } else {
            said(branch)
        });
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
        out.push(paragraph([Html::fixed("More tests may have failed: "), said(why)]));
    }
    out.push(soft([Html::fixed("Seen before: "), said(seen_before)]));
    out.push(soft(match cause {
        Cause::Machine(text) => [Html::fixed("Cause: a fault of the machines, "), said(text)],
        Cause::NotKnown(why) => [Html::fixed("Cause: not known, "), said(why)],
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
    let mut out = if !places.is_empty() {
        [Html::fixed("Mentioned in "), listed(places.into_iter())].into()
    } else if not.is_empty() {
        // says-none: every place was searched.
        Html::fixed("Mentioned in no entry, note or commit.")
    } else {
        Html::fixed("Where it is mentioned is not known.")
    };
    out.push(unread(not));
    out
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
        "{} ended, {} of them not with 0, {} hung. {} no end written. ",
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
    let more = match unread {
        0 => String::new(),
        n => format!(" at least; the jobs of {} could not be read", count(n, "run", "runs")),
    };
    words(format!("{}{more}.", number(waiting)))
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
            Html::element("span", &[("class", "mark bad")], said)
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

fn not_known(why: &Safe) -> Html {
    [mark("you", "not known"), Html::fixed(" "), said(why)].into()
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
    Html::element("span", &[("class", &format!("mark {look}"))], words(text))
}

fn paragraph(inner: impl Into<Html>) -> Html {
    [Html::element("div", &[("class", "line")], inner), Html::fixed("\n")].into()
}

fn soft(inner: impl Into<Html>) -> Html {
    [Html::element("div", &[("class", "soft")], inner), Html::fixed("\n")].into()
}

fn labelled(label: &'static str, value: Html) -> Html {
    paragraph([Html::fixed(label), value])
}

fn heading(level: &'static str, text: String) -> Html {
    [Html::element(level, &[], words(text)), Html::fixed("\n")].into()
}

fn section(title: &str, inner: impl Into<Html>) -> Html {
    let inner: Html = [Html::fixed("\n"), heading("h2", title.into()), inner.into()].into();
    [Html::element("section", &[], inner), Html::fixed("\n")].into()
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
    let n = mark("you", format!("{} could not be read", number(what.len())));
    [Html::fixed(" "), n, Html::fixed(" "), listed(what.iter().map(said))].into()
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

/// How long ago: `4 min`, `3 h`, `2 d`.
fn ago(now: Micros, at: Micros) -> String {
    match (now - at).max(0) {
        t @ ..HOUR => format!("{} min", t / MINUTE),
        t @ ..DAY => format!("{} h", t / HOUR),
        t => format!("{} d", t / DAY),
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
