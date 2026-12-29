//! `./dev merge check`: did a merge silently drop one side's work? (Rule 48 / the 2026-11-05 merge check, ported from
//! `scripts/merge-regression-check.mjs` and extended on 2026-11-10.) Four detectors read the merge's parents and its result
//! tree:
//!
//! 1. files that go backwards against the first parent ([`backwards`], the port): a stale tree brought an old blob back
//!    (b48df1818), or the merge changed a file the branch never touched; answered by `Reverted: <path>: <reason>`;
//! 2. hunks a parent added since the merge base that the result lacks ([`hunks`]); answered by `Hunks-dropped: <path>: <reason>`;
//! 3. tests a parent has that the result lacks, three-way ([`lost_test_check`]); answered by `Tests-removed: <name>: <reason>`;
//! 4. files taken whole from one parent although the other changed them too ([`whole_file`]); answered by `Hunks-dropped`;
//!    and lines the target removed since the merge base that the result brings back ([`readded`], decision 408: a merge driver
//!    that kept a section the target reverted); answered by `Reverted: <path>: <reason>`;
//!    (and work that the merge loses because one of its sides had undone it: [`merged_intake`], a refusal of its own beside the
//!    detectors);
//! 5. a stale workspace-hack, which no merge message can excuse ([`hakari`]): the fix is `cargo hakari generate` (the check compares the
//!    generated file only; refreshing the lockfiles is the author's step and is not verified).
//!
//! What it covers. 087570da4 restored what merge f94934ec5 dropped: a merge-level drop, found by detectors 2 and 3 (and 1 for
//! two of its files). 85f326139, 439861fcf and 359be91b4 are commit-level drops (single-parent commits that restored work an
//! earlier commit lost) and b48df1818 is a commit built on a stale tree: this check looks at a merge's parents against its
//! result, so a per-commit run covers the first three; the last is caught when its branch is merged (detector 1).
//!
//! Rule for filters: a filter may only remove findings for paths git reports as cleanly merged (not in the conflicted list of
//! `git merge-tree --write-tree`, and equal to its tree), and git's own merge is the arbiter for every detector that has a
//! filter: a conflicted path is never skipped, whatever its blob (a binary conflict taken as ours has parent 1's blob).
//!
//! Principle: every judgement is a three-way content judgement (base, mine, other, result), never a name or a count alone, and
//! each mechanism is tested with the others switched off (a test per detector that the others cannot satisfy). Git's own merge
//! of the two parents is the arbiter where one is needed: a file whose result equals it was merged, not taken.
//!
//! The gate must also run per commit, not only per merge: 85f326139, 439861fcf and 359be91b4 are commit-level drops that a
//! merge-level check cannot see.
//!
//! Octopus merges are not supported: they are reported as not measured (git has no automatic merge of more than two parents to
//! ask, and the history has none).
//!
//! Outcomes follow ADR 0089: clean, findings (exit 5, an error object in JSON mode) and not measured (a missing parent, a
//! shallow clone, an unparsable file, a git failure). Never a silent pass: whatever the check could not read is reported as
//! not measured. Generated files ([`generated`]) are skipped by all three detectors. Not done: `git cat-file --batch` (the
//! shared process runner closes standard input).

mod backwards;
pub mod branches_open;
mod command;
mod gates;
mod generated;
pub mod generator_step;
mod hakari;
mod hunks;
pub mod join_rows;
mod lost_test_check;
mod many;
pub mod member;
pub mod member_commit;
pub mod member_rule54;
pub mod member_slow;
mod member_trial;
pub mod merged_intake;
mod readded;
pub mod ready_check;
mod reland;
pub mod reland_branch;
mod report;
mod request;
pub(crate) mod reverted_base;
mod stale_base;
mod static_rows;
mod steps;
pub mod sync_member;
pub(crate) mod testnames;
pub mod tool_merge;
pub mod trial_dispatch;
mod whole_file;
pub use command::{command, command_json};
pub use many::{check_many, main_commit, merges_not_in};
use report::{clean_report, findings_text, not_measured};
pub use request::{answer_lines, check_synthetic};
use request::{resolve, write_reverted_step};
use steps::check;

