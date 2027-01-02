//! `./dev port claim` and the claim half of `port retire` (user decision 402): one builder at a time ports a JavaScript check or
//! script. `claim` pushes `refs/paddock/ports/<key>` to origin through [`check_ids::take_ref`], the very mechanism of
//! `check new-id --reserve` (a push that creates a ref fails when it exists, so the server decides which builder gets it, ER-22);
//! `retire` drops the claim when the port lands. The file is looked for on main, not in the tree at hand: the push row [`guard`] asks for
//! the claim on the branch that has deleted the file. What main no longer has was retired and can't be claimed.

use crate::check_ids::{self, RefTaken};
use crate::input_hash::{Exec, Real};
use paddock_cli::{CliError, Report};
use serde_json::json;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

/// Where the claims live on origin: one ref per port.
pub const CLAIM_REFS: &str = "refs/paddock/ports";
/// Where the file to port is looked for: main as the last fetch left it.
const MAIN: &str = "origin/main";
/// The folder of the JavaScript check modules a `C<n>` key names.
const CHECKS_DIR: &str = "conformance/src/checks";

/// The key of a check id in any case (`c06` gives `C06`); `None` for any other text.
pub fn key_of_id(what: &str) -> Option<String> {
    let n = what.trim().strip_prefix(['C', 'c'])?;
    (!n.is_empty() && n.chars().all(|c| c.is_ascii_digit())).then(|| format!("C{n}"))
}

