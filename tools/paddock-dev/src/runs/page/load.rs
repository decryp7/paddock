//! How busy the machines were, what the programs of a job did, and what the jobs warned of.

use super::super::report::{CacheUse, Curve, JobAt, JobLoad, Load, Program, Report, Used, Warned, look};
use super::head::name_of;
use super::{folded, list, not_known, paragraph, with, words};
use crate::runs::warnings::OTHERS;
use crate::shown::{Known, Shown, count, length, number, said};
use devkit_roadmap::{Attribute, Html};

/// A time without any movement that is shorter than this is not worth a line.
const QUIET: i64 = 60_000_000;
/// So many warnings are shown; the rest is counted.
const MOST: usize = 30;
/// Of a warning, so many jobs are named.
const JOBS: usize = 4;

/// Hundredths of a processor in words: `3.9`, `12`.
fn processors(hundredths: u64) -> String {
    match (hundredths / 100, hundredths % 100 / 10) {
        (whole, 0) => whole.to_string(),
        (whole @ ..10, tenth) => format!("{whole}.{tenth}"),
        (whole, _) => whole.to_string(),
    }
}

/// The curve of a machine, as something that is as wide as the time it is about. Where nobody looked it has a gap.
pub fn curve(of: &Curve, style: &str) -> Html {
    let all = of.all.as_ref().map_or(of.most, |all| *all).max(1);
    let long = (of.to - of.from).max(1);
    let mut points = String::from("0% 100%");
    let mut before = 100;
    let end = i64::try_from(of.busy.len()).unwrap_or(i64::MAX);
    // A corner only where the height changes
    for (n, value) in (0i64..).zip(of.busy.iter().map(|v| v.unwrap_or(0)).chain([0])) {
        let high = i64::try_from(100 - (value * 100 / all).min(100)).unwrap_or(0);
        if high != before || n == end {
            let at = (n * of.every).min(long) * 10_000 / long;
            for high in [before, high] {
                points.push_str(&format!(",{}.{:02}% {high}%", at / 100, at % 100));
            }
            before = high;
        }
    }
    let style = format!("{style};clip-path:polygon({points})");
    Html::element("i", &[(Attribute::Class, "bar busy"), (Attribute::Style, &style)], Html::new())
}

/// The numbers beside the curve.
pub fn most(of: &Curve) -> Html {
    let most = processors(of.most);
    match &of.all {
        Ok(all) => words(format!("up to {most} of {}", processors(*all))),
        // The curve is then as high as its own highest value, and the line says so
        Err(why) => [words(format!("up to {most}; how many it has is ")), not_known(why)].into(),
    }
}

/// What the programs of a job did, one line each.
pub fn lines(of: &JobLoad) -> Vec<Html> {
    match &of.did {
        Ok(did) => did_lines(did),
        Err(why) => vec![nothing(why)],
    }
}

fn nothing(why: &Shown) -> Html {
    [words("What its programs did is "), not_known(why)].into()
}

