//! Roadmap 1800 and 1810 as one table: what is pushed (or run by hand), and which rows run. The lists are written out, never read from
//! the code: only a push of nothing, a red proof and a run by hand differ from what ran before 27 December 2026.

use super::known_commit::{repo_with_a_crate, rows_with};
use crate::pre_push::train_split::RowSet;
use paddock_cli::Exit;

/// Every row the change reaches: the full gate.
const FULL: &[&str] = &[
    "clippy crates",
    "clippy-windows crates",
    "commit-lint",
    "conformance",
    "conformance-tests",
    "dropped-errors crates",
    "fmt crates",
    "gates-register",
    "keychain",
    "lockfile crates",
    "member-audits",
    "merge-check",
    "port-claims",
    "registrations",
    "secrets",
    "tests crates",
    "unresolved-imports",
];
/// What only reads the tree: a red proof.
const READS: &[&str] = &[
    "fmt crates",
    "lockfile crates",
    "merge-check",
    "port-claims",
    "registrations",
    "secrets",
    "unresolved-imports",
];
/// What CI does not run for a push to main, and what it leaves a part of to the landing (`conformance`).
const MAIN: &[&str] = &[
    "commit-lint",
    "conformance",
    "lockfile crates",
    "member-audits",
    "merge-check",
    "port-claims",
];

fn full_without(left_out: &[&str]) -> Vec<&'static str> {
    FULL.iter().copied().filter(|r| !left_out.contains(r)).collect()
}

#[test]
fn graph_what_is_pushed_decides_which_rows_run() {
    let (_d, r, old, head) = repo_with_a_crate();
    let zero = "0".repeat(40);
    let to = |refname: &str| format!("refs/heads/x {head} {refname} {zero}\n");
    let (branch, tag) = (to("refs/heads/feat/x"), to("refs/tags/v1"));
    let (measure, sync) = (to("refs/heads/measure/x"), to("refs/heads/sync/feat/x/abcdef123"));
    let main = format!("refs/heads/x {head} refs/heads/main {old}\n");
    let delete = format!("(delete) {zero} refs/heads/old {head}\n");
    let developer = full_without(&["tests crates"]);
    let scratch = full_without(&["tests crates", "member-audits"]);
    let cases: Vec<(&str, String, Vec<&str>, Exit)> = vec![
        // Before: FULL.
        ("nothing", String::new(), vec![], Exit::Ok),
        ("one branch", branch.clone(), developer.clone(), Exit::Ok),
        (
            "several branches",
            branch.clone() + &to("refs/heads/feat/y"),
            developer.clone(),
            Exit::Ok,
        ),
        ("main", main.clone(), MAIN.to_vec(), Exit::Ok),
        ("main and a branch", main.clone() + &branch, vec![], Exit::Findings),
        ("a tag", tag.clone(), FULL.to_vec(), Exit::Ok),
        ("a tag and a branch", tag + &branch, FULL.to_vec(), Exit::Ok),
        ("a delete", delete.clone(), vec![], Exit::Ok),
        (
            "a delete of a red proof",
            delete.replace("heads/old", "heads/measure/old"),
            vec![],
            Exit::Ok,
        ),
        ("a delete and a branch", delete.clone() + &branch, developer.clone(), Exit::Ok),
        ("sync", sync.clone(), scratch, Exit::Ok),
        ("sync and a branch", sync + &branch, FULL.to_vec(), Exit::Ok),
        // Before: the rows of a sync push.
        ("a red proof", measure.clone(), READS.to_vec(), Exit::Ok),
        ("a red proof and a delete", measure.clone() + &delete, READS.to_vec(), Exit::Ok),
        // Before: FULL.
        ("a red proof and a branch", measure + &branch, vec![], Exit::Findings),
    ];
    for (name, input, want, exit) in cases {
        let (ran, rep) = rows_with(&r, Some(&input), |_| {});
        assert_eq!(ran, want, "{name}: {}", rep.text);
        assert_eq!(rep.exit, exit, "{name}: {}", rep.text);
    }
    let rows = |set| rows_with(&r, None, |a| a.set = set).0;
    // Before: FULL.
    assert_eq!(rows(None), developer, "by hand");
    assert_eq!(rows(Some(RowSet::All)), FULL, "by hand with --set all");
    assert_eq!(rows(Some(RowSet::Fast)), developer);
    assert_eq!(rows(Some(RowSet::Slow)), ["tests crates"]);
    let only = rows_with(&r, None, |a| a.only = vec!["tests".into()]).0;
    assert_eq!(only, ["tests crates"], "--only names what it wants, as merge member does");
    let member = rows_with(&r, None, |a| a.member_gate = true).0;
    assert!(
        member.contains(&"tests crates".to_string()),
        "the member gate is the full gate: {member:?}"
    );
}

