//! C36: a crate that parses untrusted input has a fuzz target (cargo-fuzz) or a never-panics test (plan X41; the AGENTS.md of Debrief,
//! Pitcrew and Pitwall promise a target for every parser). A parser crate is one named in `paddock.conformance.json` "parserCrates", or
//! detected: a public `parse*`/`decode*`/`from_str`/`from_bytes` function whose first parameter is text, bytes or a reader. It is covered
//! when a file of the repository that uses the crate (`crate_name::`) is a fuzz target (`fuzz_target!`) or contains a never-panics test
//! (`paddock_testkit::never_panics`, `corpus(`, `proptest!`). "parserSkip" lists crates that are no parsers. Warning level.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C36-parser-hardening.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c36-*.json` and `tests/it/check_c36.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::rx;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx, Mode};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

static PARSE_FN: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"\bpub\s+(?:async\s+)?fn\s+((?:parse|decode|read|deserialize|from_str|from_bytes)\w*)\s*(?:<[^>]*>)?\s*\(\s*(?:&?(?:mut\s+)?self\s*,\s*)?(?:mut\s+)?\w+\s*:\s*(&\s*str|&\s*\[\s*u8\s*\]|String|Vec<u8>|impl\s+(?:\w+::)*(?:Buf)?Read\b|&\s*mut\s+(?:dyn\s+|impl\s+)?(?:\w+::)*(?:Buf)?Read\b|&\s*Path|&\s*\[u8\])",
    )
});
static HARDENING: LazyLock<Regex> =
    LazyLock::new(|| rx(r"\bfuzz_target!|never_panics\s*\(|\bcorpus\s*\(|\bproptest!\s*\{|\bproptest!\s*\("));
static CRATE_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r#"\[package\][^\[]*?\bname\s*=\s*"([^"]+)""#));
static FUZZ_DIR: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)fuzz/"));
static SRC_DIR: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src/"));
static NOT_SRC: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)(?:tests?|benches)(\.rs|/)"));

/// One parsing function of a Rust source.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseFn {
    /// The 1-based line.
    pub line: usize,
    /// Its name.
    pub name: String,
}

/// The parsing functions in a Rust source.
pub fn parse_functions(source: &str) -> Vec<ParseFn> {
    PARSE_FN
        .captures_iter(source)
        .map(|c| {
            let at = c.get(0).map_or(0, |m| m.start());
            ParseFn {
                line: source.as_bytes()[..at].iter().filter(|b| **b == b'\n').count() + 1,
                name: c[1].to_string(),
            }
        })
        .collect()
}

struct Crate {
    name: String,
    dir: String,
}

/// The check.
pub struct C36;

impl Check for C36 {
    fn id(&self) -> &'static str {
        "C36"
    }

    fn rule(&self) -> u32 {
        40
    }

    fn title(&self) -> &'static str {
        "Parser crates have a fuzz target or a never-panics test"
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("bare/Cargo.toml", "[package]\nname = \"bare\"\n"),
                ("bare/src/lib.rs", "\npub fn parse(input: &str) -> u8 { 0 }\n"),
                ("fuzzed/Cargo.toml", "[package]\nname = \"fuzzed\"\n"),
                ("fuzzed/src/lib.rs", "pub fn parse(input: &str) -> u8 { 0 }\n"),
                ("fuzzed/tests/never.rs", "fn t() { never_panics(&corpus(1), fuzzed::parse); }\n"),
                ("fuzz/Cargo.toml", "[package]\nname = \"fuzz\"\n"),
                ("plain/Cargo.toml", "[package]\nname = \"plain\"\n"),
                ("plain/src/lib.rs", "pub fn parse(n: u32) -> u32 { n }\n"),
            ],
            expect: vec![("bare/src/lib.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let files = ctx.files();
        let mut crates: Vec<Crate> = Vec::new();
        let mut probes = 0;
        for f in files.iter().filter(|f| f.ends_with("Cargo.toml")) {
            probes += 1;
            let text = ctx.read(f).map(|t| t.to_string()).unwrap_or_default();
            let Some(name) = CRATE_NAME.captures(&text).map(|c| c[1].to_string()) else {
                continue;
            };
            if FUZZ_DIR.is_match(f) {
                continue;
            }
            crates.push(Crate {
                name,
                dir: f.rfind('/').map(|i| f[..i].to_string()).unwrap_or_default(),
            });
        }
        let skip: HashSet<String> = ctx.config().strings("parserSkip").into_iter().collect();
        let named: HashSet<String> = ctx.config().strings("parserCrates").into_iter().collect();
        let rs: Vec<&String> = files.iter().filter(|f| f.ends_with(".rs")).collect();
        let mut texts = std::collections::HashMap::new();
        for f in &rs {
            probes += 1;
            texts.insert(f.as_str(), ctx.read(f).map(|t| t.to_string()).unwrap_or_default());
        }
        let hardening: Vec<&str> = rs.iter().map(|f| f.as_str()).filter(|f| HARDENING.is_match(&texts[f])).collect();
        // A file belongs to the nearest crate above it: the demo agent inside the demo app is the agent's, not the app's.
        let owner = |f: &str| -> Option<usize> {
            let mut best: Option<usize> = None;
            for (i, c) in crates.iter().enumerate() {
                if (c.dir.is_empty() || f.starts_with(&format!("{}/", c.dir))) && best.is_none_or(|b| c.dir.len() > crates[b].dir.len()) {
                    best = Some(i);
                }
            }
            best
        };
        let mut out = Vec::new();
        for (ci, c) in crates.iter().enumerate() {
            if skip.contains(&c.name) {
                continue;
            }
            let in_crate = |f: &str| owner(f) == Some(ci);
            let mut found: Vec<(String, ParseFn)> = Vec::new();
            for f in &rs {
                if in_crate(f) && SRC_DIR.is_match(f) && !NOT_SRC.is_match(f) {
                    found.extend(parse_functions(&texts[f.as_str()]).into_iter().map(|p| (f.to_string(), p)));
                }
            }
            if found.is_empty() && !named.contains(&c.name) {
                continue;
            }
            let ident = rx(&format!(r"\b{}::", c.name.replace('-', "_")));
            if hardening.iter().any(|f| in_crate(f) || ident.is_match(&texts[f])) {
                continue;
            }
            let (file, line) = match found.first() {
                Some((f, p)) => (f.clone(), p.line),
                None => (
                    format!("{}Cargo.toml", if c.dir.is_empty() { String::new() } else { format!("{}/", c.dir) }),
                    1,
                ),
            };
            let detail = found
                .first()
                .map(|(_, p)| format!(" ({} function(s), first {})", found.len(), p.name))
                .unwrap_or_default();
            out.push(Finding::warn(
                "C36",
                40,
                &file,
                line,
                format!("{} parses untrusted input{detail} but has no fuzz target or never-panics test", c.name),
                "Add a fuzz target (cargo fuzz) or `assert!(paddock_testkit::never_panics(&paddock_testkit::corpus(SEED), parse).is_empty())`; list a crate that is no parser in \"parserSkip\".",
            ));
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} crates and {} Rust files read", crates.len(), rs.len()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_functions_are_told_by_their_first_parameter() {
        let src = "pub fn parse(a: &str) {}\npub async fn read_all(mut r: impl std::io::Read) {}\npub fn parse_n(n: u32) {}\nfn parse_private(a: &str) {}\n";
        let names: Vec<_> = parse_functions(src).into_iter().map(|p| (p.line, p.name)).collect();
        assert_eq!(names, [(1, "parse".to_string()), (2, "read_all".to_string())]);
    }
}
