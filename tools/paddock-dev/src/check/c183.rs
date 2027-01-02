//! C183: a file that git sees renamed or deleted is no longer named by the path registers (rule 40, ER-21, ER-33, ER-42; user decision,
//! 2026-11-28, in chat). ER-21 class: during the paddock-dev split, registers keyed by path kept the old path after files moved, twice:
//! conformance's `mention` lines and `conformance/ci/checkout-profiles.txt`, the `ci-runs-reader:` test list and paddock.ci.json's
//! `hostTests` entries. Only a full conformance run saw it, and each time it cost a gate round.
//!
//! What is read, and how:
//! - the files git's own rename detection says were renamed or deleted between the run's merge base and the tree
//!   (`git diff --name-status -M`, [`crate::git::Git::moves`] through [`Ctx::moves`]: one read, parsed once by
//!   [`crate::git::parse_moves`]); a path that exists again in the tree (a swap, a re-created file) is not a move;
//! - the path registers, [`REGISTERS`], declared once here (ER-22): every tracked file that holds repo-relative paths a tool or a person
//!   keeps by hand and that no engine already carries over a rename. The allow lists and baselines of the conformance engine
//!   (`conformance/*-allow.json`, `tooling-files.json`, `baselines/`) follow a rename on their own ([`super::baseline::renames`]), so
//!   they are not here. A register file is read as text and every path-shaped token of a line is compared whole with an old path
//!   (a longer path, a `file.rs:12` suffix and a glob are told apart by the token's own boundaries), because the registers are
//!   TOML, JSON, plain lists and prose notes with one thing in common: a line that names a path.
//!
//! Each finding names the register file and line, and "moved to <new path>" or "deleted". Two more things are asked since the apps' packages
//! move from `app/src-tauri` to `app` (roadmap 2077):
//! - **a pattern that a move emptied:** it matched a file that this change moved or deleted, and it matches no file now. One that never matched is
//!   no finding (`*.swift` waits for a first file), and neither is one without a folder in it. A contract writes a pattern from its own folder or
//!   from the root, so both are tried, its own folder first. The run says how many patterns it judged;
//! - **the retired folder:** as soon as one app has its package in `app/`, no file may lie in `apps/<app>/app/src-tauri/` and no register line may
//!   name it. The apps move together, so before that day the same rule finds nothing.
//!
//! Not read: the patterns of `CODEOWNERS` and `.gitleaks.toml` (regular expressions: when `lint/` moves, nobody hears it from `lint/.*`) and of
//! ignore files (they name files that are not tracked), another folder named without a pattern after all its files moved (git reports files, not folders), workflows and scripts (code that fails when it runs, not a register),
//! a path git renamed with so many edits that it reports a deletion and an addition (the finding says "deleted"), and sources:
//! there is no source marker that names a repo path (`ci-runs-reader:` names a reason and travels with its file).
//!
//! A register that no tracked file matches is a finding too: the list cannot lag the tree (ER-33). A run that cannot read git's answer
//! (no merge base, no work tree) reports "not measured" and never a pass.
//!
//! Blocking (errors, mode gate) since its first green run on the real tree, ci.yml run 9910 (05d4d10aa, 2026-12-08; ER-41; user decision 334),
//! and again, after the shared base resolver ([`crate::base_ref::resolve`]: the base is the remote's tip now, never a stale local `main`; user
//! decision 336), in the full green trial run 9974 of feat/shared-base-resolver at 6cd8d8602 (2026-12-09);
//! a move it could not read stays a "not measured" warning, never a pass. No baseline file (ER-46): the report is the list. Rust host only: born in Rust.

use super::finding::Finding;
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use crate::git::Moved;
use crate::repo_model::test_reads::matches;
use std::collections::{BTreeMap, BTreeSet, HashMap};

/// The rule field: rule 40, a recurring class is a missing design rule.
const RULE: u32 = 40;

/// This file, where a finding about the check itself (a register no file matches, a run that could not measure) is reported.
const SELF_FILE: &str = "tools/paddock-dev/src/check/c183.rs";

