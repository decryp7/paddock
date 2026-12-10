//! The one step every entry that runs gate rows takes before its rows (user decisions 341 and 356; ER-22, ER-45): the eager prerequisites
//! of docs/prerequisites.toml and the `needs` of the generators the change makes due are made ready in the tree the rows read. The entries
//! are the push gate and the member gate (`./dev check --pre-push`, which `merge check --gates`, `merge sync-member`, `merge ready-check`
//! and `merge member` start), `merge sync-member` on its sync tip and `merge ready-check` on its test merge. A row never prepares anything:
//! the entry does, once, before any row.
//!
//! The failure it prevents: a worktree without libduckdb ran the goldens row, whose generator `ts-debrief-wire` (needs `libduckdb`) did
//! not link, and the row said "the code does not compile". A prerequisite that cannot be made is now named by its id with the command
//! that makes it (`./dev worktree ready --needs <ids>`), and the rows are not run on a tree that lacks it (NOT MEASURED, never a pass,
//! ER-33).

use super::run;
use serde_json::json;
use std::path::Path;

/// What making a worktree ready said.
pub struct Made {
    /// One line per prerequisite, and one `::error::` line for each that is not ready.
    pub text: Vec<String>,
    /// `Ok` only when every prerequisite asked for is ready.
    pub exit: paddock_cli::Exit,
    /// The structured answer.
    pub data: serde_json::Value,
    /// The ids that are not ready.
    pub not_ready: Vec<String>,
}

/// Makes the eager prerequisites and `needs` ready in a worktree. Behind a trait so the tests run an entry without a download or a build.
pub trait Readiness {
    /// Makes ready the eager entries and `needs` in `root`; `Ok(None)` when the tree declares no register; `Err` is why it could not try.
    fn ready(&self, root: &Path, needs: &[String]) -> Result<Option<Made>, String>;
}

/// The real step: [`super::ready_in`], one lock per worktree.
pub struct RealReady;

impl Readiness for RealReady {
    fn ready(&self, root: &Path, needs: &[String]) -> Result<Option<Made>, String> {
        let log = |l: &str| eprintln!("{l}");
        Ok(super::ready_in(root, needs, true, &log)?.map(|(reg, lines)| Made {
            text: run::render(&reg, &lines, "error"),
            exit: run::exit_of(&lines),
            data: json!(
                lines
                    .iter()
                    .map(|l| json!({"id": l.id, "ready": l.verdict.is_ready()}))
                    .collect::<Vec<_>>()
            ),
            not_ready: lines.iter().filter(|l| !l.verdict.is_ready()).map(|l| l.id.clone()).collect(),
        }))
    }
}

/// The prerequisites the generators that `changed` (the change's paths, or why they could not be listed) makes due `need`
/// (`docs/generators.toml`, `needs`), in order. A registry or a change that cannot be read gives none, and says why; the rows then name
/// what is missing (ER-33).
pub fn needs_of(root: &Path, changed: &dyn Fn() -> Result<Vec<String>, String>) -> (Vec<String>, Option<String>) {
    // A tree with no generator registry has no generator to need anything.
    if !root.join(crate::generators::registry::PATH).exists() {
        return (Vec::new(), None);
    }
    let Ok(reg) = crate::generators::load(root) else {
        return (
            Vec::new(),
            Some("the generator registry cannot be read (run `./dev gen check` for the cause)".to_string()),
        );
    };
    // Read only now: a tree with no registry costs no git start (ready-check's spawn budget counts them).
    let changed = match changed() {
        Ok(c) => c,
        Err(e) => return (Vec::new(), Some(format!("the paths the change touches cannot be listed ({e})"))),
    };
    let mut needs: Vec<String> = Vec::new();
    for n in reg.due(&changed).iter().flat_map(|g| g.needs.iter()) {
        if !needs.contains(n) {
            needs.push(n.clone());
        }
    }
    (needs, None)
}

/// Why the rows must not run on the tree: the exit they then have, why, and the ids to make ready (empty: the step could not try).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Blocked {
    /// `NotMeasured` (or what the step's lines say).
    pub exit: paddock_cli::Exit,
    /// One line: what is not ready.
    pub why: String,
    /// The prerequisites that are not ready.
    pub ids: Vec<String>,
}

impl Blocked {
    /// The next step: the command that makes the named prerequisites ready, then the entry again.
    pub fn next(&self) -> String {
        if self.ids.is_empty() {
            "run `./dev worktree ready` in this worktree, then run this again".to_string()
        } else {
            format!(
                "run `./dev worktree ready --needs {}` in this worktree, then run this again",
                self.ids.join(",")
            )
        }
    }
}