#[test]
fn graph_what_a_run_leaves_out_is_named_and_no_pass_record_stands_for_it() {
    let (_d, r, _old, head) = repo_with_a_crate();
    let record = r.join(format!(".git/paddock-pre-push/records/{head}.json"));
    let zero = "0".repeat(40);
    let push = |refname: &str| format!("refs/heads/x {head} {refname} {zero}\n");
    let (_, hand) = rows_with(&r, None, |_| {});
    assert!(
        hand.text.contains("NOT tested here: tests crates") && hand.text.contains("--set all"),
        "{}",
        hand.text
    );
    assert!(!record.try_exists().unwrap(), "a run by hand is no full pass");
    let (_, proof) = rows_with(&r, Some(&push("refs/heads/measure/x")), |_| {});
    let left_out = proof.text.lines().find(|l| l.contains("NOT run here:")).unwrap_or_default();
    for row in FULL.iter().filter(|r| !READS.contains(r)) {
        assert!(left_out.contains(row), "{row} is named: {left_out}");
        let shown = proof.data["gates"].as_array().unwrap().iter().find(|g| g["id"] == *row).unwrap();
        assert_eq!(shown["verdict"], "skipped", "{row}: never a pass");
    }
    assert!(!record.try_exists().unwrap(), "a red proof leaves none");
    let (_, nothing) = rows_with(&r, Some(""), |_| {});
    assert_eq!(nothing.text.lines().count(), 1, "{}", nothing.text);
    assert!(nothing.text.contains("sends nothing"), "{}", nothing.text);
    assert!(!record.try_exists().unwrap(), "a push of nothing is no pass");
    // The control: the full gate leaves one.
    rows_with(&r, None, |a| a.set = Some(RowSet::All));
    assert!(record.try_exists().unwrap());
}

/// Nothing of a red proof is started, the install step of its tree included.
#[test]
fn graph_the_tree_of_a_red_proof_is_not_made_ready() {
    let (_d, r, _old, head) = repo_with_a_crate();
    let line = |refname: &str| format!("refs/heads/x {head} {refname} {}\n", "0".repeat(40));
    assert_eq!(super::known_commit::readied(&r, &line("refs/heads/measure/x")), 0);
    assert_eq!(super::known_commit::readied(&r, &line("refs/heads/feat/x")), 1, "the control");
}

/// Input that was cut or is no list of refs is refused; no row starts and nobody reads it as "nothing to check".
#[test]
fn graph_input_that_is_not_whole_is_refused_and_never_nothing_to_check() {
    let (_d, r, old, head) = repo_with_a_crate();
    let zero = "0".repeat(40);
    for bad in [
        "\n".to_string(),
        " ".to_string(),
        "\n\n".to_string(),
        format!("refs/heads/x {head} refs/heads/feat/x"),
        format!("refs/heads/x {head} refs/heads/feat/x {zero}"),
        format!("refs/heads/x {head} refs/heads/main {old}"),
        format!("refs/heads/x {head} refs/heads/feat/x\n"),
        "three words only\n".to_string(),
    ] {
        let (ran, rep) = rows_with(&r, Some(&bad), |_| {});
        assert!(ran.is_empty(), "{bad:?}: {ran:?}");
        assert_eq!(rep.exit, Exit::NotMeasured, "{bad:?}: {}", rep.text);
        assert!(
            rep.text.starts_with("::error::") && rep.text.contains("Next step:"),
            "{bad:?}: {}",
            rep.text
        );
        assert!(!rep.text.contains("nothing to check"), "{bad:?}: {}", rep.text);
    }
}

/// A read that fails, and input over the limit, are errors: a part of git's lines is never taken for all of them.
#[test]
fn the_input_is_read_to_its_end_or_refused() {
    use crate::pre_push::read_lines;
    struct Breaks;
    impl std::io::Read for Breaks {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("the pipe broke"))
        }
    }
    assert_eq!(read_lines(&b""[..], 4).unwrap(), "");
    assert_eq!(read_lines(&b"abc\n"[..], 4).unwrap(), "abc\n");
    assert!(read_lines(&b"abc\n\n"[..], 4).unwrap_err().message.contains("longer than 4 bytes"));
    let half = std::io::Read::chain(&b"ab"[..], Breaks);
    assert!(read_lines(half, 4).unwrap_err().message.contains("the pipe broke"));
    assert!(read_lines(&b"\xff\n"[..], 4).is_err(), "no text");
}
