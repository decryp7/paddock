//! C110: a recorded test fixture holds no real identity. API recordings (CI runs, users, runners) carry full names, e-mail addresses,
//! avatar links, logins and runner host names; a fixture in git keeps them in history for good. Every tracked JSON file under a `tests/`
//! or `fixtures/` folder is read, and a string under a key such as `full_name`, `email`, `avatar_url`, `login`, `username`,
//! `login_name`, `website`, `location`, `hostname` or `runner_name` must be a placeholder (`user`, `example`, `runner-1`,
//! `*@example.com`...). Record with `./dev ci record-fixture`, which scrubs these fields on capture. The finding names the file and the
//! path, never the value.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C110-fixture-identity.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c110-*.json` and `tests/it/check_c110.rs` holds this check to them, except where the
//! JavaScript answer was blind: a `git ls-files` that fails inside a git checkout was an empty answer there (a pass) and is not measured
//! here (ER-33), and a tracked fixture that cannot be read is not measured (`Ctx::read_needed`), not skipped. A folder that is not a git
//! checkout (an export) is still "nothing to check".

use super::baseline;
use super::finding::Finding;
use super::jsre::rx;
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use serde_json::Value;
use std::sync::LazyLock;

/// The stand-in for `git ls-files` of an in-memory tree (a check's control): one tracked path per line.
pub const LISTING_STAND_IN: &str = "git-ls-files.txt";

/// Keys whose string value identifies a person, an account or a machine.
const IDENTITY_KEYS: [&str; 10] = [
    "full_name",
    "email",
    "avatar_url",
    "login",
    "login_name",
    "username",
    "hostname",
    "runner_name",
    "website",
    "location",
];

/// Recordings made before this check that still hold CI runner names (infrastructure, not a person). The list may only shrink: re-record
/// a file with `./dev ci record-fixture` and remove it here; never add one.
const BASELINE: [&str; 16] = [
    "tools/paddock-dev/tests/ci-runs/run-7880-jobs.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-701.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-702.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-703.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-704.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-705.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-706.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-707.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-708.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-709.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-710.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-711.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-712.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-713.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-714.json",
    "tools/paddock-dev/tests/ci-runs/timings/jobs-715.json",
];

static PLACEHOLDERS: LazyLock<Vec<Regex>> = LazyLock::new(|| {
    [
        r"^$",
        r"^(user|example|ghost|undefined|localhost)$",
        r"^Example User$",
        r"^runner-\d+$",
        r"^[^@\s]*@example\.(com|invalid)$",
        r"^https://gitea\.invalid(/|$)",
        r"^example/[\w.-]+$",
    ]
    .iter()
    .map(|p| rx(p))
    .collect()
});
static FIXTURE_FOLDER: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(tests|fixtures)/"));

/// Whether `value` is one of the invented placeholders. `$` in these patterns is JavaScript's: the end of the text (not before a final
/// line break), as the `regex` crate's is.
fn is_placeholder(value: &str) -> bool {
    PLACEHOLDERS.iter().any(|re| re.is_match(value))
}

/// The identity keys of a parsed JSON value that hold a non-placeholder string: `(path, key)`.
fn identity_hits(value: &Value, path: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    match value {
        Value::Array(items) => {
            for (i, v) in items.iter().enumerate() {
                out.extend(identity_hits(v, &format!("{path}[{i}]")));
            }
        }
        Value::Object(map) => {
            for (k, v) in map {
                match v {
                    Value::String(s) if IDENTITY_KEYS.contains(&k.as_str()) => {
                        if !is_placeholder(s) {
                            out.push((format!("{path}.{k}"), k.clone()));
                        }
                    }
                    _ => out.extend(identity_hits(v, &format!("{path}.{k}"))),
                }
            }
        }
        _ => {}
    }
    out
}

fn is_fixture_path(p: &str) -> bool {
    p.ends_with(".json") && FIXTURE_FOLDER.is_match(p)
}

/// The check.
pub struct C110;

impl C110 {
    fn answer(findings: Vec<Finding>, detail: String) -> CheckOutput {
        CheckOutput {
            findings,
            probes: 1,
            completed: true,
            precondition: Precondition { met: true, detail },
        }
    }
}