use crate::git::{AutoMerge, Git, short};
use paddock_ci_config::settings::PADDOCK_MERGE_CHECK_CARGO;
use paddock_cli::outcome::{Sha, TreeId};
use paddock_cli::{CheckId, CliError, Exit, Outcome, Reason, Report, Subject, ToolVersion, UnixSeconds, Unmeasured, measure};
use serde_json::json;
use std::path::{Path, PathBuf};

/// What kind of problem a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// A file goes backwards against the first parent (a stale tree, a revert).
    Backwards,
    /// A parent's hunk is missing from the result.
    DroppedHunk,
    /// A parent's test is missing from the result.
    LostTest,
    /// The result brings back lines the first parent (the target) removed since the merge base.
    Readded,
    /// The result is one parent's version of a file the other parent changed too.
    WholeFile,
    /// `crates/paddock-workspace-hack` is not what `cargo hakari generate` writes for the result.
    WorkspaceHack,
}

impl Kind {
    fn name(self) -> &'static str {
        match self {
            Kind::Backwards => "backwards",
            Kind::DroppedHunk => "dropped-hunk",
            Kind::LostTest => "lost-test",
            Kind::Readded => "readded",
            Kind::WholeFile => "whole-file",
            Kind::WorkspaceHack => "workspace-hack",
        }
    }
}

/// One thing the merge lost.
#[derive(Debug, Clone)]
pub struct Finding {
    /// The detector.
    pub kind: Kind,
    /// The file, or the test name.
    pub subject: String,
    /// What is wrong and how to give a reason.
    pub detail: String,
    /// Lines that show it (where a dropped hunk was, and what it said); empty when the detail says it all.
    pub excerpts: Vec<String>,
    /// The earlier commit whose lines a backwards finding says the merge removed (full sha); `None` for every other finding.
    pub commit: Option<String>,
}

/// A check's result: the shared [`Outcome`] (ADR 0089; a pass is made only by `measure`, with evidence about the merge) and the
/// merge-specific findings behind it, which carry what the shared finding does not (kind, file, excerpts).
#[derive(Debug)]
pub struct Analysis {
    /// Clean or findings with evidence, or not measured, or broken.
    pub outcome: Outcome,
    /// The findings, in the order of the detectors (empty unless the outcome is `Findings`).
    pub found: Vec<Finding>,
}

/// A merge to check: its parents (first parent first), the result tree and the message that may carry reasons.
#[derive(Debug)]
pub struct Merge {
    /// Parent commits.
    pub parents: Vec<String>,
    /// The tree of the merge result.
    pub tree: String,
    /// The merge commit's message (empty when checking a branch before merging).
    pub message: String,
    /// The trailer block git read from the message ([`crate::trailers::TRAILERS_FORMAT`]): empty for a branch checked before merging.
    pub trailers: String,
    /// A name for output.
    pub label: String,
    /// The merge commit, when it exists (a branch checked before it is merged has none).
    pub commit: Option<String>,
    /// What to call the first parent (the target) and the second (the member) in messages: their names, or short hashes.
    pub target_name: String,
    /// See `target_name`.
    pub member_name: String,
}

impl Merge {
    /// A merge of `parents` (first parent first) with result `tree`: no message, no merge commit yet, and the parents' short ids as
    /// their names. Every construction site starts here and sets what it knows with the `with_*` methods, so a new field gets its
    /// default in one place and no site breaks.
    pub fn new(parents: Vec<String>, tree: impl Into<String>, label: impl Into<String>) -> Self {
        let name_of = |i: usize| parents.get(i).map(|p| short(p).to_string()).unwrap_or_default();
        let (target_name, member_name) = (name_of(0), name_of(1));
        Merge {
            parents,
            tree: tree.into(),
            message: String::new(),
            trailers: String::new(),
            label: label.into(),
            commit: None,
            target_name,
            member_name,
        }
    }

    /// The merge commit's message.
    pub fn with_message(mut self, message: impl Into<String>) -> Self {
        self.message = message.into();
        self
    }

