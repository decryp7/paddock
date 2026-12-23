//! What `./dev runs why` prints, as text and as JSON. No reading and no judging: every number is in [`super::why`]'s answer.

use super::model::{Micros, human};
use super::why::{GroupSave, LandingView, Last, RunView, Save, Why};
use serde_json::{Value, json};
use std::collections::BTreeMap;

/// What a person must know to read the numbers of the savings.
const MEANING: &[&str] = &[
    "as seen: every job waits for a slot as long as it did. freed: the slots are given out again (a model; its error is in the replay column).",
    "whole job: the group's green jobs do not run at all, the most any cache can save. trusted today: only the tests of the packages the cache",
    "would skip today, between the least and the most, because the logs count these packages and do not name them. The build is not saved.",
];

fn percent(part: Micros, all: Micros) -> i64 {
    if all > 0 { (part * 100 + all / 2) / all } else { 0 }
}

fn pair(s: Save) -> String {
    format!("{} / {}", signed(s.as_seen), signed(s.freed))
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

fn run_json(r: &RunView) -> Value {
    json!({
        "run": r.run, "firstRed": r.first_red, "lengthMicros": r.length, "replayOffMicros": r.replay_off, "leftOut": save_json(r.left_out), "stopAtRed": save_json(r.stop_at_red),
        "groups": r.groups.iter().map(|g| json!({
            "group": g.group, "whole": save_json(g.whole), "trustedLeast": save_json(g.trusted_least), "trustedMost": save_json(g.trusted_most),
            "notMeasured": g.not_measured,
        })).collect::<Vec<_>>(),
    })
}

/// One run's answer.
pub fn why_json(w: &Why) -> Value {
    json!({
        "run": run_json(&w.run), "event": w.event,
        "landing": w.landing.as_ref().map_or_else(|e| json!({"notMeasured": e}), |(length, moved, pieces)| json!({
            "lengthMicros": length, "mainMovedMicros": moved,
            "pieces": pieces.iter().map(|p| json!({"name": p.name, "micros": p.time})).collect::<Vec<_>>(),
        })),
        "chain": w.chain.iter().map(|c| json!({
            "job": c.name, "micros": c.time, "waitedMicros": c.waited, "cause": c.cause,
            "phases": c.phases.as_ref().map_or_else(|e| json!({"notMeasured": e}), |p| json!(p)),
        })).collect::<Vec<_>>(),
        "held": w.held, "gainWithoutWaitMicros": w.gain_without_wait, "repeated": w.repeated,
        "machines": w.machines.iter().map(|(n, t, s)| json!({"name": n, "workMicros": t, "seenAtOnce": s})).collect::<Vec<_>>(),
    })
}

/// The savings of one run, a line for each group.
fn savings(r: &RunView) -> Vec<String> {
    let mut out = vec![format!(
        "would have saved (as seen / freed; a replay of the real run ends {} off)",
        signed(r.replay_off)
    )];
    if r.left_out != Save::default() {
        out.push(format!(
            "  the jobs left out, alone: {}; the lines below come on top",
            pair(r.left_out)
        ));
    }
    for g in &r.groups {
        out.push(format!(
            "  cache {}: whole job {}, trusted today {}",
            g.group,
            pair(g.whole),
            range(g.trusted_least, g.trusted_most, !g.not_measured.is_empty())
        ));
        // The joined group repeats the others' jobs.
        if !g.group.contains(" + ") {
            out.extend(g.not_measured.iter().map(|n| format!("    not measured: {n}")));
        }
    }
    out.push(match &r.first_red {
        Some(job) => format!("  stop at the first red job ({job}): {}", pair(r.stop_at_red)),
        None => "  stop at the first red job: 0, the run has none".into(),
    });
    out
}

/// One run's answer for a person.
pub fn why_text(w: &Why) -> String {
    let mut out = Vec::new();
    let chain_sum: Micros = w.chain.iter().map(|c| c.time).sum();
    let mut stake: Vec<(String, Micros)> = Vec::new();
    match &w.landing {
        Ok((length, moved, pieces)) => {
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
        }
        Err(e) => out.push(format!("landing of run {}: not measured: {e}", w.run.run)),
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
            Ok(p) => {
                read += c.time;
                for (k, t) in p {
                    *phases.entry(k).or_default() += t;
                }
                let mut p: Vec<(&String, &Micros)> = p.iter().collect();
                p.sort_by_key(|(_, t)| std::cmp::Reverse(**t));
                let p: Vec<String> = p.iter().map(|(k, t)| format!("{k} {}", human(**t))).collect();
                out.push(format!("    {}", p.join(", ")));
            }
            Err(e) => out.push(format!("    not measured: {e}")),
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
            [] => "  no other run held a slot of that machine meanwhile".into(),
            held => format!("  slots held by other runs meanwhile: {}", held.join("; ")),
        });
        stake.push(("wait for a slot, at most".into(), w.gain_without_wait));
    }
    for (name, work, slots) in &w.machines {
        let least = if *slots > 0 {
            human(work / *slots as i64)
        } else {
            "not measured".into()
        };
        out.push(format!(
            "machine {name}: {} of this run's work, {slots} jobs seen at once, so {least} at least",
            human(*work)
        ));
    }
    stake.sort_by_key(|(_, t)| std::cmp::Reverse(*t));
    let list: Vec<String> = stake
        .iter()
        .filter(|(_, t)| *t > 0)
        .map(|(n, t)| format!("{n} {}", human(*t)))
        .collect();
    out.push(format!("at stake: {}", list.join(", ")));
    out.push(match w.repeated.as_slice() {
        [] => "repeated on the same commit: nothing".into(),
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
            "branch": v.branch, "run": v.run, "lengthMicros": v.length, "runs": v.runs.iter().map(run_json).collect::<Vec<_>>(), "notMeasured": v.not_measured,
        })).collect::<Vec<_>>(),
        "notLanded": l.not_landed, "without": l.without,
    })
}