/// What the step said: lines to print, the data, and whether the rows must not run.
pub struct Prepared {
    /// The lines to print (one per prerequisite, the `::error::` lines and a summary when not ready).
    pub text: Vec<String>,
    /// `{"outcome": "ready" | "not ready" | "not measured" | "no register", ...}`.
    pub data: serde_json::Value,
    /// `Some` when the rows must not run.
    pub blocked: Option<Blocked>,
}

/// The step: makes `root` ready for the rows of a change that touches `changed`, through `ready`. `who` names the entry in its lines.
pub fn prepare(who: &str, root: &Path, changed: &dyn Fn() -> Result<Vec<String>, String>, ready: &dyn Readiness) -> Prepared {
    let (needs, why) = needs_of(root, changed);
    let mut text: Vec<String> = why
        .map(|w| {
            vec![format!(
                "::warning::{who}: {w}, so only the eager prerequisites are made; a row that needs another says NOT MEASURED with `./dev worktree ready --needs <id>`"
            )]
        })
        .unwrap_or_default();
    match ready.ready(root, &needs) {
        Ok(None) => Prepared {
            text,
            data: json!({"outcome": "no register"}),
            blocked: None,
        },
        Ok(Some(made)) => {
            text.extend(made.text);
            let ok = made.exit == paddock_cli::Exit::Ok;
            let data = json!({"outcome": if ok { "ready" } else { "not ready" }, "prerequisites": made.data, "not_ready": made.not_ready});
            if ok {
                return Prepared { text, data, blocked: None };
            }
            let blocked = Blocked {
                exit: made.exit,
                why: if made.not_ready.is_empty() {
                    "the worktree is not ready".to_string()
                } else {
                    format!("the prerequisite(s) {} are not ready", made.not_ready.join(", "))
                },
                ids: made.not_ready,
            };
            text.push(format!(
                "::error::{who}: {}, so no row ran. Next step: {}.",
                blocked.why,
                blocked.next()
            ));
            Prepared {
                text,
                data,
                blocked: Some(blocked),
            }
        }
        Err(why) => {
            let blocked = Blocked {
                exit: paddock_cli::Exit::NotMeasured,
                why: format!("the prerequisites NOT MEASURED: {why}"),
                ids: Vec::new(),
            };
            text.push(format!(
                "::error::{who}: {}. Next step: {}; rows on a tree that is not ready are not run.",
                blocked.why,
                blocked.next()
            ));
            Prepared {
                text,
                data: json!({"outcome": "not measured", "why": why}),
                blocked: Some(blocked),
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Answer(fn() -> Result<Option<Made>, String>);
    impl Readiness for Answer {
        fn ready(&self, _: &Path, _: &[String]) -> Result<Option<Made>, String> {
            (self.0)()
        }
    }

    /// The message of a missing prerequisite: its id and the command that makes it, never what a row would have said of the tree.
    #[test]
    fn a_missing_prerequisite_is_named_by_its_id_and_the_command_that_makes_it() {
        let d = tempfile::tempdir().unwrap();
        let p = prepare(
            "pre-push",
            d.path(),
            &|| Ok(Vec::new()),
            &Answer(|| {
                Ok(Some(Made {
                    text: vec!["::error::ready libduckdb: FAILED: no network".into()],
                    exit: paddock_cli::Exit::NotMeasured,
                    data: json!([{"id": "libduckdb", "ready": false}]),
                    not_ready: vec!["libduckdb".into()],
                }))
            }),
        );
        let b = p.blocked.expect("not ready: no row may run");
        assert_eq!(b.ids, ["libduckdb"]);
        assert_eq!(b.exit, paddock_cli::Exit::NotMeasured);
        let last = p.text.last().unwrap();
        assert!(
            last.starts_with("::error::pre-push: the prerequisite(s) libduckdb are not ready, so no row ran")
                && last.contains("`./dev worktree ready --needs libduckdb`")
                && !last.contains("compile"),
            "{last}"
        );
    }

    #[test]
    fn a_ready_tree_and_a_tree_with_no_register_let_the_rows_run_and_an_untried_one_does_not() {
        let d = tempfile::tempdir().unwrap();
        let ready = || {
            Ok(Some(Made {
                text: vec!["ready node-modules: current".into()],
                exit: paddock_cli::Exit::Ok,
                data: json!([]),
                not_ready: Vec::new(),
            }))
        };
        assert!(prepare("x", d.path(), &|| Ok(Vec::new()), &Answer(ready)).blocked.is_none());
        assert!(prepare("x", d.path(), &|| Ok(Vec::new()), &Answer(|| Ok(None))).blocked.is_none());
        let p = prepare("x", d.path(), &|| Ok(Vec::new()), &Answer(|| Err("the lock is held".into())));
        assert_eq!(p.blocked.unwrap().exit, paddock_cli::Exit::NotMeasured);
        assert!(p.text.last().unwrap().contains("the lock is held"), "{:?}", p.text);
    }
}
