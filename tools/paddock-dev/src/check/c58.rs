//! C58: the copies register (`docs/known-copies.toml`, rule 55, ADR 0034 WP-1, user decision 411) says what is true. Each built canonical
//! path and each copy path matches a tracked file; a copy whose files are gone leaves the register with them; a copy whose delete-by
//! tag has been reached is a warning (the register is a to-do list: it never blocks a tag, user 2026-11-11); a file that carries a
//! mechanism's declared `marker` without being its canonical or a registered copy is a new copy with no entry. The register is read
//! through its typed reader ([`crate::known_copies`], ER-42); a register that cannot be read is one check-broken finding, never a pass.
//!
//! The judgements are pure ([`crate::known_copies::judge`]); this file only reads the tree and the tags. The tags come from
//! `git tag --list`; when they cannot be read the delete-by warning is not judged and the precondition says so (ER-33).
//!
//! **Errors from its first run, except the delete-by warning: it lands at zero findings on the real tree (user decision 375).**

use super::finding::Finding;
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use crate::known_copies::{self, ProblemKind, REGISTER};

const RULE: u32 = 55;
const FIX_BROKEN: &str = "Restore docs/known-copies.toml: `version = 1`, then `[[mechanism]]` tables (id, title, canonical, paths, status, optional symbols, adr, marker) with `[[mechanism.copy]]` tables (paths, owner, delete_by, optional kind, symbols, note); the header of the file says what each key means.";

/// The check.
pub struct C58;

/// The line of `id = "<id>"` in the register text, else 1.
fn line_of(text: &str, id: &str) -> usize {
    let want = format!("id = \"{id}\"");
    text.lines().position(|l| l.trim() == want).map_or(1, |n| n + 1)
}

/// The repository's tags, `None` where there are none to read (an in-memory tree, no git).
///
/// # Errors
/// Git could not list them.
fn tags(ctx: &Ctx) -> Result<Option<Vec<String>>, String> {
    if ctx.is_in_memory() || !super::baseline::work_tree(ctx.root())? {
        return Ok(None);
    }
    let listed = super::baseline::git(ctx.root(), &["tag", "--list"]).map_err(|(asked, why)| format!("{asked}: {}", why.trim()))?;
    Ok(Some(listed.lines().map(|l| l.trim().to_string()).collect()))
}

impl Check for C58 {
    fn id(&self) -> &'static str {
        "C58"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "the copies register (docs/known-copies.toml) names files that exist, and no marked copy lacks an entry"
    }

    fn origin(&self) -> super::Origin {
        super::Origin::BornInRust
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Root
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    REGISTER,
                    "version = 1\n[[mechanism]]\nid = \"alive\"\ntitle = \"t\"\ncanonical = \"c\"\npaths = [\"crates/c/src/**\"]\nstatus = \"built\"\nmarker = \"COPY-OF-ALIVE\"\n  [[mechanism.copy]]\n  paths = [\"apps/a/src/alive.rs\"]\n  owner = \"a\"\n  delete_by = \"a-v1.0.0\"\n[[mechanism]]\nid = \"canonical-gone\"\ntitle = \"t\"\ncanonical = \"c\"\npaths = [\"crates/gone/src/**\"]\nstatus = \"built\"\n[[mechanism]]\nid = \"copy-gone\"\ntitle = \"t\"\ncanonical = \"c\"\npaths = [\"crates/c/src/**\"]\nstatus = \"built\"\n  [[mechanism.copy]]\n  paths = [\"apps/a/src/gone.rs\"]\n  owner = \"a\"\n  delete_by = \"a-v1.0.0\"\n",
                ),
                ("crates/c/src/lib.rs", "pub fn alive() {}\n"),
                ("apps/a/src/alive.rs", "// COPY-OF-ALIVE\n"),
                ("apps/b/src/new.rs", "// COPY-OF-ALIVE with no entry\n"),
                ("apps/b/tests/it/new.rs", "// COPY-OF-ALIVE in a test: not scanned\n"),
            ],
            expect: vec![(REGISTER, 14), (REGISTER, 20), ("apps/b/src/new.rs", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let broken = |why: String| CheckOutput {
            findings: vec![
                Finding::error("C58", RULE, REGISTER, 1, format!("the check cannot look: {why}"), FIX_BROKEN)
                    .unwaivable()
                    .with_outcome(Outcome::CheckBroken),
            ],
            probes: 1,
            completed: true,
            precondition: Precondition {
                met: true,
                detail: "the register is read".to_string(),
            },
        };
        let Some(text) = ctx.read(REGISTER) else {
            return broken("the register is missing or unreadable".to_string());
        };
        let reg = match known_copies::parse(&text) {
            Ok(r) => r,
            Err(e) => return broken(e),
        };
        let files = ctx.files();
        let (tags, unread) = match tags(ctx) {
            Ok(tags) => (tags, None),
            Err(why) => (None, Some(why)),
        };
        let read = |p: &str| ctx.read(p).map(|t| (*t).clone());
        let problems = known_copies::judge(&reg, &files, tags.as_deref(), &read);
        let findings = problems
            .iter()
            .map(|p| {
                let (file, line) = match p.kind {
                    // A marked file is the finding's place, its message names it first.
                    ProblemKind::UnregisteredCopy => (p.message.split(' ').next().unwrap_or(REGISTER).to_string(), 1),
                    _ => (REGISTER.to_string(), line_of(&text, &p.mechanism)),
                };
                let fix = match p.kind {
                    ProblemKind::DeleteByReached => "Delete the copy and its entry: the owner's app has reached the tag the entry named, or move the tag: a later release line needs the user's approval, with the reason in the commit body (rule 55 (d)).",
                    ProblemKind::UnregisteredCopy => "Register the copy under its mechanism (`[[mechanism.copy]]` with owner and delete_by), or use the canonical implementation instead of copying it (rule 55).",
                    _ => "Fix the entry in docs/known-copies.toml: an entry leaves the register with its copy's files, and a path names files that exist (rule 55).",
                };
                if p.kind == ProblemKind::DeleteByReached {
                    Finding::warn("C58", RULE, &file, line, p.message.clone(), fix)
                } else {
                    Finding::error("C58", RULE, &file, line, p.message.clone(), fix)
                }
            })
            .collect();
        CheckOutput {
            findings,
            probes: 1 + reg.mechanisms.len(),
            completed: true,
            precondition: Precondition {
                met: unread.is_none(),
                detail: format!(
                    "{} mechanisms are read; {}",
                    reg.mechanisms.len(),
                    match (&tags, unread) {
                        (_, Some(why)) => format!("the tags can't be read, so no delete-by tag is judged: {why}"),
                        (Some(_), None) => "the tags are read".into(),
                        (None, None) => "there are no tags to read: no delete-by warning is judged".into(),
                    }
                ),
            },
        }
    }
}
