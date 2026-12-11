//! The Linux runner's capacity is declared once, as `jobs_per_host` of `[class.Linux]` in docs/ci-fleet.toml (decision 383, WP-F;
//! ER-22, ER-42). Before, conformance/ci/runner-slots.json said 3, docs/ci-schedules.md said 3 and the fleet file said 6, and
//! `./dev ci dispatch` read the JSON. Now the dispatcher reads the fleet file through `ci_fleet` (its unit tests), and this test holds
//! the prose: no workflow, action or schedule page states a count of its own, no file names the deleted JSON, and every schedule's
//! "Linux slots at most" fits the declared capacity. Each rule has a positive control on mutated text (ER-33).
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::ci_fleet::Fleet;
use regex::Regex;
use std::path::{Path, PathBuf};

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn linux_capacity() -> i64 {
    Fleet::load(&root())
        .expect("docs/ci-fleet.toml parses")
        .layout("Linux")
        .jobs_per_host
}

/// The texts that talk about the Linux slots: every workflow, every action and the schedule page, as (path, text).
fn texts() -> Vec<(String, String)> {
    let r = root();
    let mut out = Vec::new();
    let mut push = |p: PathBuf| {
        if let Ok(t) = std::fs::read_to_string(&p) {
            out.push((p.strip_prefix(&r).unwrap_or(&p).display().to_string(), t));
        }
    };
    for e in std::fs::read_dir(r.join(".gitea/workflows")).unwrap() {
        push(e.unwrap().path());
    }
    for e in std::fs::read_dir(r.join(".gitea/actions")).unwrap() {
        push(e.unwrap().path().join("action.yml"));
    }
    for f in ["docs/ci-schedules.md", "docs/rules.md"] {
        push(r.join(f));
    }
    out
}

/// A phrase that states its own Linux slot count ("of the three Linux slots", "3 Linux slots", "runs 3 jobs at once"), or names the
/// deleted declaration file.
fn stated_counts(path: &str, text: &str) -> Vec<String> {
    let count = Regex::new(
        r"(?i)\b(?:of the )?(?:\d+|two|three|four|five|six|seven|eight|nine) Linux (?:runner )?slots\b|Linux runner runs \d+ jobs at once|runner-slots\.json",
    )
    .unwrap();
    // "at most two of the Linux slots" is a cap, not a statement of the capacity.
    let cap = Regex::new(r"(?i)at most (?:\d+|two|three) of the Linux").unwrap();
    text.lines()
        .enumerate()
        .filter(|(_, l)| count.is_match(l) && !cap.is_match(l))
        .map(|(i, l)| format!("{path}:{}: {}", i + 1, l.trim()))
        .collect()
}

/// The "Linux slots at most" cells of the schedule table that exceed `capacity`.
fn over_capacity(doc: &str, capacity: i64) -> (usize, Vec<String>) {
    let row = Regex::new(r"^\| [\w-]+ \| `").unwrap();
    let lead = Regex::new(r"^(\d+)").unwrap();
    let mut seen = 0;
    let mut over = Vec::new();
    for l in doc.lines().filter(|l| row.is_match(l)) {
        seen += 1;
        let cells: Vec<&str> = l.split('|').collect();
        let cell = cells[cells.len() - 2].trim();
        if let Some(n) = lead.captures(cell).and_then(|c| c[1].parse::<i64>().ok())
            && n > capacity
        {
            over.push(format!("{}: {n} of {capacity}", cells[1].trim()));
        }
    }
    (seen, over)
}

#[test]
fn the_linux_capacity_is_declared_only_in_the_fleet_file() {
    let n = linux_capacity();
    assert!(n >= 2, "[class.Linux] jobs_per_host = {n}: a train needs one slot free");
    let texts = texts();
    assert!(texts.len() >= 10, "the workflows, actions and docs are read ({})", texts.len());
    let found: Vec<String> = texts.iter().flat_map(|(p, t)| stated_counts(p, t)).collect();
    assert!(
        found.is_empty(),
        "these state a Linux slot count of their own; say `jobs_per_host` of [class.Linux] in docs/ci-fleet.toml:\n{}",
        found.join("\n")
    );
    assert!(
        !root().join("conformance/ci/runner-slots.json").exists(),
        "the old declaration is deleted"
    );
    let doc = std::fs::read_to_string(root().join("docs/ci-schedules.md")).unwrap();
    assert!(
        doc.contains("docs/ci-fleet.toml") || doc.contains("(ci-fleet.toml)"),
        "the schedule page names where the count is declared"
    );
}

#[test]
fn the_stated_count_rule_sees_a_count_and_the_old_file() {
    for bad in [
        "# one of the three Linux slots stays free",
        "The Linux runner runs 3 jobs at once",
        "has 6 Linux runner slots",
        "see conformance/ci/runner-slots.json",
    ] {
        assert_eq!(stated_counts("x.yml", bad).len(), 1, "{bad}");
    }
    for ok in [
        "# a Linux slot stays free",
        "at most two of the Linux slots, so a train always finds one",
        "fuzz, which takes two slots",
    ] {
        assert!(stated_counts("x.yml", ok).is_empty(), "{ok}");
    }
}

#[test]
fn no_schedule_takes_more_linux_slots_than_the_runner_has() {
    let n = linux_capacity();
    let doc = std::fs::read_to_string(root().join("docs/ci-schedules.md")).unwrap();
    let (seen, over) = over_capacity(&doc, n);
    assert!(seen >= 5, "the schedule table is read ({seen} rows)");
    assert!(over.is_empty(), "{over:?}");
    // Positive control: the same table against a runner of one slot fails.
    let (_, over1) = over_capacity(&doc, 1);
    assert!(!over1.is_empty(), "a row of 2 slots (debrief-fuzz) exceeds a 1-slot runner");
}
