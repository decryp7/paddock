//! The copies register (`docs/known-copies.toml`, rule 55, ADR 0034): its typed reader and the pure judgements of check C58 over it.
//!
//! The reader is the one definition of the file's shape (ER-42): a key it does not know, a missing field or a wrong type is an error
//! naming the file, never a silent default. The judgements take the tracked file list, a text reader and the tags as arguments, so the
//! tests hide each signal and watch the finding go (ER-33).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::gates::tree::glob_regex;
use regex::Regex;
use std::collections::BTreeSet;

/// The register's path.
pub const REGISTER: &str = "docs/known-copies.toml";

/// The whole file.
#[derive(Debug)]
pub struct Register {
    /// The format version.
    pub version: u32,
    /// Every mechanism.
    pub mechanisms: Vec<Mechanism>,
}

/// Whether a canonical home exists yet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Status {
    /// Its files exist.
    Built,
    /// Its files may not exist yet.
    Planned,
}

/// What a copy is.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Kind {
    /// A copy of the mechanism.
    #[default]
    Copy,
    /// A few lines that hook a plugin up by hand: covered by the delete-by warning only.
    Wiring,
}

/// One mechanism that exists more than once.
#[derive(Debug)]
pub struct Mechanism {
    /// Kebab-case id, unique.
    pub id: String,
    /// What it is.
    pub title: String,
    /// The crate or package that owns the one implementation.
    pub canonical: String,
    /// Globs over tracked files.
    pub paths: Vec<String>,
    /// `item:<Name>` or `text:<literal>` spans (read by the change check, not by C58).
    pub symbols: Vec<String>,
    /// Built or planned.
    pub status: Status,
    /// Where the canonical home was decided.
    pub adr: Option<String>,
    /// A literal that every file of this mechanism (canonical or copy) carries, so a file that carries it without an entry is a new
    /// copy of it (optional; a mechanism without one is not looked for).
    pub marker: Option<String>,
    /// Its copies.
    pub copies: Vec<Copy>,
}

/// One copy of a mechanism.
#[derive(Debug)]
pub struct Copy {
    /// Globs over tracked files.
    pub paths: Vec<String>,
    /// Spans (read by the change check, not by C58).
    pub symbols: Vec<String>,
    /// Copy or wiring.
    pub kind: Kind,
    /// An `apps/` folder name, or `paddock`.
    pub owner: String,
    /// `<owner>-vX.Y.Z`, or `vX.Y.Z` for owner `paddock`.
    pub delete_by: String,
    /// Facts.
    pub note: String,
}

/// Reads the register text through the TOML parser, key by key: a key the format does not name, a missing field or a value of the wrong
/// type is an error naming the table and the key (ER-42), never a default.
pub fn parse(text: &str) -> Result<Register, String> {
    let root: toml::Table = text.parse().map_err(|e| format!("{REGISTER} is not TOML: {e}"))?;
    let bad = |m: String| format!("{REGISTER}: {m}");
    only(&root, &["version", "mechanism"], "the file").map_err(bad)?;
    let version = match root.get("version") {
        Some(toml::Value::Integer(v)) => u32::try_from(*v).map_err(|_| bad("version is out of range".into()))?,
        _ => return Err(bad("version must be an integer".into())),
    };
    let mut mechanisms = Vec::new();
    for (n, m) in tables(root.get("mechanism"), "mechanism").map_err(bad)?.into_iter().enumerate() {
        let at = format!("[[mechanism]] number {}", n + 1);
        only(
            m,
            &["id", "title", "canonical", "paths", "symbols", "status", "adr", "marker", "copy"],
            &at,
        )
        .map_err(bad)?;
        let id = text_of(m, "id", &at).map_err(bad)?;
        let at = format!("mechanism `{id}`");
        let status = match text_of(m, "status", &at).map_err(bad)?.as_str() {
            "built" => Status::Built,
            "planned" => Status::Planned,
            other => return Err(bad(format!("{at}: status `{other}` is not built or planned"))),
        };
        let mut copies = Vec::new();
        for (k, c) in tables(m.get("copy"), "copy").map_err(bad)?.into_iter().enumerate() {
            let at = format!("copy number {} of `{id}`", k + 1);
            only(c, &["paths", "symbols", "kind", "owner", "delete_by", "note"], &at).map_err(bad)?;
            copies.push(Copy {
                paths: list_of(c, "paths", &at).map_err(bad)?,
                symbols: list_opt(c, "symbols", &at).map_err(bad)?,
                kind: match opt_text(c, "kind", &at).map_err(bad)?.as_deref() {
                    None | Some("copy") => Kind::Copy,
                    Some("wiring") => Kind::Wiring,
                    Some(other) => return Err(bad(format!("{at}: kind `{other}` is not copy or wiring"))),
                },
                owner: text_of(c, "owner", &at).map_err(bad)?,
                delete_by: text_of(c, "delete_by", &at).map_err(bad)?,
                note: opt_text(c, "note", &at).map_err(bad)?.unwrap_or_default(),
            });
        }
        mechanisms.push(Mechanism {
            title: text_of(m, "title", &at).map_err(bad)?,
            canonical: text_of(m, "canonical", &at).map_err(bad)?,
            paths: list_of(m, "paths", &at).map_err(bad)?,
            symbols: list_opt(m, "symbols", &at).map_err(bad)?,
            status,
            adr: opt_text(m, "adr", &at).map_err(bad)?,
            marker: opt_text(m, "marker", &at).map_err(bad)?,
            copies,
            id,
        });
    }
    Ok(Register { version, mechanisms })
}