fn did_lines(did: &Used) -> Vec<Html> {
    // Without `..`: a new field does not compile until it is shown here.
    let Used {
        own,
        busy,
        least_free,
        quiet,
        programs,
        cache,
        killed,
    } = did;
    let mut out: Vec<Html> = Vec::new();
    out.extend(killed.iter().map(said));
    if let (Err(why), Err(b), Err(l), Err(q), Err(p)) = (own, busy, least_free, quiet, programs)
        && [b, l, q, p].iter().all(|other| *other == why)
    {
        // One reason for all of them stands once.
        out.push(nothing(why));
        out.extend(cached(cache));
        return out;
    }
    match own {
        Ok(Some(own)) => out.push(words(format!("Its programs used {} processors on average.", processors(*own)))),
        Ok(None) => {}
        Err(why) => out.push([words("How many processors it used is "), not_known(why)].into()),
    }
    match busy {
        Ok(Some(b)) => out.push(words(format!(
            "With everything on it, the machine had {} busy. This was looked at for {}.",
            processors(b.all),
            length(b.seen)
        ))),
        Ok(None) => out.push(words("Its steps were too short to look how busy the machine was.")),
        Err(why) => out.push([words("How busy the machine was is "), not_known(why)].into()),
    }
    match least_free {
        Ok(Some(bytes)) => out.push(words(format!(
            "At least {} of memory stayed free.",
            crate::runs::programs::size(*bytes)
        ))),
        Ok(None) => {}
        Err(why) => out.push([words("How much memory stayed free is "), not_known(why)].into()),
    }
    match quiet {
        Ok(Some(q)) if q.long >= QUIET => out.push(
            [
                words(format!("For {} nothing moved in the step ", length(q.long))),
                super::time::step(&q.step),
                words(": no output, no processor time, nothing read or written."),
            ]
            .into(),
        ),
        Ok(_) => {}
        Err(why) => out.push([words("The longest time in which nothing moved is "), not_known(why)].into()),
    }
    match programs {
        Ok(all) if all.is_empty() => {}
        Ok(all) => {
            let times = |count: u64| count_of(count, "time", "times");
            // Those without a time come after them, each with its reason
            let told = all.iter().filter_map(|p| Some((p, p.took.as_ref().ok()?)));
            let mut line = Html::new();
            for (n, (p, took)) in told.enumerate() {
                let before = if n == 0 {
                    "The most processor time, with what they started: "
                } else {
                    ", "
                };
                line.push([words(before), name(p), words(format!(" ({}) {}", times(p.count), length(*took)))]);
            }
            // Most jobs have some: a mark at each would hide what is really missing.
            for (p, why) in all.iter().filter_map(|p| Some((p, p.took.as_ref().err()?))) {
                let before = if line == Html::new() { "" } else { ". " };
                line.push([
                    words(before),
                    words("Without a time: "),
                    name(p),
                    words(format!(" ({}, ", times(p.count))),
                    said(why),
                    words(")"),
                ]);
            }
            line.push(words("."));
            out.push(line);
        }
        Err(why) => out.push([words("Which programs took the most processor time is "), not_known(why)].into()),
    }
    out.extend(cached(cache));
    out
}

fn cached(cache: &Known<Option<CacheUse>>) -> Option<Html> {
    match cache {
        Ok(cache) => cache.as_ref().and_then(cache_line),
        Err(why) => Some([words("What came from the compile cache is "), not_known(why)].into()),
    }
}

/// What the compile cache gave; nothing when it was not asked for anything.
fn cache_line(c: &CacheUse) -> Option<Html> {
    let n = |n: u64| number(usize::try_from(n).unwrap_or(usize::MAX));
    let more = match c.refused {
        Some(0) => String::new(),
        Some(more) => format!(" {} more can't be kept in a cache.", n(more)),
        None => " How many can't be kept in a cache was not counted.".into(),
    };
    Some(words(match (c.hits + c.misses, c.refused) {
        (0, Some(0)) => return None,
        (0, None) => "Nothing came from the compile cache. How often it was asked was not counted.".into(),
        (0, Some(asked)) => format!(
            "The compile cache was asked {} times, always for something that it can't keep.",
            n(asked)
        ),
        (all, _) => format!("{} of {} compiler results came from the cache.{more}", n(c.hits), n(all)),
    }))
}

fn name(of: &Program) -> Html {
    match of.name.as_str() {
        paddock_run::programs::OTHER => words("programs of other names"),
        _ => said(&of.name),
    }
}

fn count_of(n: u64, one: &str, more: &str) -> String {
    count(usize::try_from(n).unwrap_or(usize::MAX), one, more)
}

