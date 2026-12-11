//! C56: every app that shows the build's commit and date reads the names the build-env action sets (ER-21). Dyno 1.0 called
//! `.build_info(option_env!("DYNO_COMMIT"), option_env!("DYNO_BUILT"))` while build-env sets `PADDOCK_BUILD_COMMIT` and
//! `PADDOCK_BUILD_DATE`, so its About page showed no commit and no date; the shell-demo's `AppInfo::new` commit had the same bug. The
//! names come from the code that sets them ([`crate::build_env_names`], in order commit, date).
//! Checked in the production Rust of an app's `src-tauri/`: `.build_info(` must pass `option_env!` of exactly those two names, and
//! `AppInfo::new(` must read exactly the commit name. Not looked at: comments, strings, `tests/`, benches and every `#[cfg(test)]` item.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C56-build-env-names.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c56-*.json` and `tests/it/check_c56.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{LineIndex, UnitIndex, rx};
use super::lex::rust::{mask, without_test_items};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::sync::LazyLock;

static SRC_TAURI: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src-tauri/.*\.rs$"));
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:tests?|benches)(?:\.rs$|/)"));
static CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\.build_info\s*\(|\bAppInfo::new\s*\("));
static OPTION_ENV: LazyLock<Regex> = LazyLock::new(|| rx(r#"option_env!\s*\(\s*"([^"]*)"\s*\)"#));

/// The names build-env sets, in order: commit, date.
pub fn build_env_names() -> Vec<String> {
    vec![crate::build_env_names::COMMIT.to_string(), crate::build_env_names::DATE.to_string()]
}

/// A problem in the production part of a Rust source.
#[derive(Debug, PartialEq, Eq)]
pub struct Problem {
    /// The 1-based line of the call.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

/// The names `option_env!` reads inside the call whose `(` ends at UTF-16 unit `from`, and the line, for each `.build_info(` and
/// `AppInfo::new(` of the production part of `source` that does not read what build-env sets.
pub fn build_info_problems(source: &str, names: &[String]) -> Vec<Problem> {
    let masked = without_test_items(&mask(source));
    let src: Vec<u16> = source.encode_utf16().collect();
    let msk: Vec<u16> = masked.encode_utf16().collect();
    let units = UnitIndex::new(&masked);
    let lines = LineIndex::new(&masked);
    let mut out = Vec::new();
    for m in CALL.find_iter(&masked) {
        let mut i = units.at(m.end());
        let from = i;
        let mut depth = 1i64;
        while i < msk.len() && depth > 0 {
            depth += match msk[i] {
                0x28 => 1,
                0x29 => -1,
                _ => 0,
            };
            i += 1;
        }
        // Names are read from the original text; the mask has the same offsets with string insides blanked.
        let body = String::from_utf16_lossy(&src[from.min(src.len())..i.min(src.len())]);
        let read: Vec<String> = OPTION_ENV.captures_iter(&body).map(|c| c[1].to_string()).collect();
        let info = m.as_str().starts_with(".build_info");
        let ok = if info {
            read.len() == names.len() && read.iter().zip(names).all(|(a, b)| a == b)
        } else {
            read.len() == 1 && read[0] == names[0]
        };
        if !ok {
            let what = if info { ".build_info" } else { "AppInfo::new" };
            let got = if read.is_empty() {
                "no option_env! names".to_string()
            } else {
                read.join(" and ")
            };
            let want = if info {
                names.join(" and ")
            } else {
                format!("exactly {}", names[0])
            };
            out.push(Problem {
                line: lines.line(m.start()),
                message: format!(
                    "{what} reads {got}, but build-env sets {want}: the About page shows no commit{}",
                    if info { " or date" } else { "" }
                ),
            });
        }
    }
    out
}

/// The check.
pub struct C56;

impl Check for C56 {
    fn id(&self) -> &'static str {
        "C56"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Every app reads the build commit and date under the names build-env sets"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "apps/a/src-tauri/src/lib.rs",
                    "fn a() {}\nlet b = x\n    .build_info(option_env!(\"DYNO_COMMIT\"), option_env!(\"DYNO_BUILT\"));\n",
                ),
                (
                    "apps/b/src-tauri/src/lib.rs",
                    "let b = x.build_info(option_env!(\"PADDOCK_BUILD_COMMIT\"), option_env!(\"PADDOCK_BUILD_DATE\"));\n",
                ),
                (
                    "apps/c/src-tauri/tests/it.rs",
                    "let b = x.build_info(option_env!(\"DYNO_COMMIT\"), option_env!(\"DYNO_BUILT\"));\n",
                ),
            ],
            expect: vec![("apps/a/src-tauri/src/lib.rs", 3)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let names = build_env_names();
        let mut out = Vec::new();
        let mut probes = 0;
        let mut unread: Vec<String> = Vec::new();
        for f in ctx.files().iter() {
            if !SRC_TAURI.is_match(f) || TEST_FILE.is_match(f) {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            if text.is_empty() {
                continue;
            }
            if !CALL.is_match(&text) {
                continue;
            }
            probes += 1;
            for p in build_info_problems(&text, &names) {
                out.push(Finding::error(
                    "C56",
                    40,
                    f,
                    p.line,
                    p.message,
                    format!(
                        "Use option_env!(\"{}\") for the commit and option_env!(\"{}\") for the date (build-env sets them).",
                        names[0], names[1]
                    ),
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} Rust sources under src-tauri/ that call build_info or AppInfo::new read"),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names() -> Vec<String> {
        build_env_names()
    }

    #[test]
    fn the_names_come_from_the_code_that_sets_them() {
        assert_eq!(names(), ["PADDOCK_BUILD_COMMIT", "PADDOCK_BUILD_DATE"]);
    }

    #[test]
    fn a_comment_a_string_and_a_test_module_are_not_looked_at() {
        let n = names();
        assert!(build_info_problems("// .build_info(option_env!(\"X\"), option_env!(\"Y\"))\n", &n).is_empty());
        assert!(build_info_problems("let s = \"// .build_info(a)\";\n", &n).is_empty());
        assert!(build_info_problems("#[cfg(test)]\nmod t { fn f() { x.build_info(None, None); } }\n", &n).is_empty());
        assert_eq!(
            build_info_problems("#[cfg(test)]\nuse x::y;\nx.build_info(None, None);\n", &n).len(),
            1
        );
    }
}