impl Check for C110 {
    fn id(&self) -> &'static str {
        "C110"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Recorded test fixtures hold no real identity"
    }

    fn mode(&self) -> super::Mode {
        super::Mode::Gate
    }

    fn scope(&self) -> super::CheckScope {
        super::CheckScope::Root
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    LISTING_STAND_IN,
                    "tools/x/tests/bad.json\ntools/x/tests/good.json\ntools/x/src/data.json\ntools/x/tests/broken.json\ntools/x/tests/n.txt\n",
                ),
                ("tools/x/tests/bad.json", "{\"actor\": {\"full_name\": \"Jane Doe\"}}"),
                (
                    "tools/x/tests/good.json",
                    "{\"actor\": {\"full_name\": \"Example User\", \"email\": \"u@example.com\"}}",
                ),
                ("tools/x/src/data.json", "{\"full_name\": \"Jane Doe\"}"),
                ("tools/x/tests/broken.json", "{ not json"),
            ],
            expect: vec![("tools/x/tests/bad.json", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let listing = if ctx.is_in_memory() {
            match ctx.read_needed(LISTING_STAND_IN) {
                Ok(t) => t.split('\n').map(str::to_string).collect::<Vec<_>>(),
                Err(_) => return Self::answer(Vec::new(), "the listing stand-in could not be read".to_string()),
            }
        } else {
            let root = ctx.root();
            if baseline::git(root, &["rev-parse", "--show-toplevel"]).is_err() {
                return CheckOutput::not_applicable("not a git checkout (an export): nothing to check");
            }
            // The repository may sit above the checked root (an app folder): `-- .` lists only the tracked files below it.
            match baseline::git(root, &["ls-files", "-z", "--", "."]) {
                Ok(t) => t.split('\0').map(str::to_string).collect(),
                Err((what, why)) => {
                    return Self::answer(
                        vec![
                            Finding::error(
                                "C110",
                                40,
                                ".",
                                1,
                                format!("not measured: git could not list the tracked files ({what}: {})", why.trim()),
                                "Run `git ls-files` in the repository and fix what it reports, then run the check again.",
                            )
                            .unwaivable()
                            .with_outcome(Outcome::NotMeasured),
                        ],
                        "git ls-files failed (reported as not measured)".to_string(),
                    );
                }
            }
        };
        let files: Vec<&String> = listing
            .iter()
            .filter(|f| is_fixture_path(f) && !BASELINE.contains(&f.as_str()))
            .collect();
        let mut findings = Vec::new();
        for f in &files {
            let Ok(text) = ctx.read_needed(f) else { continue };
            let Ok(json) = serde_json::from_str::<Value>(&text) else {
                continue; // not JSON (a JSON-lines recording, a template): nothing to read
            };
            let hits = identity_hits(&json, "");
            let Some(first) = hits.first() else { continue };
            let mut keys: Vec<&str> = Vec::new();
            for (_, k) in &hits {
                if !keys.contains(&k.as_str()) {
                    keys.push(k);
                }
            }
            findings.push(Finding::error(
                "C110",
                40,
                f,
                1,
                format!("{f} has {} real-looking value(s) under {} (first at {})", hits.len(), keys.join(", "), first.0),
                "Re-record it with `./dev ci record-fixture` (it scrubs identities), or replace the values with placeholders: user, example, runner-1, a@example.com.",
            ));
        }
        Self::answer(findings, format!("{} tracked fixture files read", files.len()))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn placeholders_are_an_allow_list_and_a_real_looking_value_is_not_one() {
        for ok in [
            "",
            "user",
            "example",
            "Example User",
            "runner-1",
            "runner-12",
            "a@example.com",
            "https://gitea.invalid/avatar.png",
            "example/paddock",
            "undefined",
        ] {
            assert!(is_placeholder(ok), "{ok}");
        }
        for bad in [
            "jdoe",
            "Jane Doe",
            "jane@corp.net",
            "https://host.net/avatars/ab12",
            "box-9",
            "my-laptop.local",
        ] {
            assert!(!is_placeholder(bad), "{bad}");
        }
    }

    #[test]
    fn identity_keys_are_found_at_any_depth_and_other_keys_are_ignored() {
        let j = json!({"actor": {"full_name": "Jane Doe", "login": "user"}, "jobs": [{"runner_name": "box-9", "name": "Jane Doe"}], "email": "x@corp.net", "avatar_url": "https://gitea.invalid/a.png"});
        let paths: Vec<String> = identity_hits(&j, "").into_iter().map(|h| h.0).collect();
        assert_eq!(paths, [".actor.full_name", ".jobs[0].runner_name", ".email"]);
        assert!(identity_hits(&json!({"n": 1, "login": null, "hostname": 3}), "").is_empty());
    }
}