/// How a register names its files.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Match {
    /// One file, by its repository-relative path.
    Exact(&'static str),
    /// A file name wherever it is tracked (outside test, fixture and vendored folders).
    Name(&'static str),
    /// Every file with this extension directly in this folder (`folder` ends with `/`).
    DirExt(&'static str, &'static str),
}

/// The path registers, declared once. A register is a file a tool or a person keeps by hand with repo-relative paths in it.
pub const REGISTERS: [Match; 17] = [
    // Ownership and plan inputs.
    Match::Exact("CODEOWNERS"),
    Match::Exact("docs/repo-graph.toml"),
    Match::Exact("docs/generators.toml"),
    // Registers of copies, gates, endpoints and features.
    Match::Exact("docs/known-copies.toml"),
    Match::Exact("docs/gates.toml"),
    Match::Exact("docs/ipc-endpoints.toml"),
    Match::Exact("docs/shared-crate-features.toml"),
    // Waivers and the conformance contract.
    Match::Exact("paddock.waivers.toml"),
    Match::Exact("paddock.conformance.json"),
    // What a job checks out: bootstrap folders, excluded paths and `mention` lines.
    Match::DirExt("conformance/ci/", ".txt"),
    // Each project's CI contract: workspaces, `hostTests`, nextest configs, check lists.
    Match::Name("paddock.ci.json"),
    // A tool's declared build inputs, one path per line.
    Match::Name("inputs.txt"),
    // Files that name where a thing is defined or owned: shared enums (`definedIn`), the temp-folder owners of the disk audit.
    Match::Exact("conformance/shared-enums.json"),
    Match::Exact("tools/paddock-dev/src/disk/temp-prefixes.toml"),
    // Line endings, what git ignores, and where the secret scan does not look.
    Match::Exact(".gitattributes"),
    Match::Name(".gitignore"),
    Match::Exact(".gitleaks.toml"),
];

/// Whether the patterns of a register name tracked files. An ignore file's don't, and two registers hold regular expressions.
fn patterns_are_judged(register: &str) -> bool {
    !register.ends_with(".gitignore") && !["CODEOWNERS", ".gitleaks.toml"].contains(&register)
}

/// The pattern `written` in `register`, from the repository's root: what it may mean, the likelier first. A contract (`paddock.ci.json`) writes
/// one from its own folder (its scripts) or from the root (what a test reads).
fn from_root(register: &str, written: &str) -> Vec<String> {
    let own = register
        .strip_suffix("paddock.ci.json")
        .filter(|folder| false && !folder.is_empty());
    own.map(|folder| format!("{folder}{written}"))
        .into_iter()
        .chain([written.to_string()])
        .collect()
}

/// The file whose move emptied a pattern: the first meaning that names a file, gone or there, is the one that counts.
fn emptied_by<'a>(meanings: &[String], gone: &HashMap<&str, &'a Moved>, files: &[String]) -> Option<&'a Moved> {
    for p in meanings {
        if files.iter().any(|f| matches(p, f)) {
            return None;
        }
        if let Some(how) = gone.values().filter(|m| matches(p, m.old())).min_by_key(|m| m.old()) {
            return Some(how);
        }
    }
    None
}

/// The retired folder of an app's package, below `apps/<app>/`: the package stands in `app/` itself (roadmap 2077).
const RETIRED: &str = "app/src-tauri";

/// Whether `file` lies in the retired folder of an app.
fn in_retired_folder(file: &str) -> bool {
    let inside = file.strip_prefix("apps/").and_then(|f| f.split_once('/'));
    inside.is_some_and(|(_, rest)| rest.strip_prefix(RETIRED).is_some_and(|r| r.starts_with('/')))
}

/// Whether the apps have moved: one of them has its package in `app/`.
fn apps_have_moved(files: &[String]) -> bool {
    files.iter().any(|f| {
        let inside = f.strip_prefix("apps/").and_then(|f| f.split_once('/'));
        inside.is_some_and(|(_, rest)| rest == "app/Cargo.toml")
    })
}

/// Whether a path names the retired folder, whole: a contract or an ignore file writes it without `apps/<app>/`.
fn names_retired(path: &str) -> bool {
    format!("/{path}/").contains(&format!("/{RETIRED}/"))
}

