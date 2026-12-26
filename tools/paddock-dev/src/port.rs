//! `./dev port claim` and the claim half of `port retire` (user decision 402): one builder at a time ports a JavaScript check or
//! script. `claim` pushes `refs/paddock/ports/<key>` to origin through [`check_ids::take_ref`], the very mechanism of
//! `check new-id --reserve` (a push that creates a ref fails when it exists, so the server decides which builder gets it, ER-22);
//! `retire` drops the claim when the port lands. A claim whose source is already gone is refused: the port was retired.

use crate::check_ids::{self, RefTaken};
use crate::input_hash::{Exec, Real};
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::path::{Path, PathBuf};

/// Where the claims live on origin: one ref per port.
pub const CLAIM_REFS: &str = "refs/paddock/ports";
/// The folder of the JavaScript check modules a `C<n>` key names.
const CHECKS_DIR: &str = "conformance/src/checks";

/// The key of a claim: `C06` for a check id (any case), else the repository-relative path as a ref-safe slug.
pub fn key_of(what: &str) -> Result<String, CliError> {
    let w = what.trim();
    if let Some(n) = w
        .strip_prefix(['C', 'c'])
        .filter(|n| !n.is_empty() && n.chars().all(|c| c.is_ascii_digit()))
    {
        return Ok(format!("C{n}"));
    }
    let k = check_ids::slug(w.trim_start_matches("./"));
    if k.is_empty() {
        return Err(
            CliError::usage(format!("port: '{what}' is neither a check id (C06) nor a file path."))
                .with_hint("Pass the check id or the repository-relative path of the old file."),
        );
    }
    Ok(k)
}

/// The ref of a claim key.
pub fn claim_ref(key: &str) -> String {
    format!("{CLAIM_REFS}/{key}")
}

/// True when the thing to port still exists in the tree at `root`: the module of check `C<n>`, or the file at the path.
fn source_exists(root: &Path, what: &str, key: &str) -> std::io::Result<bool> {
    if let Some(n) = key.strip_prefix('C') {
        let prefix = format!("C{n}-");
        let found = match there(std::fs::read_dir(root.join(CHECKS_DIR))) {
            There::Yes(found) => found,
            There::No => return Ok(false),
            There::NotKnown(e) => return Err(e),
        };
        for e in found {
            if e?.file_name().to_string_lossy().starts_with(&prefix) {
                return Ok(true);
            }
        }
        return Ok(false);
    }
    root.join(what.trim_start_matches("./")).try_exists()
}

/// Claims `what` for `owner` on origin. `Held` by another builder is a refusal naming the ref; a source already gone is a refusal too.
pub fn claim(exec: &dyn Exec, root: &Path, what: &str, owner: &str, today: &str) -> Result<Report, CliError> {
    let key = key_of(what)?;
    let source = source_exists(root, what, &key);
    if !source.map_err(|e| CliError::failure(format!("::error::port claim: {what} cannot be looked at: {e}; no claim was made.")))? {
        return Err(CliError::refused(format!(
            "::error::port claim: {what} is not in this tree, so the port is already retired (or the name is wrong); no claim was made."
        ))
        .with_hint("Fetch and merge origin/main, then check the path or id."));
    }
    let r = claim_ref(&key);
    match check_ids::take_ref(exec, root, &r, &format!("{key} {owner} {today}\n"))? {
        RefTaken::Ours => Ok(Report::new(
            json!({ "key": key, "ref": r, "claimed": true }),
            format!("{key}\nclaimed for {owner} ({r})"),
        )),
        RefTaken::Held => Err(CliError::refused(format!(
            "::error::port claim: {key} is claimed by another builder ({r} exists on origin)."
        ))
        .with_hint("Pick another check or script; `git ls-remote origin 'refs/paddock/ports/*'` lists the claims.")),
    }
}

/// True when origin holds a claim on `key` now (one `git ls-remote`).
pub fn claimed(exec: &dyn Exec, root: &Path, key: &str) -> Result<bool, CliError> {
    Ok(!exec
        .run("git", &["ls-remote", "origin", &claim_ref(key)], root, None)?
        .trim()
        .is_empty())
}

/// Drops the claim on `what` at landing. A claim that is already gone is a note, not an error (the port may be retired twice).
pub fn release(exec: &dyn Exec, root: &Path, what: &str) -> Result<Report, CliError> {
    let key = key_of(what)?;
    let r = claim_ref(&key);
    if !claimed(exec, root, &key)? {
        return Ok(Report::new(
            json!({ "key": key, "released": false }),
            format!("{key}: no claim on origin (already retired)"),
        ));
    }
    exec.run("git", &["push", "--quiet", "origin", &format!(":{r}")], root, None)
        .map_err(|e| {
            CliError::failure(format!("::error::port retire: the claim {r} could not be dropped on origin: {e}"))
                .with_hint("Check the network and your push rights, then run it again.")
        })?;
    Ok(Report::new(
        json!({ "key": key, "released": true }),
        format!("{key}: claim dropped ({r})"),
    ))
}

