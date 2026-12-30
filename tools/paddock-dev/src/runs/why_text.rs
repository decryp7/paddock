//! What `./dev runs why` prints, as text and as JSON. No reading and no judging: every number is in [`super::why`]'s answer.

use super::model::{Micros, human};
use super::why::{LandingView, Last, Range, RunView, Save, Why};
use crate::looked::Looked;
use paddock_cli::outcome::Measured;
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What a person must know to read the numbers of the savings.
const MEANING: &[&str] = &[
    "as seen: every job waits for a slot as long as it did. freed: the slots are given out again (a model; how far it ends from the real end is",
    "its error). A freed value with a ? is smaller than that error. Jobs of other runs stay where they were.",
    // says-none: what the words of the list mean
    "whole job: the group's green jobs do not run at all, their build included. That is an upper limit: a cache of test results saves no build.",
    "trusted today: only the tests of the packages the cache would skip today, between the least and the most, because the logs count these",
    "packages and do not name them.",
    "stop at the first red, freed only: the jobs it cuts run in the round after it, and that cost is taken off; a negative number means the landing",
    "takes longer. \"round rebuilt\": the landing's next run was a full one; today a failed-only round comes first, and it is built here from the red",
    "run. \"at most\": another red job was cut too, which the next round would have found only then.",
];

fn percent(part: Micros, all: Micros) -> i64 {
    if all > 0 { (part * 100 + all / 2) / all } else { 0 }
}

/// A saved time; a change can also make a run longer.
fn signed(t: Micros) -> String {
    match t {
        0 => "0".into(),
        t if t < 0 => format!("-{}", human(-t)),
        t => human(t),
    }
}

fn save_json(s: Save) -> Value {
    json!({"asSeen": s.as_seen, "freed": s.freed})
}

fn range_json(r: &Range) -> Value {
    json!({"least": save_json(r.least), "most": save_json(r.most)})
}

fn reasons_json(of: &[(String, String)]) -> Value {
    of.iter().map(|(job, why)| json!({"job": job, "why": why})).collect()
}

fn run_json(r: &RunView) -> Value {
    json!({
        "run": r.run, "firstRed": r.first_red, "lengthMicros": r.length, "replayOffMicros": r.replay_off, "leftOut": save_json(r.left_out),
        "stopAtRedFreed": r.stop_at_red.json(|t| json!(t)), "roundRebuilt": r.round_rebuilt, "stopAtRedIsAtMost": r.hidden_reds,
        "groups": r.groups.iter().map(|g| json!({
            "group": g.group, "whole": save_json(g.whole), "trusted": g.trusted.json(range_json),
            "nothingToday": reasons_json(&g.nothing), "jobsNotMeasured": reasons_json(&g.gaps),
        })).collect::<Vec<_>>(),
    })
}

/// One run's answer.
pub fn why_json(w: &Why) -> Value {
    json!({
        "run": run_json(&w.run), "event": w.event,
        "landing": w.landing.json(|(length, moved, pieces)| json!({
            "lengthMicros": length, "mainMovedMicros": moved,
            "pieces": pieces.iter().map(|p| json!({"name": p.name, "micros": p.time})).collect::<Vec<_>>(),
        })),
        "filesNotRead": w.files_not_read,
        "chain": w.chain.iter().map(|c| json!({
            "job": c.name, "micros": c.time, "waitedMicros": c.waited, "cause": c.cause,
            "phases": c.phases.json(|p| json!(p)),
        })).collect::<Vec<_>>(),
        "held": w.held, "gainWithoutWaitMicros": w.gain_without_wait, "repeated": w.repeated,
        "machines": w.machines.iter().map(|(n, t, s)| json!({"name": n, "workMicros": t, "seenAtOnce": s.json(|n| json!(n))})).collect::<Vec<_>>(),
    })
}