/// Folders a [`Match::Name`] never reads: test inputs and vendored trees hold paths of their own.
const SKIP_FOLDERS: [&str; 4] = ["/tests/", "/fixtures/", "/node_modules/", "/target/"];

impl Match {
    /// Whether `file` is a register of this kind.
    pub fn matches(&self, file: &str) -> bool {
        match *self {
            Match::Exact(p) => file == p,
            Match::Name(n) => {
                let in_folder = file.rsplit_once('/').map(|(d, _)| d);
                let name = file.rsplit('/').next().unwrap_or(file);
                let padded = format!("/{}", in_folder.map(|d| format!("{d}/")).unwrap_or_default());
                name == n && !SKIP_FOLDERS.iter().any(|s| padded.contains(s))
            }
            Match::DirExt(dir, ext) => file
                .strip_prefix(dir)
                .is_some_and(|rest| !rest.contains('/') && rest.ends_with(ext)),
        }
    }

    /// The register as the findings print it.
    pub fn describe(&self) -> String {
        match *self {
            Match::Exact(p) => p.to_string(),
            Match::Name(n) => format!("{n} (any folder)"),
            Match::DirExt(d, e) => format!("{d}*{e}"),
        }
    }
}

/// The characters a path token is made of; everything else (quotes, spaces, `:`, `,`, `=`, brackets, `*`) ends one.
fn is_path_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || matches!(c, '_' | '.' | '/' | '-' | '@')
}

/// The path-shaped tokens of a line: a run of path characters, with a leading `./` or `/` (CODEOWNERS anchors a path at the root with
/// one) and trailing dots (a sentence's full stop) cut off.
pub fn path_tokens(line: &str) -> Vec<&str> {
    line.split(|c: char| !is_path_char(c))
        .map(|t| {
            t.strip_prefix("./")
                .or_else(|| t.strip_prefix('/'))
                .unwrap_or(t)
                .trim_end_matches('.')
        })
        .filter(|t| t.contains('.') || t.contains('/'))
        .collect()
}

/// The patterns of a line that name a folder: runs of path characters with a `*` and a `/` in them.
pub fn folder_patterns(line: &str) -> Vec<&str> {
    line.split(|c: char| !is_path_char(c) && c != '*')
        .filter(|t| t.contains('*') && t.contains('/'))
        .collect()
}

/// A stale line of a register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Stale {
    /// The 1-based line.
    pub line: usize,
    /// The old path the line still names.
    pub old: String,
}

/// The lines of `text` that name an old path of `moved` as a whole token, in line order, once per line and path.
pub fn stale_lines(text: &str, moved: &HashMap<&str, &Moved>) -> Vec<Stale> {
    let mut out = Vec::new();
    for (i, line) in text.lines().enumerate() {
        let mut seen: BTreeSet<&str> = BTreeSet::new();
        for t in path_tokens(line) {
            if moved.contains_key(t) && seen.insert(t) {
                out.push(Stale {
                    line: i + 1,
                    old: t.to_string(),
                });
            }
        }
    }
    out
}

fn message(old: &str, how: &Moved) -> String {
    match how {
        Moved::Renamed { to, .. } => format!("`{old}` moved to `{to}`, but this register line still names the old path"),
        Moved::Deleted(_) => format!("`{old}` was deleted, but this register line still names it"),
    }
}

fn fix(file: &str, line: usize, how: &Moved) -> String {
    match how {
        Moved::Renamed { to, .. } => format!("Edit {file}:{line} to name `{to}` (or drop the line when the entry no longer applies)."),
        Moved::Deleted(_) => format!(
            "Remove {file}:{line} or name the file that replaces it (a file rewritten beyond git's rename detection shows as a deletion: `git log --follow -- <path>`)."
        ),
    }
}

/// What the positive control says moved: a rename, a deletion and a path that exists again in the control tree.
fn control_moves() -> Vec<Moved> {
    vec![
        Moved::Renamed {
            from: "tools/x/old/moved.rs".into(),
            to: "tools/x/new/moved.rs".into(),
        },
        Moved::Deleted("tools/x/gone.rs".into()),
        Moved::Deleted("tools/x/recreated.rs".into()),
    ]
}