/// The sum of one saving over a landing's runs.
fn sum(v: &LandingView, of: &dyn Fn(&RunView) -> Save) -> Save {
    let mut out = Save::default();
    for r in &v.runs {
        out += of(r);
    }
    out
}

/// What a column of the table reads from a run: a saving, or its least and its most.
struct Column {
    title: String,
    least: Box<dyn Fn(&RunView) -> Save>,
    most: Box<dyn Fn(&RunView) -> Save>,
    /// Whether a job of the run it needs could not be measured.
    gap: Box<dyn Fn(&RunView) -> bool>,
}

impl Column {
    /// The saving in one landing: `as seen / freed`, or `least to most` of the two.
    fn cell(&self, v: &LandingView) -> String {
        range(sum(v, &self.least), sum(v, &self.most), self.has_gap(v))
    }

    fn has_gap(&self, v: &LandingView) -> bool {
        v.runs.iter().any(|r| (self.gap)(r))
    }
}

/// A saving, or its least and its most. With a `gap`, a job that could not be measured, only the least is known, and a least of nothing is no
/// measurement.
fn range(least: Save, most: Save, gap: bool) -> String {
    match gap {
        true if least == Save::default() => return "not measured".into(),
        true => return format!("at least {}", pair(least)),
        false => {}
    }
    let one = |a: Micros, b: Micros| {
        if a == b {
            signed(a)
        } else {
            format!("{} to {}", signed(a), signed(b))
        }
    };
    format!("{} / {}", one(least.as_seen, most.as_seen), one(least.freed, most.freed))
}

fn columns(l: &Last) -> Vec<Column> {
    let names: Vec<String> = l
        .landings
        .iter()
        .flat_map(|v| &v.runs)
        .next()
        .map_or_else(Vec::new, |r| r.groups.iter().map(|g| g.group.clone()).collect());
    let of = |n: usize, read: fn(&GroupSave) -> Save| -> Box<dyn Fn(&RunView) -> Save> {
        Box::new(move |r| r.groups.get(n).map(read).unwrap_or_default())
    };
    let whole = names.iter().enumerate().map(|(n, name)| Column {
        title: format!("{name}: whole job"),
        least: of(n, |g| g.whole),
        most: of(n, |g| g.whole),
        gap: Box::new(|_| false),
    });
    let trusted = names.iter().enumerate().map(|(n, name)| Column {
        title: format!("{name}: trusted today"),
        least: of(n, |g| g.trusted_least),
        most: of(n, |g| g.trusted_most),
        gap: Box::new(move |r| r.groups.get(n).is_some_and(|g| !g.not_measured.is_empty())),
    });
    let stop = Column {
        title: "stop at the first red".into(),
        least: Box::new(|r| r.stop_at_red),
        most: Box::new(|r| r.stop_at_red),
        gap: Box::new(|_| false),
    };
    let left_out = (!l.without.is_empty()).then(|| Column {
        title: format!("without {}, alone", l.without.join(", ")),
        least: Box::new(|r| r.left_out),
        most: Box::new(|r| r.left_out),
        gap: Box::new(|_| false),
    });
    left_out.into_iter().chain(whole).chain(trusted).chain([stop]).collect()
}