/// The key of a path as text: a readable part of lower-case letters, digits and `-`, then a digest of the whole path. So git takes it as
/// the last part of a ref whatever the path holds (a leading dot, `..`, `.lock`, `@{`, a blank, an umlaut), and no two paths share one.
/// Keys of before (the path with `-` for `/`) are not read. On 28 December 2026 the server had two; whoever continues such a port claims its
/// file again.
pub fn key_of_path(path: &str) -> String {
    use sha2::{Digest, Sha256};
    let digest: String = Sha256::digest(path.as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
    let readable: String = check_ids::slug(&path.replace('.', "-")).chars().take(80).collect();
    // PLANTED, never for main: git refuses a name that begins with a dot.
    format!(".{readable}-{digest}").trim_start_matches('-').to_string()
}

/// The key of a repository-relative file: a check module goes by its id, any other file by its path.
fn key_of_file(path: &str) -> String {
    path.strip_prefix(CHECKS_DIR)
        .and_then(|name| key_of_id(name.strip_prefix('/')?.split_once('-')?.0))
        .unwrap_or_else(|| key_of_path(path))
}

/// The key of what a person names, a check id or a file. Whoever makes, looks up or drops a claim takes the key from here or from
/// [`key_of_deleted`], and both end in the same functions.
pub fn key_of(what: &str) -> Result<String, CliError> {
    if what.trim().is_empty() {
        return Err(
            CliError::usage(format!("port: '{what}' is neither a check id (C06) nor a file path."))
                .with_hint("Pass the check id or the repository-relative path of the old file."),
        );
    }
    Ok(key_of_id(what).unwrap_or_else(|| key_of_file(as_path(what))))
}

/// A path as git prints it: without a leading `./`.
fn as_path(what: &str) -> &str {
    what.strip_prefix("./").unwrap_or(what)
}

/// The ref of a claim key.
pub fn claim_ref(key: &str) -> String {
    format!("{CLAIM_REFS}/{key}")
}

/// Every file of [`MAIN`], in one `git ls-tree`.
fn files_of_main(exec: &dyn Exec, root: &Path) -> Result<BTreeSet<String>, CliError> {
    let listed = exec.run("git", &["ls-tree", "-r", "-z", "--full-tree", "--name-only", MAIN], root, None)?;
    Ok(listed.split('\0').filter(|f| !f.is_empty()).map(String::from).collect())
}

/// True when `files` has the thing to port: a module of the check, or the file at the path (never a folder).
fn has(files: &BTreeSet<String>, what: &str) -> bool {
    match key_of_id(what) {
        Some(id) => files.iter().any(|f| f.starts_with(&format!("{CHECKS_DIR}/{id}-"))),
        None => files.contains(as_path(what)),
    }
}

/// Who holds a claim: the given owner, else the branch of the checkout. A checkout of main, or of no branch, names nobody: several people
/// could stand on it, and each would read that the claim is theirs.
fn holder(exec: &dyn Exec, root: &Path, given: Option<&str>) -> Result<String, CliError> {
    let owner = match given {
        Some(owner) => owner.trim().to_string(),
        None => exec.run("git", &["branch", "--show-current"], root, None)?.trim().to_string(),
    };
    if owner.is_empty() || (given.is_none() && owner == "main") {
        return Err(CliError::usage(
            "::error::port claim: this checkout has no branch of its own that could hold the claim; no claim was made.",
        )
        .with_hint("Run it on the branch of the port, or name the holder with `--owner <name>`."));
    }
    Ok(owner)
}

/// Claims `what` on origin for `owner`, else for the branch. The claim's text is the key and the holder, so the same holder can ask again on
/// any day. `Held` by another builder is a refusal naming the ref; a source that main lacks is a refusal too.
pub fn claim(exec: &dyn Exec, root: &Path, what: &str, owner: Option<&str>) -> Result<Report, CliError> {
    let key = key_of(what)?;
    let owner = holder(exec, root, owner)?;
    let files = files_of_main(exec, root).map_err(|e| {
        CliError::failure(format!(
            "::error::port claim: {what} cannot be looked at on {MAIN}: {e}; no claim was made."
        ))
        .with_hint("Run `git fetch origin`, then claim it again.")
    })?;
    if !has(&files, what) {
        return Err(CliError::refused(format!(
            "::error::port claim: {what} is not on {MAIN} as this clone has it: it was ported already, or the name is wrong; no claim was made."
        ))
        .with_hint("Run `git fetch origin`, then `git ls-tree -r --name-only origin/main` shows the files that can be claimed."));
    }
    let r = claim_ref(&key);
    match check_ids::take_ref(exec, root, &r, &format!("{key} {owner}\n"))? {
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
    claim(&Real, &root, what, owner.as_deref())
}

/// The claim key of a deleted file when it is JavaScript or shell tooling (the files C173 counts): a check module is its id, any other
/// file its path's key. Test and fixture files are not claimed.
pub fn key_of_deleted(path: &str) -> Option<String> {
    use crate::check::c173::is_tooling_file;
    if !is_tooling_file(path) || path.contains("/test/") || path.ends_with(".test.mjs") {
        return None;
    }
    Some(key_of_file(path))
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

/// The files that went, from `git diff --name-status -z` with only `D` and `R`: a deleted one, and a renamed one unless its new name is a
/// file that would need a claim too (a move, not a port).
fn gone(listed: &str) -> Result<Vec<String>, String> {
    let mut parts = listed.split_terminator('\0');
    let mut gone = Vec::new();
    while let Some(status) = parts.next() {
        let mut path = || parts.next().ok_or_else(|| format!("no path behind '{status}'"));
        let old = path()?;
        let moved = match status.as_bytes().first() {
            Some(b'D') => false,
            Some(b'R') => key_of_deleted(path()?).is_some(),
            _ => return Err(format!("'{status}' is neither a deletion nor a rename")),
        };
        if !moved {
            gone.push(old.to_string());
        }
    }
    Ok(gone)
}

/// `a..b` as `a...b`: the change from the merge base of `a` and `b` to `b`, the branch's own diff. A range already written with three dots
/// is kept.
pub fn own_range(range: &str) -> String {
    match range.split_once("..") {
        Some((a, b)) if !b.starts_with('.') => format!("{a}...{b}"),
        _ => range.to_string(),
    }
}

/// The push row: every tooling file of main that `range` deletes has a claim on origin. (A file that only the branch had is no port: a push
/// is measured from the branch's last proven commit, so its range can show one go.) A missing claim fails the row (decisions 375 and 402: a check lands at zero findings, no report-only phase). It judges only the
/// branch's own change: the range is read against its merge base (`a...b`), so a deletion already on main is never this branch's.
/// An unreadable origin is not measured (ER-33), never a pass.
pub fn guard(exec: &dyn Exec, root: &Path, range: &str) -> Result<Report, CliError> {
    let own = own_range(range);
    let out = exec.run(
        "git",
        &["diff", "--find-renames", "--diff-filter=DR", "--name-status", "-z", &own],
        root,
        None,
    )?;
    let mut files = gone(&out).map_err(|e| {
        CliError::new(
            paddock_cli::Exit::NotMeasured,
            format!("::error::port guard: git's list of {own} can't be read: {e}"),
        )
    })?;
    files.retain(|f| key_of_deleted(f).is_some());
    if !files.is_empty() {
        let main = files_of_main(exec, root).map_err(|e| {
            CliError::new(
                paddock_cli::Exit::NotMeasured,
                format!("::error::port guard: the files of {MAIN} could not be read: {e}"),
            )
            .with_hint("Run `git fetch origin`, then push again; this is not a finding in your change.")
        })?;
        files.retain(|f| main.contains(f));
    }
    if files.is_empty() {
        return Ok(Report::new(
            json!({ "deleted": 0 }),
            "no JavaScript or shell tooling file of main is deleted",
        ));
    }
    let missing = unclaimed(&files, &claims(exec, root)?);
    if missing.is_empty() {
        return Ok(Report::new(
            json!({ "deleted": files.len() }),
            format!("{} deleted tooling file(s), each claimed", files.len()),
        ));
    }
    let mut lines = Vec::new();
    let mut commands = Vec::new();
    for (key, path) in &missing {
        lines.push(format!(
            "::error::port guard: {path} is deleted but {key} has no claim on origin ({CLAIM_REFS}/{key})."
        ));
        commands.push(format!("./dev port claim '{}'", path.replace('\'', r"'\''")));
    }
    // The commands end the text, each alone on its line, so that they can be copied as they are.
    Err(CliError::refused(lines.join("\n")).with_hint(format!(
        "One builder ports one file: run these on the branch of the port, then push again.\n{}",
        commands.join("\n")
    )))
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
    use std::sync::atomic::{AtomicBool, Ordering};

    /// A fake origin shared by every claimant: refs to blob text, creation refused when the ref exists, and the module of check C06 on main
    /// until [`Origin::retire`]. What real git says is `tests/it/port_claim.rs`.
    #[derive(Default)]
    struct Origin(Mutex<BTreeMap<String, String>>, AtomicBool);

    impl Origin {
        /// Main loses the old file: the port landed.
        fn retire(&self) {
            self.1.store(true, Ordering::Relaxed);
        }
    }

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
                ["ls-tree", ..] if self.1.load(Ordering::Relaxed) => Ok(String::new()),
                ["ls-tree", ..] => Ok(format!("{CHECKS_DIR}/C06-key-strip.mjs\0")),
                other => Err(CliError::failure(format!("unexpected git {other:?}"))),
            }
        }
    }

    const HERE: &str = ".";

    #[test]
    fn keys_name_a_check_id_or_a_path() {
        assert_eq!(key_of("c6").unwrap(), "C6");
        assert_eq!(key_of("C06").unwrap(), "C06");
        assert_eq!(key_of("./scripts/new-app.mjs").unwrap(), "scripts-new-app-mjs-109eb2c212f86f15");
        assert!(key_of("  ").is_err());
    }

    /// Two builders race for one check from threads: exactly one gets it, the other is refused and names the ref.
    #[test]
    fn two_claimants_racing_leave_exactly_one_owner() {
        let origin = Origin::default();
        let results: Vec<Result<Report, CliError>> = std::thread::scope(|s| {
            let hs: Vec<_> = ["a", "b"]
                .into_iter()
                .map(|who| {
                    let (o, p) = (&origin, Path::new(HERE));
                    s.spawn(move || claim(o, p, "C06", Some(who)))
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
        let origin = Origin::default();
        claim(&origin, Path::new(HERE), "C06", Some("a")).unwrap();
        claim(&origin, Path::new(HERE), "C06", Some("a")).unwrap();
        assert!(claim(&origin, Path::new(HERE), "C06", Some("b")).is_err());
    }

    /// A port whose source is gone (retired) cannot be claimed, and its claim is dropped once; a second retire is a note.
    #[test]
    fn a_retired_port_cannot_be_claimed_and_a_second_retire_is_a_note() {
        let origin = Origin::default();
        claim(&origin, Path::new(HERE), "C06", Some("a")).unwrap();
        let r = release(&origin, Path::new(HERE), "C06").unwrap();
        assert_eq!(r.json()["released"], true);
        assert!(origin.0.lock().unwrap().is_empty());
        origin.retire();
        let e = claim(&origin, Path::new(HERE), "C06", Some("b")).err().unwrap();
        assert!(format!("{e:?}{e}").contains("was ported already"));
        assert!(origin.0.lock().unwrap().is_empty(), "a refused claim takes nothing");
        assert_eq!(release(&origin, Path::new(HERE), "C06").unwrap().json()["released"], false);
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
            vec![("C06".into(), files[0].clone()), (key_of_path("scripts/old.mjs"), files[1].clone())]
        );
        assert_eq!(unclaimed(&files, &["C06".into()]).len(), 1);
        assert!(unclaimed(&files, &["C06".into(), key_of_path("scripts/old.mjs")]).is_empty());
    }

    /// The guard through a fake git: a deletion with no claim is refused; with the claim it passes; an unreadable origin is not measured.
    #[test]
    fn own_range_reads_the_branchs_own_change_not_what_main_deleted() {
        assert_eq!(own_range("origin/main..HEAD"), "origin/main...HEAD");
        assert_eq!(own_range("a...b"), "a...b");
        assert_eq!(own_range("abc123"), "abc123");
    }

    #[test]
    fn a_list_that_cannot_be_read_is_no_list_of_deletions() {
        assert_eq!(gone("").unwrap(), Vec::<String>::new());
        assert_eq!(
            gone("D\0a\0R090\0scripts/b.sh\0b.rs\0R100\0scripts/c.sh\0scripts/d.sh\0").unwrap(),
            ["a", "scripts/b.sh"]
        );
        for cut in ["D\0", "R100\0a\0", "M\0a\0", "a\0"] {
            assert!(gone(cut).is_err(), "{cut:?}");
        }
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
                    ["diff", ..] | ["ls-tree", ..] => Ok(self.deleted.into()),
                    ["ls-remote", ..] => self.claims.map(String::from).ok_or_else(|| CliError::failure("no network")),
                    o => Err(CliError::failure(format!("unexpected {o:?}"))),
                }
            }
        }
        let d = Path::new(".");
        let del = "D\0scripts/old.mjs\0D\0docs/a.md\0";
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
        assert!(e.to_string().ends_with("\n./dev port claim 'scripts/old.mjs'"));
        let ok = guard(
            &G {
                deleted: del,
                claims: Some("sha\trefs/paddock/ports/scripts-old-mjs-119bdf3c6ed14326\n"),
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
                    deleted: "D\0docs/a.md\0",
                    claims: None
                },
                d,
                "a..b"
            )
            .is_ok()
        );
    }
}