fn only(t: &toml::Table, keys: &[&str], at: &str) -> Result<(), String> {
    match t.keys().find(|k| !keys.contains(&k.as_str())) {
        Some(k) => Err(format!("{at} has the key `{k}`, which the format does not name")),
        None => Ok(()),
    }
}

fn tables<'a>(v: Option<&'a toml::Value>, key: &str) -> Result<Vec<&'a toml::Table>, String> {
    match v {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|e| e.as_table().ok_or_else(|| format!("`{key}` holds something that is not a table")))
            .collect(),
        Some(_) => Err(format!("`{key}` must be an array of tables")),
    }
}

fn opt_text(t: &toml::Table, key: &str, at: &str) -> Result<Option<String>, String> {
    match t.get(key) {
        None => Ok(None),
        Some(toml::Value::String(s)) => Ok(Some(s.clone())),
        Some(_) => Err(format!("{at}: `{key}` must be a string")),
    }
}

fn text_of(t: &toml::Table, key: &str, at: &str) -> Result<String, String> {
    opt_text(t, key, at)?.ok_or_else(|| format!("{at}: `{key}` is missing"))
}

fn list_opt(t: &toml::Table, key: &str, at: &str) -> Result<Vec<String>, String> {
    match t.get(key) {
        None => Ok(Vec::new()),
        Some(toml::Value::Array(a)) => a
            .iter()
            .map(|e| {
                e.as_str()
                    .map(str::to_string)
                    .ok_or_else(|| format!("{at}: `{key}` must hold strings"))
            })
            .collect(),
        Some(_) => Err(format!("{at}: `{key}` must be an array of strings")),
    }
}

fn list_of(t: &toml::Table, key: &str, at: &str) -> Result<Vec<String>, String> {
    let v = list_opt(t, key, at)?;
    if t.get(key).is_none() {
        return Err(format!("{at}: `{key}` is missing"));
    }
    Ok(v)
}

/// A thing C58 found, with the entry it is about.
#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    /// The mechanism id.
    pub mechanism: String,
    /// What is wrong.
    pub kind: ProblemKind,
    /// The words for the finding.
    pub message: String,
}

/// The classes of problem.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProblemKind {
    /// The same id twice.
    DuplicateId,
    /// A built canonical path that matches no tracked file.
    CanonicalMissing,
    /// A copy path that matches no tracked file: the entry leaves with its files.
    CopyGone,
    /// A copy whose delete-by tag has been reached (a warning, never a tag block).
    DeleteByReached,
    /// A `delete_by` that is not `<owner>-vX.Y.Z` or `vX.Y.Z` of its owner.
    BadDeleteBy,
    /// A file carries a mechanism's marker but is neither its canonical nor a registered copy.
    UnregisteredCopy,
}

/// The files of `files` a list of globs matches.
fn matched<'a>(globs: &[String], files: &'a [String]) -> Vec<&'a String> {
    let res: Vec<Regex> = globs.iter().map(|g| glob_regex(g)).collect();
    files.iter().filter(|f| res.iter().any(|r| r.is_match(f))).collect()
}

/// `(major, minor, patch)` of `vX.Y.Z` after an optional `<owner>-` prefix, for `prefix` (`""` or `"<owner>-"`).
pub fn version_of(tag: &str, prefix: &str) -> Option<(u64, u64, u64)> {
    let rest = tag.strip_prefix(prefix)?.strip_prefix('v')?;
    let mut parts = rest.split('.');
    let v = (
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
        parts.next()?.parse().ok()?,
    );
    parts.next().is_none().then_some(v)
}