/// Mean, median and most of one time over the landings.
fn over(mut each: Vec<Micros>) -> [Micros; 3] {
    each.sort_unstable();
    let n = each.len().max(1);
    [
        each.iter().sum::<Micros>() / n as i64,
        each.get(n / 2).copied().unwrap_or(0),
        each.last().copied().unwrap_or(0),
    ]
}

/// The answer of `--last` for a person: a table with a line for each landing, then each column over all of them.
pub fn last_text(l: &Last) -> String {
    let left_out = if l.without.is_empty() {
        String::new()
    } else {
        format!(", without the jobs {}", l.without.join(", "))
    };
    let mut out = vec![
        format!("{} landings{left_out}; every saved time is \"as seen / freed\"", l.landings.len()),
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
            .map(|r| {
                if r.first_red.is_some() {
                    format!("**{}**", r.run)
                } else {
                    r.run.to_string()
                }
            })
            .collect();
        let worst = v.runs.iter().map(|r| r.replay_off).max_by_key(|t| t.abs()).unwrap_or(0);
        let mut cells = vec![
            v.branch.clone(),
            runs.join(" "),
            human(v.runs.iter().map(|r| r.length).sum()),
            signed(worst),
        ];
        cells.extend(columns.iter().map(|c| c.cell(v)));
        out.push(format!("| {} |", cells.join(" | ")));
    }
    for (n, name) in ["mean", "median", "most"].into_iter().enumerate() {
        let mut cells = vec![format!("**{name}**"), String::new(), String::new(), String::new()];
        cells.extend(columns.iter().map(|c| {
            let at =
                |of: &dyn Fn(&RunView) -> Save, read: fn(Save) -> Micros| over(l.landings.iter().map(|v| read(sum(v, of))).collect())[n];
            let save = |of: &dyn Fn(&RunView) -> Save| Save {
                as_seen: at(of, |s| s.as_seen),
                freed: at(of, |s| s.freed),
            };
            range(save(&c.least), save(&c.most), l.landings.iter().any(|v| c.has_gap(v)))
        }));
        out.push(format!("| {} |", cells.join(" | ")));
    }
    out.push(String::new());
    let runs = || l.landings.iter().flat_map(|v| &v.runs);
    let red: Vec<String> = runs()
        .filter_map(|r| {
            r.first_red
                .as_ref()
                .map(|j| format!("{} ({j}, {} saved)", r.run, pair(r.stop_at_red)))
        })
        .collect();
    out.push(format!(
        "red runs of these landings, counted above: {} of {}: {}",
        red.len(),
        runs().count(),
        if red.is_empty() { "none".into() } else { red.join("; ") }
    ));
    out.extend(
        l.landings
            .iter()
            .flat_map(|v| &v.not_measured)
            .map(|n| format!("not measured: {n}")),
    );
    // One line for each job and reason, with its runs.
    let mut missing: BTreeMap<String, usize> = BTreeMap::new();
    for m in runs().flat_map(|r| r.groups.iter().filter(|g| !g.group.contains(" + ")).flat_map(|g| &g.not_measured)) {
        let job = m.split_once(" in run ").map_or(m.clone(), |(job, rest)| {
            format!("{job}: {}", rest.split_once(": ").map_or(rest, |(_, why)| why))
        });
        *missing.entry(job).or_default() += 1;
    }
    out.push(format!(
        "trusted time not measured: {}",
        if missing.is_empty() {
            "nowhere".into()
        } else {
            format!("{} jobs", missing.values().sum::<usize>())
        }
    ));
    out.extend(missing.iter().map(|(m, n)| format!("  in {n} runs: {m}")));
    if !l.not_landed.is_empty() {
        let runs: Vec<String> = l.not_landed.iter().map(u64::to_string).collect();
        out.push(format!("runs of branches that have not landed, in no sum: {}", runs.join(", ")));
    }
    out.extend(MEANING.iter().map(|m| (*m).to_string()));
    out.join("\n")
}