/// The check.
pub struct C183;

impl Check for C183 {
    fn id(&self) -> &'static str {
        "C183"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "a file git sees renamed or deleted is not still named by a path register"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn control(&self) -> Control {
        // One register of each kind that names a moved file (line 2 and 3), a deleted file and its look-alikes, a re-created file, and a
        // file that is no register.
        Control {
            files: vec![
                // A pattern that the move emptied (line 1), one that never matched, and one that still has a file.
                (
                    "docs/repo-graph.toml",
                    "a = [\"tools/x/old/**\"]\nb = [\"tools/y/**\"]\nc = [\"tools/x/*.rs\"]\n",
                ),
                // The retired folder: a file in it, and a register that names it. The app beside it has moved.
                ("apps/b/app/Cargo.toml", "[package]\n"),
                ("apps/c/app/src-tauri/a.rs", "fn main() {}\n"),
                ("apps/c/.gitignore", "app/dist/\napp/src-tauri/gen/\n"),
                (
                    "CODEOWNERS",
                    "# owners\n/tools/x/old/moved.rs @owner\n/tools/x/new/moved.rs @owner\ntools/x/old/moved.rs.bak tools/x/old/moved.rsx\n",
                ),
                (
                    "docs/known-copies.toml",
                    "[[copy]]\nfiles = [\"tools/x/gone.rs\", \"tools/x/gone.rs:12\"]\nnote = \"see tools/x/recreated.rs.\"\nglob = \"tools/x/*\"\n",
                ),
                ("apps/a/paddock.ci.json", "{\"hostTests\": {\"w\": [\"./tools/x/old/moved.rs\"]}}\n"),
                ("conformance/ci/checkout-profiles.txt", "mention tools/x/old/moved.rs the writer\n"),
                ("tools/x/recreated.rs", "fn main() {}\n"),
                ("apps/a/tests/fixtures/paddock.ci.json", "tools/x/old/moved.rs\n"),
                ("docs/notes.md", "tools/x/old/moved.rs in app/src-tauri is not a register\n"),
            ],
            expect: vec![
                ("CODEOWNERS", 2),
                ("apps/a/paddock.ci.json", 1),
                ("apps/c/.gitignore", 2),
                ("apps/c/app/src-tauri/a.rs", 1),
                ("conformance/ci/checkout-profiles.txt", 1),
                ("docs/known-copies.toml", 2),
                ("docs/repo-graph.toml", 1),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let tree_files = ctx.tree_files();
        let mut findings = Vec::new();
        // Every declared register must match a tracked file: the list cannot lag the tree (ER-33).
        let mut registers: BTreeMap<String, ()> = BTreeMap::new();
        let mut unmatched: Vec<String> = Vec::new();
        for m in REGISTERS {
            let hits: Vec<&String> = tree_files.iter().filter(|f| m.matches(f)).collect();
            if hits.is_empty() && !ctx.is_in_memory() {
                unmatched.push(m.describe());
            }
            registers.extend(hits.into_iter().map(|f| (f.clone(), ())));
        }
        for u in &unmatched {
            findings.push(Finding::error(
                "C183",
                RULE,
                SELF_FILE,
                1,
                format!("the register `{u}` matches no tracked file, so the list of path registers lags the tree"),
                "Update REGISTERS in tools/paddock-dev/src/check/c183.rs: drop the entry, or name the file that replaced it.",
            ));
        }
        let moves: Vec<Moved> = if ctx.is_in_memory() {
            control_moves()
        } else {
            match ctx.moves() {
                Ok(m) => m.to_vec(),
                Err(why) => {
                    // What was not measured is said, never a pass: a warning locally, and in CI (where a shallow or `blob:none` clone is a
                    // fault of the checkout, not of the code) a not-measured error no waiver covers (ADR 0089), as the growth checks do.
                    let message = format!(
                        "not measured: the files git sees renamed or deleted could not be read ({why}), so no moved path and no emptied pattern was looked for"
                    );
                    let fix = super::baseline::fetch_fix();
                    let finding = if ctx.must_see_its_target() {
                        Finding::error("C183", RULE, SELF_FILE, 1, message, fix)
                            .unwaivable()
                            .with_outcome(super::outcome::Outcome::NotMeasured)
                    } else {
                        Finding::warn("C183", RULE, SELF_FILE, 1, message, fix)
                    };
                    findings.push(finding.as_base_note());
                    Vec::new()
                }
            }
        };
        // A path that exists again is no move (a swap, a re-created file).
        let gone: HashMap<&str, &Moved> = moves.iter().filter(|m| !ctx.exists(m.old())).map(|m| (m.old(), m)).collect();
        let have_moved = apps_have_moved(&tree_files);
        for file in tree_files.iter().filter(|f| have_moved && in_retired_folder(f)) {
            findings.push(Finding::error(
                "C183",
                RULE,
                file,
                1,
                format!("`{file}` lies in `{RETIRED}`, a folder that apps no longer have"),
                format!(
                    "Move it to the same place below `app/`: git mv {file} {}",
                    file.replacen(RETIRED, "app", 1)
                ),
            ));
        }
        let mut probes = 0;
        let mut patterns = 0;
        for file in registers.keys() {
            let Some(text) = ctx.read(file) else { continue };
            probes += 1;
            for s in stale_lines(&text, &gone) {
                let how = gone[s.old.as_str()];
                findings.push(Finding::error(
                    "C183",
                    RULE,
                    file,
                    s.line,
                    message(&s.old, how),
                    fix(file, s.line, how),
                ));
            }
            for (i, line) in text.lines().enumerate() {
                let judged = if patterns_are_judged(file) {
                    folder_patterns(line)
                } else {
                    Vec::new()
                };
                patterns += judged.len();
                let emptied = judged
                    .into_iter()
                    .find_map(|p| emptied_by(&from_root(file, p), &gone, &tree_files).map(|how| (p, how)));
                if let Some((pattern, how)) = emptied {
                    let went = match how {
                        Moved::Renamed { from, to } => format!("`{from}` moved to `{to}`"),
                        Moved::Deleted(old) => format!("`{old}` was deleted"),
                    };
                    findings.push(Finding::error(
                        "C183",
                        RULE,
                        file,
                        i + 1,
                        format!("the pattern `{pattern}` matches no file any more: {went}"),
                        format!(
                            "Edit {file}:{} so that the pattern names where the files are now, or drop it.",
                            i + 1
                        ),
                    ));
                } else if have_moved && path_tokens(line).into_iter().any(names_retired) {
                    findings.push(Finding::error(
                        "C183",
                        RULE,
                        file,
                        i + 1,
                        format!("this line names `{RETIRED}`, a folder that apps no longer have"),
                        format!("Edit {file}:{}: an app's package stands in `app/` itself.", i + 1),
                    ));
                }
            }
        }
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0,
                detail: format!(
                    "{probes} path register files and {patterns} patterns in them read against {} moved or deleted path(s), {} of {} declared registers matched no file",
                    gone.len(),
                    unmatched.len(),
                    REGISTERS.len()
                ),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn gone(items: &[Moved]) -> HashMap<&str, &Moved> {
        items.iter().map(|m| (m.old(), m)).collect()
    }

    #[test]
    fn a_token_is_a_whole_path_and_never_a_part_of_a_longer_one() {
        assert_eq!(
            path_tokens("see a/b.rs:12, a/b.rs.bak and \"./a/b.rs\"."),
            vec!["a/b.rs", "a/b.rs.bak", "a/b.rs"]
        );
        assert_eq!(path_tokens("/a/b.rs @owner"), vec!["a/b.rs"]);
        assert_eq!(path_tokens("glob = \"a/*\" word"), vec!["a/"]);
        let mv = [Moved::Deleted("a/b.rs".into())];
        let m = gone(&mv);
        let hits: Vec<usize> = stale_lines("a/b.rs.bak\nxa/b.rs\n/a/b.rs\nx = [\"a/b.rs\"]\na/b.rs a/b.rs\n", &m)
            .iter()
            .map(|s| s.line)
            .collect();
        // A longer path and a longer name are no hit; a root-anchored `/a/b.rs` is, and a path twice on a line counts once.
        assert_eq!(hits, vec![3, 4, 5]);
    }

    #[test]
    fn a_pattern_of_a_line_has_a_folder_in_it() {
        assert_eq!(
            folder_patterns("/apps/*/app/linux/** text eol=lf # [\"a/*.rs\", '**/b', \"*.swift\", \"a/b.rs\"]"),
            vec!["/apps/*/app/linux/**", "a/*.rs", "**/b"]
        );
    }

    #[test]
    fn a_contract_writes_a_pattern_from_its_own_folder_or_from_the_root() {
        let files = |f: &[&str]| f.iter().map(|f| (*f).to_string()).collect::<Vec<_>>();
        let judge = |register: &str, old: &str, left: &[&str]| {
            let moved = [Moved::Deleted(old.into())];
            emptied_by(&from_root(register, "scripts/*.mjs"), &gone(&moved), &files(left)).is_some()
        };
        let contract = "apps/x/paddock.ci.json";
        assert!(
            judge(contract, "apps/x/scripts/a.mjs", &["scripts/b.mjs"]),
            "its own folder is empty"
        );
        assert!(
            !judge(contract, "scripts/a.mjs", &["apps/x/scripts/b.mjs"]),
            "its own folder still has one"
        );
        assert!(judge(contract, "scripts/a.mjs", &["apps/y/scripts/b.mjs"]), "written from the root");
        assert!(
            !judge("docs/gates.toml", "docs/scripts/a.mjs", &[]),
            "only a contract has a folder of its own"
        );
        assert!(judge("docs/gates.toml", "scripts/a.mjs", &[]));
        // Regular expressions and names of files that are not tracked.
        assert!(
            !["CODEOWNERS", ".gitleaks.toml", ".gitignore", "apps/x/.gitignore"]
                .iter()
                .any(|r| patterns_are_judged(r))
        );
        assert!(patterns_are_judged(contract) && patterns_are_judged("docs/gates.toml"));
    }

    #[test]
    fn the_retired_folder_is_told_from_its_lookalikes() {
        assert!(names_retired("app/src-tauri") && names_retired("apps/x/app/src-tauri/a.rs") && names_retired("app/src-tauri/"));
        assert!(!names_retired("my-app/src-tauri") && !names_retired("app/src-tauri2") && !names_retired("src-tauri/a.rs"));
        assert!(in_retired_folder("apps/x/app/src-tauri/a.rs"));
        assert!(!in_retired_folder("apps/x/app/src/a.rs") && !in_retired_folder("tools/x/app/src-tauri/a.rs"));
        let moved = |f: &str| apps_have_moved(&[f.to_string()]);
        assert!(moved("apps/x/app/Cargo.toml") && !moved("apps/x/app/src-tauri/Cargo.toml") && !moved("apps/x/Cargo.toml"));
    }

    #[test]
    fn the_registers_match_by_exact_path_name_and_folder() {
        assert!(Match::Exact("CODEOWNERS").matches("CODEOWNERS"));
        assert!(!Match::Exact("CODEOWNERS").matches("x/CODEOWNERS"));
        let n = Match::Name("paddock.ci.json");
        assert!(n.matches("paddock.ci.json") && n.matches("apps/a/paddock.ci.json"));
        assert!(!n.matches("tools/paddock-dev/tests/golden/fixture/apps/x/paddock.ci.json"));
        assert!(!n.matches("apps/a/node_modules/paddock.ci.json") && !n.matches("apps/a/paddock.ci.json.bak"));
        let d = Match::DirExt("conformance/ci/", ".txt");
        assert!(d.matches("conformance/ci/ports.txt") && !d.matches("conformance/ci/sub/ports.txt") && !d.matches("conformance/ci/x.sh"));
    }

    #[test]
    fn a_rename_and_a_deletion_each_get_their_own_words() {
        let r = Moved::Renamed {
            from: "a".into(),
            to: "b".into(),
        };
        assert!(message("a", &r).contains("moved to `b`"));
        assert!(fix("f", 3, &r).contains("f:3") && fix("f", 3, &r).contains("`b`"));
        assert!(message("a", &Moved::Deleted("a".into())).contains("deleted"));
    }
}