/// Judges the register against the tracked `files`, the `tags` of the repository (`None`: not readable, so no delete-by warning is
/// judged) and `read` (a file's text, for the marker scan). Findings come in register order.
pub fn judge(reg: &Register, files: &[String], tags: Option<&[String]>, read: &dyn Fn(&str) -> Option<String>) -> Vec<Problem> {
    let mut out = Vec::new();
    let mut seen = BTreeSet::new();
    for m in &reg.mechanisms {
        let mut problem = |kind, message: String| {
            out.push(Problem {
                mechanism: m.id.clone(),
                kind,
                message,
            })
        };
        if !seen.insert(m.id.as_str()) {
            problem(
                ProblemKind::DuplicateId,
                format!("the id `{}` is listed twice (a bad merge or edit duplicated a block)", m.id),
            );
        }
        if m.status == Status::Built {
            for g in &m.paths {
                if matched(std::slice::from_ref(g), files).is_empty() {
                    problem(
                        ProblemKind::CanonicalMissing,
                        format!("the canonical path `{g}` of `{}` matches no tracked file (status is built)", m.id),
                    );
                }
            }
        }
        for c in &m.copies {
            let owned = matched(&c.paths, files);
            if owned.is_empty() {
                problem(
                    ProblemKind::CopyGone,
                    format!(
                        "the copy {:?} of `{}` (owner {}) has no tracked file: its entry leaves with its files",
                        c.paths, m.id, c.owner
                    ),
                );
                continue;
            }
            let prefix = if c.owner == "paddock" {
                String::new()
            } else {
                format!("{}-", c.owner)
            };
            let Some(due) = version_of(&c.delete_by, &prefix) else {
                problem(
                    ProblemKind::BadDeleteBy,
                    format!(
                        "the copy {:?} of `{}` has delete_by `{}`: it must be `{prefix}vX.Y.Z` for owner {}",
                        c.paths, m.id, c.delete_by, c.owner
                    ),
                );
                continue;
            };
            if let Some(tags) = tags
                && let Some(reached) = tags.iter().find(|t| version_of(t, &prefix).is_some_and(|v| v >= due))
            {
                problem(
                    ProblemKind::DeleteByReached,
                    format!(
                        "the copy {:?} of `{}` should be gone by {} and the tag {reached} exists: delete the copy and its entry (a warning, never a tag block)",
                        c.paths, m.id, c.delete_by
                    ),
                );
            }
        }
    }
    out.extend(unregistered(reg, files, read));
    out
}

/// The marker scan: a source file that carries a mechanism's `marker` and is neither in its canonical paths nor in a copy's.
fn unregistered(reg: &Register, files: &[String], read: &dyn Fn(&str) -> Option<String>) -> Vec<Problem> {
    let marked: Vec<&Mechanism> = reg.mechanisms.iter().filter(|m| m.marker.is_some()).collect();
    if marked.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    for f in files.iter().filter(|f| is_scanned(f)) {
        let Some(text) = read(f) else { continue };
        for m in &marked {
            let marker = m.marker.as_deref().unwrap_or_default();
            if marker.is_empty() || !text.contains(marker) {
                continue;
            }
            let known = |globs: &[String]| matched(globs, std::slice::from_ref(f)).len() == 1;
            if known(&m.paths) || m.copies.iter().any(|c| known(&c.paths)) {
                continue;
            }
            out.push(Problem {
                mechanism: m.id.clone(),
                kind: ProblemKind::UnregisteredCopy,
                message: format!(
                    "{f} carries the marker `{marker}` of `{}` but is neither its canonical nor a registered copy: add a [[mechanism.copy]] with its owner and delete_by",
                    m.id
                ),
            });
        }
    }
    out
}

/// Non-test source files, the only ones a marker scan reads (the register's own header: no tests, fixtures, docs or the register).
fn is_scanned(path: &str) -> bool {
    let ext_ok = ["rs", "ts", "mjs", "js", "py", "sh", "toml"]
        .iter()
        .any(|e| path.ends_with(&format!(".{e}")));
    ext_ok
        && path != REGISTER
        && !path.starts_with("docs/")
        && !path.contains("/tests/")
        && !path.contains("/fixtures/")
        && !path.contains(".spec.")
        && !path.contains(".test.")
        && !path.ends_with("tests.rs")
}

#[cfg(test)]
mod tests {
    use super::*;

    const REG: &str = r#"
version = 1
[[mechanism]]
id = "m"
title = "t"
canonical = "c"
paths = ["crates/c/src/**"]
status = "built"
marker = "COPY-OF-M"
  [[mechanism.copy]]
  paths = ["apps/a/src/m.rs"]
  owner = "a"
  delete_by = "a-v1.2.0"
"#;

    fn files(v: &[&str]) -> Vec<String> {
        v.iter().map(|s| s.to_string()).collect()
    }