/// `./dev port claim <what>`.
pub fn claim_command(what: &str, owner: Option<String>, root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim())
        }
    };
    let owner = owner.unwrap_or_else(|| "builder".into());
    claim(&Real, &root, what, &owner, &crate::check::today_utc())
}

/// The claim key of a deleted file when it is JavaScript or shell tooling (the files C173 counts): a check module is its id, any other
/// file its path slug. Test and fixture files are not claimed.
pub fn key_of_deleted(path: &str) -> Option<String> {
    use crate::check::c173::is_tooling_file;
    if !is_tooling_file(path) || path.contains("/test/") || path.ends_with(".test.mjs") {
        return None;
    }
    if let Some(rest) = path.strip_prefix("conformance/src/checks/C")
        && let Some((n, _)) = rest.split_once('-')
        && !n.is_empty()
        && n.chars().all(|c| c.is_ascii_digit())
    {
        return Some(format!("C{n}"));
    }
    key_of(path).ok()
}

/// The deleted tooling files of `files` that no claim in `claims` (the key list `ls-remote` printed) covers: `(key, path)`.
pub fn unclaimed(files: &[String], claims: &[String]) -> Vec<(String, String)> {
    files
        .iter()
        .filter_map(|f| Some((key_of_deleted(f)?, f.clone())))
        .filter(|(k, _)| !claims.contains(k))
        .collect()
}

/// The keys of the claims on origin now: one `git ls-remote`. A remote that cannot be read is not measured (ER-33), never a pass.
pub fn claims(exec: &dyn Exec, root: &Path) -> Result<Vec<String>, CliError> {
    let pattern = format!("{CLAIM_REFS}/*");
    let out = exec.run("git", &["ls-remote", "origin", &pattern], root, None).map_err(|e| {
        CliError::new(
            paddock_cli::Exit::NotMeasured,
            format!("::error::port guard: the claims on origin could not be read (git ls-remote origin {pattern}): {e}"),
        )
        .with_hint("Check the network and `git remote -v`; this is not a finding in your change.")
    })?;
    Ok(out
        .lines()
        .filter_map(|l| {
            l.split_once('\t')?
                .1
                .trim()
                .strip_prefix(CLAIM_REFS)?
                .strip_prefix('/')
                .map(String::from)
        })
        .collect())
}

/// `a..b` as `a...b`: the change from the merge base of `a` and `b` to `b`, the branch's own diff. A range already written with three dots
/// is kept.
pub fn own_range(range: &str) -> String {
    match range.split_once("..") {
        Some((a, b)) if !b.starts_with('.') => format!("{a}...{b}"),
        _ => range.to_string(),
    }
}

/// The push row: every tooling file `range` deletes has a claim on origin. A missing claim fails the row (decisions 375 and 402: a check lands at zero findings, no report-only phase). It judges only the
/// branch's own change: the range is read against its merge base (`a...b`), so a deletion already on main is never this branch's.
/// An unreadable origin is not measured (ER-33), never a pass.
pub fn guard(exec: &dyn Exec, root: &Path, range: &str) -> Result<Report, CliError> {
    let own = own_range(range);
    let out = exec.run("git", &["diff", "--diff-filter=D", "--name-only", "-z", &own], root, None)?;
    let files: Vec<String> = out.split('\0').filter(|f| !f.is_empty()).map(String::from).collect();
    let candidates: Vec<(String, String)> = files.iter().filter_map(|f| Some((key_of_deleted(f)?, f.clone()))).collect();
    if candidates.is_empty() {
        return Ok(Report::new(
            json!({ "deleted": 0 }),
            "no JavaScript or shell tooling file is deleted",
        ));
    }
    let missing = unclaimed(&files, &claims(exec, root)?);
    if missing.is_empty() {
        return Ok(Report::new(
            json!({ "deleted": candidates.len() }),
            format!("{} deleted tooling file(s), each claimed", candidates.len()),
        ));
    }
    let lines: Vec<String> = missing
        .iter()
        .map(|(k, p)| format!("::error::port guard: {p} is deleted but {k} has no claim on origin ({CLAIM_REFS}/{k})."))
        .collect();
    Err(CliError::refused(lines.join("\n"))
        .with_hint("Run `./dev port claim <id or file>` first (one builder ports one file), then push again."))
}