    /// The merge commit's trailer block (git's reading of the message, [`crate::trailers::TRAILERS_FORMAT`]).
    pub fn with_trailers(mut self, trailers: impl Into<String>) -> Self {
        self.trailers = trailers.into();
        self
    }

    /// The merge commit, when it exists.
    pub fn with_commit(mut self, commit: Option<String>) -> Self {
        self.commit = commit;
        self
    }

    /// The names of the target (first parent) and the member (second parent) for messages.
    pub fn with_names(mut self, target: impl Into<String>, member: impl Into<String>) -> Self {
        self.target_name = target.into();
        self.member_name = member.into();
        self
    }

    /// What [`merged_intake`] is asked about this merge; `heads` are the heads of the branches it is on.
    fn asked<'a>(&'a self, heads: &'a [String]) -> merged_intake::Asked<'a> {
        merged_intake::Asked {
            label: &self.label,
            parents: &self.parents,
            commit: self.commit.as_deref(),
            heads,
        }
    }

    /// What a check of this merge is about: the merge commit and its tree, or (before it exists) the two parents joined by `+`.
    pub fn subject(&self) -> Subject {
        let sha = self.commit.clone().unwrap_or_else(|| self.parents.join("+"));
        Subject::Commit {
            sha: Sha::new(sha),
            tree: TreeId::new(self.tree.clone()),
        }
    }
}

/// What every detector reads: the repository, the merge's parents, its result tree and message, and the generated files.
pub struct Ctx<'a> {
    git: &'a Git<'a>,
    parents: &'a [String],
    tree: &'a str,
    message: &'a str,
    generated: &'a generated::Generated,
    /// The diff from each parent to the result, in parent order.
    diffs: &'a [Vec<crate::git_diff::FileDiff>],
    /// Git's own merge of the two parents, and the result's files.
    auto: &'a AutoMerge,
    result_blobs: &'a std::collections::HashMap<String, String>,
}

impl Ctx<'_> {
    /// Whether git merged `path` cleanly and the result is exactly that: nothing a parent added can be missing from it. A path
    /// git lists as conflicted is never clean, whatever its blob is (a binary conflict's blob is parent 1's).
    fn merged_cleanly(&self, path: &str) -> bool {
        !self.auto.conflicted.contains(path) && self.auto.blobs.get(path) == self.result_blobs.get(path)
    }
}

/// Runs the detectors over `merge`, as one measurement: the shared outcome comes only from `measure`, so a merge is clean only
/// when every detector ran, and the findings (and a panic, which is a broken check) cannot be turned into a pass.
pub fn analyze(git: &Git, merge: &Merge) -> Analysis {
    let found = std::cell::RefCell::new(Vec::new());
    let outcome = measure(
        CheckId::new("merge-check"),
        merge.subject(),
        ToolVersion::new(concat!("paddock-dev ", env!("CARGO_PKG_VERSION"))),
        UnixSeconds::now(),
        || {
            let list = run(git, merge).map_err(|why| Unmeasured::NotMeasured(Reason::new(why)))?;
            let shared = list
                .iter()
                .map(|f| paddock_cli::Finding::failing(format!("[{}] {}: {}", f.kind.name(), f.subject, f.detail)))
                .collect();
            *found.borrow_mut() = list;
            Ok(shared)
        },
    );
    Analysis {
        outcome,
        found: found.into_inner(),
    }
}