/// The savings of one run, a line for each group.
fn savings(r: &RunView) -> Vec<String> {
    let error = r.replay_off.abs();
    let shown = |s: Save| range(&s.into(), error);
    let mut out = vec![format!(
        "would have saved (as seen / freed; a replay of the real run ends {} off)",
        signed(r.replay_off)
    )];
    if r.left_out != Save::default() {
        out.push(format!(
            "  the jobs left out, alone: {}; the lines below come on top",
            shown(r.left_out)
        ));
    }
    for g in &r.groups {
        out.push(format!(
            "  cache {}: whole job, build included, at most {}; trusted today {}",
            g.group,
            shown(g.whole),
            cell(&g.trusted, error)
        ));
        // The joined group repeats the others' jobs.
        if !g.group.contains(" + ") {
            out.extend(g.gaps.iter().map(|(job, why)| format!("    not measured: {job}: {why}")));
            // says-none: a job that was judged, with its reason
            out.extend(g.nothing.iter().map(|(job, why)| format!("    nothing today: {job}: {why}")));
        }
    }
    let Some(job) = &r.first_red else {
        // says-none: the server's whole list of the run's jobs was read, or the run itself is not measured
        out.push("  stop at the first red job: 0, the run has none".into());
        return out;
    };
    let at_most = if r.hidden_reds.is_empty() { "" } else { "at most " };
    out.push(format!(
        "  stop at the first red job ({job}): {}{}",
        r.stop_at_red.text(|t| format!("{at_most}{}, freed", freed(*t, error))),
        rebuilt(r)
    ));
    out.extend(r.hidden_reds.iter().map(|j| format!("    found only in the next round: {j}")));
    out
}

fn rebuilt(r: &RunView) -> &'static str {
    if r.round_rebuilt { ", round rebuilt" } else { "" }
}

/// One run's answer for a person.
pub fn why_text(w: &Why) -> String {
    let mut out = Vec::new();
    let chain_sum: Micros = w.chain.iter().map(|c| c.time).sum();
    let mut stake: Vec<(String, Micros)> = Vec::new();
    match &w.landing {
        Measured::Value((length, moved, pieces)) => {
            // says-none: the landing's own event file was read, or the landing is not measured
            let moved = moved.map_or_else(|| "main did not move".into(), |m| format!("main moved at {}", human(m)));
            let list: Vec<String> = pieces.iter().map(|p| format!("{} {}", p.name, human(p.time))).collect();
            out.push(format!("landing of run {}: {} to the end, {moved}", w.run.run, human(*length)));
            out.push(format!("  {}", list.join(", ")));
            let other = |p: &&super::why::Piece| !p.name.starts_with(&format!("run {}", w.run.run)) && p.name != "after the run";
            stake.extend(
                pieces
                    .iter()
                    .filter(other)
                    .map(|p| (p.name.trim_start_matches("of it ").to_string(), p.time)),
            );
            if !w.files_not_read.is_empty() {
                let files = w.files_not_read.join("; ");
                out.push(format!("  it may have done more: landing files not read, or only in part: {files}"));
            }
        }
        Measured::Not(why) => out.push(format!("landing of run {}: not measured: {}", w.run.run, why.as_str())),
    }
    out.push(format!("CI ({}) {}, the chain of jobs that set it:", w.event, human(w.run.length)));
    let mut phases: BTreeMap<&str, Micros> = BTreeMap::new();
    let mut read: Micros = 0;
    for c in &w.chain {
        let waited = if c.waited > 0 {
            format!(", waited {}", human(c.waited))
        } else {
            String::new()
        };
        out.push(format!("  {} {}{waited} ({})", c.name, human(c.time), c.cause));
        match &c.phases {
            Measured::Value(p) => {
                read += c.time;
                for (k, t) in p {
                    *phases.entry(k).or_default() += t;
                }
                let mut p: Vec<(&String, &Micros)> = p.iter().collect();
                p.sort_by_key(|(_, t)| std::cmp::Reverse(**t));
                let p: Vec<String> = p.iter().map(|(k, t)| format!("{k} {}", human(**t))).collect();
                out.push(format!("    {}", p.join(", ")));
            }
            Measured::Not(why) => out.push(format!("    not measured: {}", why.as_str())),
        }
    }
    let mut sorted: Vec<(&str, Micros)> = phases.into_iter().collect();
    sorted.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    if read > 0 {
        let p: Vec<String> = sorted.iter().map(|(k, t)| format!("{k} {} %", percent(*t, read))).collect();
        let of = if read < chain_sum {
            format!(" (of the {} whose logs are there)", human(read))
        } else {
            String::new()
        };
        out.push(format!("  on the chain{of}: {}", p.join(", ")));
    }
    stake.extend(sorted.iter().map(|(k, t)| (format!("{k} on the chain"), *t)));
    if let Some(last) = w.chain.last().filter(|c| c.waited > 0) {
        out.push(format!(
            "last job: waited {} for a slot; the run would have ended {} earlier without that wait",
            human(last.waited),
            human(w.gain_without_wait)
        ));
        out.push(match w.held.as_slice() {
            [] => format!("  slots held meanwhile: {}", w.others.none("job of another run on that machine")),
            held => format!("  slots held by other runs meanwhile: {}", held.join("; ")),
        });
        stake.push(("wait for a slot, at most".into(), w.gain_without_wait));
    }
    for (name, work, slots) in &w.machines {
        let least = slots.text(|n| format!("{n} jobs seen at once, so {} at least", human(work / *n as i64)));
        out.push(format!("machine {name}: {} of this run's work, {least}", human(*work)));
    }
    stake.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    let list: Vec<String> = stake
        .iter()
        .filter(|(_, t)| *t > 0)
        .map(|(n, t)| format!("{n} {}", human(*t)))
        .collect();
    out.push(format!("at stake: {}", list.join(", ")));
    out.push(match w.repeated.as_slice() {
        [] => format!("repeated on the same commit: {}", w.earlier.none("job done before")),
        r => format!("repeated on the same commit: {}", r.join("; ")),
    });
    out.extend(savings(&w.run));
    out.extend(MEANING.iter().map(|m| (*m).to_string()));
    out.join("\n")
}

