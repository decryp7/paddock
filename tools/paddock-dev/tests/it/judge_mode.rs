//! The judge may end a program only when its proofs stand in the benchmarks (ADR 0131): the setting alone switches nothing on.
#![allow(clippy::unwrap_used, clippy::expect_used)]

use paddock_dev::run_settings::{JudgeMode, RUNS, Settings};
use std::path::Path;

const TABLE: &str = "\n### Proof of the judge\n";
const PROOFS: [&str; 5] = ["Replay", "T4", "T5", "T6", "T7"];

/// The proofs that `benchmarks` has no value for.
fn missing(benchmarks: &str) -> Vec<&'static str> {
    let table = benchmarks.split_once(TABLE).map_or("", |(_, rest)| rest);
    let table = table.split("\n#").next().unwrap_or_default();
    let measured = |proof: &&str| {
        table.lines().any(|line| {
            let mut cells = line.trim().trim_matches('|').split('|').map(str::trim);
            cells.next() == Some(proof)
                && cells
                    .next()
                    .is_some_and(|v| v.contains(|c: char| c.is_ascii_digit()) && !v.contains("not measured"))
        })
    };
    PROOFS.into_iter().filter(|p| !measured(p)).collect()
}

/// Why `mode` cannot be switched on, with what is written so far.
fn refused(mode: JudgeMode, benchmarks: &str) -> Option<String> {
    let missing = missing(benchmarks);
    (mode == JudgeMode::End && !missing.is_empty()).then(|| {
        format!(
            "`mode = \"end\"` in {RUNS} without a value for {} in docs/benchmarks.md, \"Proof of the judge\": measure it first, or set \"report\"",
            missing.join(", ")
        )
    })
}

#[test]
fn tree_the_judge_ends_nothing_before_its_proofs_are_written_down() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let read = |file: &str| std::fs::read_to_string(root.join(file)).unwrap();
    let benchmarks = read("docs/benchmarks.md");
    let mode = Settings::parse(&read(RUNS)).unwrap().judge;
    assert_eq!(refused(mode, &benchmarks), None);
    assert!(
        !missing(&benchmarks).contains(&"Replay"),
        "the table is not found: this test would see nothing"
    );
}

/// One proof less, and the mode is refused with its name.
#[test]
fn each_proof_is_needed() {
    let table = |without: &str| {
        let row = |p: &&str| format!("| {p} | {} |\n", if *p == without { "not measured" } else { "3 runs, 0 ended" });
        format!(
            "# B\n{TABLE}\n| Proof | Measured |\n|---|---|\n{}\n## Next\n| T4 | 1 |\n",
            PROOFS.iter().map(row).collect::<String>()
        )
    };
    assert_eq!(refused(JudgeMode::End, &table("")), None);
    for proof in PROOFS {
        let why = refused(JudgeMode::End, &table(proof)).expect(proof);
        assert!(why.contains(&format!("for {proof} in")), "{why}");
        assert_eq!(refused(JudgeMode::Report, &table(proof)), None);
        let gone = table("").replace(&format!("| {proof} |"), "| other |");
        assert!(refused(JudgeMode::End, &gone).is_some(), "{proof}");
    }
    assert!(refused(JudgeMode::End, "").is_some());
}