fn run(git: &Git, merge: &Merge) -> Result<Vec<Finding>, String> {
    if merge.parents.len() > 2 {
        return Err("octopus merges are not supported (git has no automatic merge of more than two parents to ask)".into());
    }
    // A shallow clone's history is cut: a parent, a merge base or an earlier blob may be missing, and what is missing cannot
    // be told from what is not there.
    if git.is_shallow()? {
        return Err("this clone is shallow, so parents, merge bases and earlier blobs may be missing (run `git fetch --unshallow`)".into());
    }
    for p in &merge.parents {
        if !git.has_commit(p)? {
            return Err(format!(
                "the parent {} is not in this clone (a shallow clone? run `git fetch --unshallow`)",
                crate::git::short(p)
            ));
        }
    }
    let first = merge.parents.first().ok_or("the merge has no parents")?;
    let tree = merge.tree.as_str();
    // One diff per parent, shared by the three detectors; the first parent's also serves the port.
    let diffs = merge.parents.iter().map(|p| diff_of(git, p, tree)).collect::<Result<Vec<_>, _>>()?;
    let paths: std::collections::BTreeSet<String> = diffs
        .iter()
        .flatten()
        .flat_map(|f| [f.path.clone(), f.old().to_string()])
        .filter(|p| !generated::by_name(p))
        .collect();
    let generated = generated::Generated::load(git, tree, &paths.into_iter().collect::<Vec<_>>())?;
    let mut out = Vec::new();
    let blobs = merge.parents.iter().map(|p| git.blob_ids(p)).collect::<Result<Vec<_>, _>>()?;
    let result_blobs = git.blob_ids(tree)?;
    // Git's own merge of two parents: what a file is when nothing but the three-way merge decides it.
    let auto = git.auto_merge(&merge.parents[0], &merge.parents[1])?;
    let cx = Ctx {
        git,
        parents: &merge.parents,
        tree,
        message: &merge.message,
        generated: &generated,
        diffs: &diffs,
        auto: &auto,
        result_blobs: &result_blobs,
    };
    for (i, parent) in merge.parents.iter().enumerate() {
        // The merge base of the first parent with the second; of a later parent with the first (an octopus has one per parent).
        let other = merge.parents.get(if i == 0 { 1 } else { i }).ok_or("the merge has one parent")?;
        let base = git
            .merge_base(first, other)?
            .ok_or_else(|| format!("no merge base for parent {}", i + 1))?;
        let base = base.as_str();
        let base_blobs = git.blob_ids(base)?;
        let listings = whole_file::Listings {
            parents: &blobs,
            base: &base_blobs,
            result: &result_blobs,
            auto: &auto,
        };
        out.extend(whole_file::check(&merge.parents, i, &listings, &merge.message, &generated));
        if i == 0 {
            out.extend(readded::check(&cx, base, &diffs[0])?);
        }
        if i > 0 {
            out.extend(backwards::check(&cx, parent, base, &diffs[0])?);
        }
        out.extend(hunks::check(&cx, i, base, &diffs[i])?);
        out.extend(lost_test_check::check(&cx, i, base, &diffs[i])?);
    }
    // Not a merge's own loss but a result that no longer generates: every merged branch can be right and the sum stale.
    match hakari::check(git, tree, &result_blobs, &hakari_program()) {
        Ok(found) => out.extend(found),
        // Alone, what hakari could not say is the merge's not-measured (exit 6); beside the detectors' findings (which fail, 5) it
        // is reported with them, never as a pass (ADR 0089).
        Err(why) if out.is_empty() => return Err(why),
        Err(why) => out.push(Finding {
            commit: None,
            kind: Kind::WorkspaceHack,
            subject: "cargo hakari generate --diff".into(),
            detail: format!("NOT MEASURED: {why}"),
            excerpts: Vec::new(),
        }),
    }
    Ok(out)
}

/// The program that runs `hakari`: `cargo`, or `PADDOCK_MERGE_CHECK_CARGO` (tests point it at a stand-in).
fn hakari_program() -> String {
    std::env::var(PADDOCK_MERGE_CHECK_CARGO.name).unwrap_or_else(|_| "cargo".into())
}

fn diff_of(git: &Git, from: &str, to: &str) -> Result<Vec<crate::git_diff::FileDiff>, String> {
    let mut args = vec!["diff"];
    args.extend(crate::git_diff::DIFF_FLAGS);
    args.extend([from, to]);
    crate::git_diff::parse(&git.text(&args)?)
}