/// The answer of `--last` as JSON.
pub fn last_json(l: &Last) -> Value {
    json!({
        "landings": l.landings.iter().map(|v| json!({
            "branch": v.branch, "run": v.run, "lengthMicros": v.length,
            "runs": v.runs.iter().map(|(run, r)| match r {
                Measured::Value(r) => run_json(r),
                Measured::Not(why) => json!({"run": run, "notMeasured": why.as_str()}),
            }).collect::<Vec<_>>(),
            "otherWorkflows": v.other.iter().map(|(run, w)| json!({"run": run, "workflow": w})).collect::<Vec<_>>(),
        })).collect::<Vec<_>>(),
        "filesNotRead": l.unread, "notLanded": l.not_landed, "without": l.without,
    })
}

/// A freed value; one inside the replay's `error` gets a `?`.
fn freed(t: Micros, error: Micros) -> String {
    format!("{}{}", signed(t), if t != 0 && t.abs() < error { "?" } else { "" })
}

/// A saving, or its least and its most, as seen and freed, marked like [`freed`].
fn range(r: &Range, error: Micros) -> String {
    let one = |a: Micros, b: Micros| {
        if a == b {
            signed(a)
        } else {
            format!("{} to {}", signed(a), signed(b))
        }
    };
    let (least, most) = (r.least.freed, r.most.freed);
    let mark = if most != 0 && most.abs() < error { "?" } else { "" };
    format!("{} / {}{mark}", one(r.least.as_seen, r.most.as_seen), one(least, most))
}

/// The same in a table, where a gap has no room for its reason: those stand below.
fn cell(r: &Measured<Range>, error: Micros) -> String {
    match r {
        Measured::Value(r) => range(r, error),
        Measured::Not(_) => "not measured".into(),
    }
}

/// Reads one saving from a run.
type Read = dyn Fn(&RunView) -> Measured<Range>;

/// A column of savings: what it reads from a run, and whether that is only an upper limit there.
struct Column {
    title: String,
    read: Box<Read>,
    at_most: fn(&RunView) -> bool,
    /// Shows a saving with the replay's error.
    show: fn(&Range, Micros) -> String,
}

impl Column {
    fn at_most(&self, landings: &[LandingView]) -> &'static str {
        let runs = landings.iter().flat_map(|v| &v.runs);
        let limit = |(_, r): &(u64, Measured<RunView>)| matches!(r, Measured::Value(r) if (self.at_most)(r));
        if runs.into_iter().any(limit) { "at most " } else { "" }
    }
}