/// The number for the head: how much of what can be kept in the compile cache came from it. Nothing when no job asked it.
pub fn reused(report: &Report) -> Option<(Html, Html)> {
    // Without the section there is no number either, and `warnings` gives the reason
    let load = report.load.as_ref().ok()?;
    // conformance: dropped-error — the jobs of which it is not known are counted in the same sentence
    let caches = load.jobs.iter().filter_map(|j| j.did.as_ref().ok()?.cache.as_ref().ok()?.as_ref());
    let asked: Vec<(u64, u64)> = caches.map(|c| (c.hits, c.hits + c.misses)).filter(|(_, all)| *all > 0).collect();
    let (hits, all) = asked.iter().fold((0, 0), |(h, a), (hits, all)| (h + hits, a + all));
    // Rounded down, so a miss never reads 100 %
    let share = (hits * 100).checked_div(all)?;
    let unread = |j: &&JobLoad| j.did.as_ref().map_or(true, |d| d.cache.is_err());
    let rest = match load.jobs.iter().filter(unread).count() {
        0 => String::new(),
        n => format!("; of {} it is not known", count(n, "job", "jobs")),
    };
    let of = format!(
        "of what {} could take from the compile cache came from it{rest}",
        count(asked.len(), "job", "jobs")
    );
    Some((words(format!("{share} %")), words(of)))
}

/// The warnings of the run; nothing when the logs have none.
pub fn warnings(report: &Report) -> Html {
    let inner = match &report.load {
        Ok(load) if load.warnings.is_empty() && load.in_code == 0 => return Html::new(),
        Ok(load) => all_warnings(report, load),
        Err(why) => paragraph([words("How busy the machines were and what the jobs warned of is "), not_known(why)]),
    };
    let quiet = with("span", look::QUIET, words("They did not stop the run."));
    let head = with("div", look::SECTION_HEAD, [Html::fixed("<h2>Warnings</h2>"), quiet]);
    [with("section", look::BOX_LIST, [head, inner]), Html::fixed("\n")].into()
}

/// These jobs by name, each with its log behind it.
fn logs(report: &Report, jobs: &[JobAt]) -> Html {
    let mut out = Html::new();
    for (n, job) in jobs.iter().take(JOBS).filter_map(|j| report.jobs.get(j.0)).enumerate() {
        out.push([
            words(if n == 0 { "" } else { ", " }),
            Html::link(job.url.as_str(), said(&name_of(job))),
        ]);
    }
    if jobs.len() > JOBS {
        out.push(words(format!(" and {} more", jobs.len() - JOBS)));
    }
    out
}

fn all_warnings(report: &Report, load: &Load) -> Html {
    let (helpers, others): (Vec<&Warned>, Vec<&Warned>) = load.warnings.iter().partition(|w| w.helper);
    let line = |w: &&Warned| -> Html {
        let times = match (w.times, w.differs) {
            (..=1, _) => String::new(),
            (n, false) => format!(" ({} times)", number(n)),
            (n, true) => format!(" ({} times, {OTHERS})", number(n)),
        };
        let jobs = logs(report, &w.jobs);
        [said(&w.text), with("span", look::QUIET, [words(format!("{times} · ")), jobs])].into()
    };
    let mut out = Html::new();
    if !helpers.is_empty() {
        out.push(paragraph(words(
            "A helper that makes runs faster did not work. That makes no test wrong, only the run slower. What it did stands in the job's log:",
        )));
        out.push(list(helpers.iter().take(MOST).map(line)));
    }
    if !others.is_empty() {
        let shown = list(others.iter().take(MOST).map(line));
        let head = count(others.len(), "different warning", "different warnings");
        out.push(folded(head, shown));
    }
    let hidden = helpers.len().saturating_sub(MOST) + others.len().saturating_sub(MOST);
    if hidden > 0 {
        out.push(paragraph(words(format!(
            "{} not shown.",
            count(hidden, "warning is", "warnings are")
        ))));
    }
    if load.in_code > 0 {
        // Several checks can name one place.
        let given = count(load.in_code, "warning", "warnings");
        out.push(paragraph([
            words(format!(
                "Our checks of the source code also gave {given} about places in it. The list is in the log of "
            )),
            logs(report, &load.in_code_by),
            words("."),
        ]));
    }
    out
}

#[cfg(test)]
#[path = "load_tests.rs"]
mod tests;