    fn kinds(p: &[Problem]) -> Vec<ProblemKind> {
        p.iter().map(|p| p.kind).collect()
    }

    fn none(_: &str) -> Option<String> {
        None
    }

    #[test]
    fn a_complete_register_has_no_problem() {
        let reg = parse(REG).unwrap();
        let f = files(&["crates/c/src/lib.rs", "apps/a/src/m.rs"]);
        assert!(judge(&reg, &f, Some(&["a-v1.1.9".into()]), &none).is_empty());
    }

    /// Each signal hidden: the finding of its class goes with the thing, and comes back when the thing is put back (ER-33).
    #[test]
    fn each_signal_is_seen_when_its_thing_is_missing() {
        let reg = parse(REG).unwrap();
        let ok = files(&["crates/c/src/lib.rs", "apps/a/src/m.rs"]);
        assert_eq!(
            kinds(&judge(&reg, &files(&["apps/a/src/m.rs"]), None, &none)),
            [ProblemKind::CanonicalMissing]
        );
        assert_eq!(
            kinds(&judge(&reg, &files(&["crates/c/src/lib.rs"]), None, &none)),
            [ProblemKind::CopyGone]
        );
        assert_eq!(
            kinds(&judge(&reg, &ok, Some(&["a-v1.2.0".into()]), &none)),
            [ProblemKind::DeleteByReached]
        );
        assert_eq!(
            kinds(&judge(&reg, &ok, Some(&["a-v2.0.0".into()]), &none)),
            [ProblemKind::DeleteByReached],
            "a later version reaches it too"
        );
        // Another owner's tag, or tags that cannot be read, reach nothing.
        assert!(judge(&reg, &ok, Some(&["b-v9.0.0".into(), "v9.0.0".into()]), &none).is_empty());
        assert!(judge(&reg, &ok, None, &none).is_empty());
    }

    #[test]
    fn a_planned_canonical_may_be_missing_and_a_duplicate_id_is_seen() {
        let planned = REG.replace("\"built\"", "\"planned\"");
        let reg = parse(&planned).unwrap();
        assert!(judge(&reg, &files(&["apps/a/src/m.rs"]), None, &none).is_empty());
        let twice = format!("{REG}\n[[mechanism]]\nid = \"m\"\ntitle = \"t\"\ncanonical = \"c\"\npaths = [\"x\"]\nstatus = \"planned\"\n");
        let reg = parse(&twice).unwrap();
        assert_eq!(
            kinds(&judge(&reg, &files(&["crates/c/src/lib.rs", "apps/a/src/m.rs"]), None, &none)),
            [ProblemKind::DuplicateId]
        );
    }

    #[test]
    fn a_file_with_the_marker_and_no_entry_is_a_new_copy_and_a_registered_one_is_not() {
        let reg = parse(REG).unwrap();
        let f = files(&[
            "crates/c/src/lib.rs",
            "apps/a/src/m.rs",
            "apps/b/src/m2.rs",
            "apps/b/tests/m3.rs",
            "docs/x.rs",
        ]);
        let read = |p: &str| Some(format!("// COPY-OF-M in {p}"));
        let got = judge(&reg, &f, None, &read);
        assert_eq!(kinds(&got), [ProblemKind::UnregisteredCopy], "{got:?}");
        assert!(got[0].message.starts_with("apps/b/src/m2.rs "), "{}", got[0].message);
        // Without the marker in the file nothing is found.
        assert!(judge(&reg, &f, None, &|_| Some("nothing".into())).is_empty());
    }

    #[test]
    fn a_bad_delete_by_and_an_unknown_key_are_refused() {
        let bad = REG.replace("a-v1.2.0", "v1.2.0");
        let reg = parse(&bad).unwrap();
        assert_eq!(
            kinds(&judge(&reg, &files(&["crates/c/src/lib.rs", "apps/a/src/m.rs"]), None, &none)),
            [ProblemKind::BadDeleteBy]
        );
        assert!(parse(&REG.replace("canonical = \"c\"", "canonical = \"c\"\nbogus = 1")).is_err());
        assert!(parse("version = 1\n[[mechanism]]\nid = \"m\"").is_err());
    }

    #[test]
    fn versions_are_read_from_their_prefix_only() {
        assert_eq!(version_of("a-v1.2.3", "a-"), Some((1, 2, 3)));
        assert_eq!(version_of("v1.2.3", ""), Some((1, 2, 3)));
        assert_eq!(version_of("a-v1.2.3", ""), None);
        assert_eq!(version_of("a-v1.2", "a-"), None);
        assert_eq!(version_of("a-v1.2.3.4", "a-"), None);
    }
}