/// Command line of `./dev merge check`.
pub struct Request {
    /// The repository root (default: found from the current folder).
    pub root: Option<PathBuf>,
    /// A merge commit.
    pub commit: Option<String>,
    /// A branch about to be merged, with `target`.
    pub branch: Option<String>,
    /// The branch it would be merged into.
    pub target: Option<String>,
    /// Run the generator checks of `docs/generators.toml` that the merge makes due (the commit form only; the checkout must be
    /// the merge result). `--no-generators` turns it off.
    pub generators: bool,
    /// Also run the heavy generators the merge made due (`--heavy-generators`); by default they are named as deferred to the final
    /// `./dev gen check --base origin/main` ([`generator_step::run`]).
    pub heavy_generators: bool,
    /// Run the member gate (`./dev check --pre-push --member-gate --base <merge>^1`) on the merge (the commit form only; the checkout must be
    /// the merge result). ADR 0098 WP-1; blocks ([`gates::ENFORCED`] is true).
    pub gates: bool,
    /// Write the merge message with the `Reverted:` lines a re-land explains to this file ([`reland`]; findings only).
    pub write_reverted: Option<PathBuf>,
    /// `--old-base-anyway <reason>`: let a member that lacks the train's base through, and print the reason ([`stale_base`]).
    pub old_base_anyway: Option<String>,
    /// `--no-trial <reason>`: with `gates`, do not read the member's own CI trial run, and print the reason ([`member_trial`]).
    pub no_trial: Option<String>,
    /// `--no-rule54 <reason>`: with `gates`, do not require the member's rule 54 trial (the apps it reaches switched on), and print the reason ([`member_rule54`], decisions 281 and 306).
    pub no_rule54: Option<String>,
    /// `--gates-base <ref>`: the base the member gate measures from, instead of the merge's first parent. A member's gate plans only
    /// that member's delta; the final gate of a train with `--gates-base origin/main` plans the whole train's rows, so the rows the push
    /// hook will ask for already have a pass on this tree and are reused, not run again (user, 2026-11-26).
    pub gates_base: Option<String>,
}

impl Request {
    /// The detectors alone, on the merge `commit` of the repository at `root`: no generator check, no member gate. Whoever wants more sets
    /// that field of it.
    pub fn of_commit(root: &Path, commit: &str) -> Request {
        Request {
            root: Some(root.to_path_buf()),
            commit: Some(commit.to_string()),
            branch: None,
            target: None,
            generators: false,
            heavy_generators: false,
            gates: false,
            write_reverted: None,
            old_base_anyway: None,
            no_trial: None,
            no_rule54: None,
            gates_base: None,
        }
    }
}