/// `./dev port guard`.
pub fn guard_command(range: &str, root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = match root {
        Some(r) => r,
        None => {
            let cwd = std::env::current_dir().map_err(|e| CliError::failure(format!("The current folder cannot be read: {e}.")))?;
            PathBuf::from(Real.run("git", &["rev-parse", "--show-toplevel"], &cwd, None)?.trim())
        }
    };
    guard(&Real, &root, range)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::BTreeMap;
    use std::sync::Mutex;

    /// A fake origin shared by every claimant: refs to blob text, creation refused when the ref exists.
    #[derive(Default)]
    struct Origin(Mutex<BTreeMap<String, String>>);

    impl Exec for Origin {
        fn run(&self, _p: &str, args: &[&str], _cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
            let mut refs = self.0.lock().unwrap();
            match args {
                ["hash-object", ..] => Ok(format!(
                    "blob-{}\n",
                    String::from_utf8_lossy(stdin.unwrap()).trim().replace(' ', "_")
                )),
                ["push", "--quiet", "origin", spec] => {
                    if let Some(r) = spec.strip_prefix(':') {
                        return refs
                            .remove(r)
                            .map(|_| String::new())
                            .ok_or_else(|| CliError::failure("no such ref"));
                    }
                    let (blob, r) = spec.split_once(':').unwrap();
                    if refs.contains_key(r) {
                        return Err(CliError::failure("rejected: ref exists"));
                    }
                    refs.insert(r.to_string(), blob.to_string());
                    Ok(String::new())
                }
                ["ls-remote", "origin", r] => Ok(refs.get(*r).map(|b| format!("{b}\t{r}\n")).unwrap_or_default()),
                other => Err(CliError::failure(format!("unexpected git {other:?}"))),
            }
        }
    }

    fn tree_with_c06() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join(CHECKS_DIR)).unwrap();
        std::fs::write(d.path().join(CHECKS_DIR).join("C06-key-strip.mjs"), "x").unwrap();
        d
    }

    #[test]
    fn keys_name_a_check_id_or_a_path_slug() {
        assert_eq!(key_of("c6").unwrap(), "C6");
        assert_eq!(key_of("C06").unwrap(), "C06");
        assert_eq!(key_of("./scripts/new-app.mjs").unwrap(), "scripts-new-app.mjs");
        assert!(key_of("  ").is_err());
    }

    /// Two builders race for one check from threads: exactly one gets it, the other is refused and names the ref.
    #[test]
    fn two_claimants_racing_leave_exactly_one_owner() {
        let (origin, tree) = (Origin::default(), tree_with_c06());
        let results: Vec<Result<Report, CliError>> = std::thread::scope(|s| {
            let hs: Vec<_> = ["a", "b"]
                .into_iter()
                .map(|who| {
                    let (o, p) = (&origin, tree.path());
                    s.spawn(move || claim(o, p, "C06", who, "2026-12-13"))
                })
                .collect();
            hs.into_iter().map(|h| h.join().unwrap()).collect()
        });
        assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
        let lost = results.into_iter().find_map(Result::err).unwrap();
        assert!(format!("{lost:?}{lost}").contains("refs/paddock/ports/C06"));
        assert_eq!(origin.0.lock().unwrap().len(), 1);
    }

    /// The same builder claiming twice keeps its claim (a lost reply is not a loss).
    #[test]
    fn a_claim_held_with_the_same_blob_is_ours_again() {
        let (origin, tree) = (Origin::default(), tree_with_c06());
        claim(&origin, tree.path(), "C06", "a", "2026-12-13").unwrap();
        claim(&origin, tree.path(), "C06", "a", "2026-12-13").unwrap();
        assert!(claim(&origin, tree.path(), "C06", "b", "2026-12-13").is_err());
    }

    /// A port whose source is gone (retired) cannot be claimed, and its claim is dropped once; a second retire is a note.
    #[test]
    fn a_retired_port_cannot_be_claimed_and_a_second_retire_is_a_note() {
        let (origin, tree) = (Origin::default(), tree_with_c06());
        claim(&origin, tree.path(), "C06", "a", "d").unwrap();
        let r = release(&origin, tree.path(), "C06").unwrap();
        assert_eq!(r.json()["released"], true);
        assert!(origin.0.lock().unwrap().is_empty());
        std::fs::remove_file(tree.path().join(CHECKS_DIR).join("C06-key-strip.mjs")).unwrap();
        let e = claim(&origin, tree.path(), "C06", "b", "d").err().unwrap();
        assert!(format!("{e:?}{e}").contains("already retired"));
        assert!(origin.0.lock().unwrap().is_empty(), "a refused claim takes nothing");
        assert_eq!(release(&origin, tree.path(), "C06").unwrap().json()["released"], false);
    }

    #[test]
    fn a_deleted_tooling_file_needs_its_claim_and_a_test_or_fixture_does_not() {
        let files: Vec<String> = [
            "conformance/src/checks/C06-key-strip.mjs",
            "scripts/old.mjs",
            "conformance/test/c06-key-strip.test.mjs",
            "tools/x/tests/fixtures/a.mjs",
            "docs/note.md",
        ]
        .map(String::from)
        .into();
        let all = unclaimed(&files, &[]);
        assert_eq!(
            all,
            vec![("C06".into(), files[0].clone()), ("scripts-old.mjs".into(), files[1].clone())]
        );
        assert_eq!(unclaimed(&files, &["C06".into()]).len(), 1);
        assert!(unclaimed(&files, &["C06".into(), "scripts-old.mjs".into()]).is_empty());
    }

    /// The guard through a fake git: a deletion with no claim is refused; with the claim it passes; an unreadable origin is not measured.
    #[test]
    fn own_range_reads_the_branchs_own_change_not_what_main_deleted() {
        assert_eq!(own_range("origin/main..HEAD"), "origin/main...HEAD");
        assert_eq!(own_range("a...b"), "a...b");
        assert_eq!(own_range("abc123"), "abc123");
    }

    #[test]
    fn the_guard_diffs_from_the_merge_base() {
        use std::cell::RefCell;
        struct Seen(RefCell<Vec<String>>);
        impl Exec for Seen {
            fn run(&self, _p: &str, args: &[&str], _c: &Path, _s: Option<&[u8]>) -> Result<String, CliError> {
                self.0.borrow_mut().push(args.join(" "));
                Ok(String::new())
            }
        }
        let s = Seen(RefCell::new(vec![]));
        guard(&s, Path::new("."), "origin/main..HEAD").unwrap();
        assert!(s.0.borrow()[0].ends_with("origin/main...HEAD"), "{:?}", s.0.borrow());
    }

    #[test]
    fn the_guard_refuses_an_unclaimed_deletion_and_is_not_measured_without_origin() {
        struct G {
            deleted: &'static str,
            claims: Option<&'static str>,
        }
        impl Exec for G {
            fn run(&self, _p: &str, args: &[&str], _c: &Path, _s: Option<&[u8]>) -> Result<String, CliError> {
                match args {
                    ["diff", ..] => Ok(self.deleted.into()),
                    ["ls-remote", ..] => self.claims.map(String::from).ok_or_else(|| CliError::failure("no network")),
                    o => Err(CliError::failure(format!("unexpected {o:?}"))),
                }
            }
        }
        let d = Path::new(".");
        let del = "scripts/old.mjs\0docs/a.md\0";
        // Red: an unclaimed deletion fails the row and names the claim to make.
        let e = guard(
            &G {
                deleted: del,
                claims: Some(""),
            },
            d,
            "a..b",
        )
        .err()
        .unwrap();
        assert_eq!(e.exit, paddock_cli::Exit::Refused);
        assert!(format!("{e:?}{e}").contains("scripts-old.mjs has no claim"));
        let ok = guard(
            &G {
                deleted: del,
                claims: Some("sha\trefs/paddock/ports/scripts-old.mjs\n"),
            },
            d,
            "a..b",
        )
        .unwrap();
        assert_eq!(ok.json()["deleted"], 1);
        let nm = guard(
            &G {
                deleted: del,
                claims: None,
            },
            d,
            "a..b",
        )
        .err()
        .unwrap();
        assert_eq!(nm.exit, paddock_cli::Exit::NotMeasured);
        // Nothing deleted needs no network at all.
        assert!(
            guard(
                &G {
                    deleted: "docs/a.md\0",
                    claims: None
                },
                d,
                "a..b"
            )
            .is_ok()
        );
    }

    /// A claim on a file path works on any file that exists.
    #[test]
    fn a_file_claim_uses_its_slug_as_the_ref() {
        let (origin, tree) = (Origin::default(), tempfile::tempdir().unwrap());
        std::fs::create_dir_all(tree.path().join("scripts")).unwrap();
        std::fs::write(tree.path().join("scripts/new-app.mjs"), "x").unwrap();
        claim(&origin, tree.path(), "scripts/new-app.mjs", "a", "d").unwrap();
        assert!(origin.0.lock().unwrap().contains_key("refs/paddock/ports/scripts-new-app.mjs"));
    }
}