fn columns(l: &Last) -> Vec<Column> {
    let runs = || l.landings.iter().flat_map(|v| &v.runs);
    let names = runs().find_map(|(_, r)| match r {
        Measured::Value(r) => Some(r.groups.iter().map(|g| g.group.clone()).collect::<Vec<_>>()),
        Measured::Not(_) => None,
    });
    let mut out = Vec::new();
    if !l.without.is_empty() {
        out.push(Column {
            title: format!("without {}, alone", l.without.join(", ")),
            read: Box::new(|r| Measured::Value(r.left_out.into())),
            at_most: |_| false,
            show: range,
        });
    }
    let names: Vec<(usize, String)> = names.unwrap_or_default().into_iter().enumerate().collect();
    out.extend(names.iter().map(|(n, name)| {
        let n = *n;
        Column {
            title: format!("{name}: whole job, build included (upper limit)"),
            read: Box::new(move |r| Measured::Value(r.groups[n].whole.into())),
            at_most: |_| false,
            show: range,
        }
    }));
    out.extend(names.iter().map(|(n, name)| {
        let n = *n;
        Column {
            title: format!("{name}: trusted today"),
            read: Box::new(move |r| r.groups[n].trusted.clone()),
            at_most: |_| false,
            show: range,
        }
    }));
    out.push(Column {
        title: "stop at the first red, freed; the next round does the cut jobs".into(),
        read: Box::new(|r| r.stop_at_red.clone().map(|freed| Range::from(Save { freed, ..Save::default() }))),
        at_most: |r| !r.hidden_reds.is_empty(),
        show: |r, error| freed(r.most.freed, error),
    });
    out
}

/// Makes one time of the times of all landings.
type Middle = fn(Vec<Micros>) -> Micros;

/// The mean, the median and the most of one time, which is there at least once.
const OVER: [(&str, Middle); 3] = [
    ("mean", |t| t.iter().sum::<Micros>() / t.len() as i64),
    ("median", |mut t| {
        t.sort_unstable();
        t[t.len() / 2]
    }),
    ("most", |t| t.into_iter().max().unwrap_or(0)),
];

/// The answer of `--last` for a person: a table with a line for each landing, then each column over all of them.
pub fn last_text(l: &Last) -> String {
    let left_out = if l.without.is_empty() {
        String::new()
    } else {
        format!(", without the jobs {}", l.without.join(", "))
    };
    let mut out = vec![
        format!(
            "{} landings{left_out}; every saved time is \"as seen / freed\" where it has two",
            l.landings.len()
        ),
        String::new(),
    ];
    let columns = columns(l);
    let mut titles = vec!["landing".to_string(), "runs (red in bold)".into(), "CI".into(), "replay off".into()];
    titles.extend(columns.iter().map(|c| c.title.clone()));
    out.push(format!("| {} |", titles.join(" | ")));
    out.push(format!("|{}", "---|".repeat(titles.len())));
    for v in &l.landings {
        let runs: Vec<String> = v
            .runs
            .iter()
            .map(|(run, r)| match r {
                Measured::Value(r) if r.first_red.is_some() => format!("**{run}**"),
                Measured::Value(_) => run.to_string(),
                Measured::Not(_) => format!("{run} (not measured)"),
            })
            .collect();
        // The worst of its runs: a sum would let two errors cancel each other.
        let worst = v
            .each(|r| Measured::Value(r.replay_off))
            .map(|t| t.into_iter().max_by_key(|t| t.abs()).unwrap_or(0));
        let error = match &worst {
            Measured::Value(t) => t.abs(),
            Measured::Not(_) => 0,
        };
        let short = |m: &Measured<Micros>, show: fn(Micros) -> String| match m {
            Measured::Value(t) => show(*t),
            Measured::Not(_) => "not measured".into(),
        };
        let mut cells = vec![
            v.branch.clone(),
            runs.join(" "),
            short(&v.sum(|r| Measured::Value(r.length)), human),
            short(&worst, signed),
        ];
        cells.extend(columns.iter().map(|c| match v.sum(&c.read) {
            Measured::Value(r) => format!("{}{}", c.at_most(std::slice::from_ref(v)), (c.show)(&r, error)),
            gap => cell(&gap, 0),
        }));
        out.push(format!("| {} |", cells.join(" | ")));
    }
    for (name, of) in OVER {
        let mut cells = vec![format!("**{name}**"), String::new(), String::new(), String::new()];
        cells.extend(columns.iter().map(|c| {
            let over = Measured::over(l.landings.iter().map(|v| v.sum(&c.read)), |all| {
                let at = |read: fn(&Range) -> Micros| of(all.iter().map(read).collect());
                Range {
                    least: Save {
                        as_seen: at(|r| r.least.as_seen),
                        freed: at(|r| r.least.freed),
                    },
                    most: Save {
                        as_seen: at(|r| r.most.as_seen),
                        freed: at(|r| r.most.freed),
                    },
                }
            });
            match over.value {
                Measured::Value(_) => format!("{}{}", c.at_most(&l.landings), over.text(|r| (c.show)(r, 0))),
                Measured::Not(_) => "not measured".into(),
            }
        }));
        out.push(format!("| {} |", cells.join(" | ")));
    }
    out.push(String::new());
    out.extend(below(l));
    out.extend(MEANING.iter().map(|m| (*m).to_string()));
    out.join("\n")
}