/// The steps after the detectors (the generator checks, the member gate), each under its own key of the JSON.
#[derive(Default)]
struct Steps(Vec<(&'static str, generator_step::Step)>);

impl Steps {
    fn push(&mut self, key: &'static str, step: Option<generator_step::Step>) {
        if let Some(s) = step {
            self.0.push((key, s));
        }
    }

    /// The steps' lines, one after the other.
    fn text(&self) -> Option<String> {
        (!self.0.is_empty()).then(|| self.0.iter().map(|(_, s)| s.text.join("\n")).collect::<Vec<_>>().join("\n"))
    }

    /// A stale file or a failing gate beats a step that could not look; `Ok` when none says more.
    fn exit(&self) -> Exit {
        let all: Vec<Exit> = self.0.iter().map(|(_, s)| s.exit).collect();
        [Exit::Findings, Exit::NotMeasured]
            .into_iter()
            .find(|e| all.contains(e))
            .unwrap_or(Exit::Ok)
    }

    fn data(&self) -> Vec<(&'static str, serde_json::Value)> {
        self.0.iter().map(|(k, s)| (*k, s.data.clone())).collect()
    }
}

/// Runs the check: the merge's label and its findings, or why it could not look.
/// The merge's label, its findings, the steps after the detectors and the outcome as the wire object (with its evidence).
type Checked = (String, Vec<Finding>, Steps, serde_json::Value);

/// Runs `a` and `b` at the same time and returns both results: the member gate beside the generated-file check, so the integrator waits
/// for the longer one. Each closure runs on a thread of its own inside one scope, so neither outlives the call.
fn both<A: Send, B: Send>(a: impl FnOnce() -> A + Send, b: impl FnOnce() -> B + Send) -> (A, B) {
    std::thread::scope(|s| {
        let hb = s.spawn(b);
        let ra = a();
        let rb = hb.join().unwrap_or_else(|e| std::panic::resume_unwind(e));
        (ra, rb)
    })
}

#[cfg(test)]
mod merge_tests {
    use super::{Finding, Kind, Merge, both, findings_text};
    use std::sync::{Condvar, Mutex};

    /// The member gate and the generated-file check run at the same time (user, 2026-11-26): each closure announces that it started and
    /// waits (bounded only as a hang detector, ER-12) until the other has started too. A serial `both` would never let the second start
    /// while the first waits, so the wait would end at its bound and the assertion below would fail: the test sees overlap by construction,
    /// not by timing. The results come back in call order.
    #[test]
    fn both_runs_the_two_closures_at_the_same_time_and_returns_their_results_in_order() {
        let started = (Mutex::new(0u32), Condvar::new());
        let meet = |me: &'static str| {
            let mut n = started.0.lock().unwrap();
            *n += 1;
            started.1.notify_all();
            let (n, timeout) = started.1.wait_timeout_while(n, paddock_testkit::HANG_GUARD, |n| *n < 2).unwrap();
            (me, *n, timeout.timed_out())
        };
        let (a, b) = both(|| meet("generators"), || meet("gates"));
        assert_eq!((a.0, b.0), ("generators", "gates"), "the results keep the call order");
        assert!(!a.2 && !b.2, "each saw the other start while it was itself in flight: {a:?} {b:?}");
        assert_eq!((a.1, b.1), (2, 2));
    }

    /// A panic in either closure reaches the caller (a failed step is never silently dropped).
    #[test]
    #[should_panic(expected = "the gates step broke")]
    fn a_panic_in_the_second_closure_reaches_the_caller() {
        let _ = both(|| 1, || -> u8 { panic!("the gates step broke") });
    }

    #[test]
    fn a_new_merge_names_its_parents_by_short_id_and_has_no_message_or_commit() {
        let m = Merge::new(vec!["1111111111111111".into(), "22222".into()], "tree", "label");
        assert_eq!((m.target_name.as_str(), m.member_name.as_str()), ("111111111", "22222"));
        assert_eq!(
            (m.message.as_str(), m.commit.as_deref(), m.tree.as_str(), m.label.as_str()),
            ("", None, "tree", "label")
        );
    }

    #[test]
    fn the_with_methods_set_only_their_own_field() {
        let m = Merge::new(vec!["a".into(), "b".into()], "t", "l")
            .with_message("msg")
            .with_commit(Some("c".into()))
            .with_names("main", "feat/x");
        assert_eq!((m.message.as_str(), m.commit.as_deref()), ("msg", Some("c")));
        assert_eq!((m.target_name.as_str(), m.member_name.as_str()), ("main", "feat/x"));
        assert_eq!(m.parents, ["a", "b"]);
    }

    /// ER-27: the `::error::` line, the one an annotation or a log filter keeps, names each finding (kind, path, reason) and not only
    /// their count, so a refusal of the trial or of a train merge says its cause without the lines above it.
    #[test]
    fn the_error_line_names_each_finding_with_its_kind_path_and_reason() {
        let finding = |kind, subject: &str, detail: &str| Finding {
            kind,
            subject: subject.into(),
            detail: detail.into(),
            excerpts: Vec::new(),
            commit: None,
        };
        let found = vec![
            finding(Kind::WholeFile, "docs/benchmarks.md", "taken whole from parent 2"),
            finding(Kind::DroppedHunk, "src/a.rs", "2 hunks missing"),
        ];
        let text = findings_text("trial", &found);
        let error = text.lines().find(|l| l.starts_with("::error::")).expect("an error line");
        for want in [
            "[whole-file] docs/benchmarks.md: taken whole from parent 2",
            "[dropped-hunk] src/a.rs: 2 hunks missing",
            "2 finding(s)",
        ] {
            assert!(error.contains(want), "{want} is missing from the error line: {error}");
        }
        assert_eq!(
            text.lines().filter(|l| l.starts_with("::error::")).count(),
            1,
            "one error line: {text}"
        );
    }
}