/// What the table has no room for: the red runs, what was not measured and why, and what is in no number.
fn below(l: &Last) -> Vec<String> {
    let mut out = Vec::new();
    let all = || l.landings.iter().flat_map(|v| &v.runs);
    let judged = || {
        all().filter_map(|(_, r)| match r {
            Measured::Value(r) => Some(r),
            Measured::Not(_) => None,
        })
    };
    let red: Vec<String> = judged()
        .filter_map(|r| {
            let saved = r.stop_at_red.text(|t| freed(*t, r.replay_off.abs()));
            let hidden = match r.hidden_reds.as_slice() {
                [] => String::new(),
                reds => format!(" at most, for {} would have been found only in the next round", reds.join(" and ")),
            };
            Some(format!(
                "{} ({}, {saved} saved{hidden}{})",
                r.run,
                r.first_red.as_ref()?,
                rebuilt(r)
            ))
        })
        .collect();
    out.push(format!(
        "red runs of these landings, counted above: {} of {}: {}",
        red.len(),
        judged().count(),
        if red.is_empty() {
            let unread = all().filter(|(_, r)| matches!(r, Measured::Not(_))).map(|(run, _)| run.to_string());
            Looked::at(judged(), "run", "runs").without(unread).none("red run")
        } else {
            red.join("; ")
        }
    ));
    for v in &l.landings {
        if v.runs.is_empty() {
            out.push(format!("not measured, so {} is in no mean: no run of {}", v.branch, v.workflow));
        }
        out.extend(v.runs.iter().filter_map(|(_, r)| match r {
            Measured::Value(_) => None,
            Measured::Not(why) => Some(format!("not measured, so {} is in no mean: {}", v.branch, why.as_str())),
        }));
        let other = v
            .other
            .iter()
            // says-none: it says where a run is not counted
            .map(|(run, w)| format!("in no number: run {run} of {}, a run of {w}", v.branch));
        out.extend(other);
    }
    // One line for each job and reason, with its runs.
    let grouped = |read: fn(&super::why::GroupSave) -> &Vec<(String, String)>| {
        let mut n: BTreeMap<(String, String), usize> = BTreeMap::new();
        for r in judged().flat_map(|r| r.groups.iter().filter(|g| !g.group.contains(" + ")).flat_map(read)) {
            *n.entry(r.clone()).or_default() += 1;
        }
        n
    };
    for (title, reasons) in [
        ("trusted today, not measured", grouped(|g| &g.gaps)),
        // says-none: the title of a list of jobs that were judged
        ("trusted today, nothing to save", grouped(|g| &g.nothing)),
    ] {
        out.push(format!("{title}: {} jobs", reasons.values().sum::<usize>()));
        out.extend(reasons.iter().map(|((job, why), n)| format!("  in {n} runs: {job}: {why}")));
    }
    if !l.unread.is_empty() {
        out.push(format!(
            "landing files not read, so a landing may be missing here: {}: {}",
            l.unread.len(),
            l.unread.join("; ")
        ));
    }
    if !l.not_landed.is_empty() {
        let runs: Vec<String> = l.not_landed.iter().map(u64::to_string).collect();
        // says-none: it says where runs are not counted
        out.push(format!("runs of branches that have not landed, in no sum: {}", runs.join(", ")));
    }
    out
}
