//! C172 (docs/rules.md rule 101, user decision 2026-11-26): local gate code never starts a VM or a container on a developer's Mac. Linux
//! checks are CI's Linux jobs on the Linux runner, Windows checks the Windows runner. The container rows were the Mac's largest load
//! (clippy-linux, tests-linux, warm-linux, golden confirm).
//!
//! Flagged, in the code the local gates and developer commands run: `tools/paddock-dev/src/` (Rust, outside `src/gates/` and `ci_*`, the
//! CI-only code) and `crates/*/src` (Rust, outside `tests.rs`, `*_tests.rs` and the `#[cfg(test)]` tail of a file), `tools/githooks/`,
//! `apps/*/scripts/` and `lefthook.yml`: a string literal (Rust) or a command word (the others) that names docker, podman, nerdctl, orb,
//! orbctl, vmrun or `linux-container.sh`. Whole-line comments are not read. CI-only scripts (`.gitea/`, `conformance/ci/`,
//! `tools/linux-container.sh` itself) are not in scope. A site that is fine carries `// conformance: no-local-vm — <why>` on its line or
//! the line above. A file in scope that cannot be read is not measured (ER-33). Report-only until its first green run on the real tree
//! (ER-41; docs/gates.toml `[[report_only]]` C172).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C172-no-local-vm.mjs`, retired with decision 371): its answers are recorded in
//! `tests/fixtures/check/recorded/c172-*.json` and `tests/it/check_c172.rs` holds this check to them. The JavaScript check ran its
//! positive control inside the run; here it is the check's [`Control`], which the engine runs first.

use super::finding::Finding;
use super::jsre::{DOT, rx, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

const TOOLS: &str = r"docker|podman|nerdctl|orbctl|orb|vmrun|linux-container\.sh";
static WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"conformance:\s*no-local-vm\s*[—–-]+\s*\S{DOT}{{2,}}")));
/// A string literal whose text is a tool name or starts a path ending in one: `"docker"`, `"tools/linux-container.sh"`, `"/usr/bin/docker info"`.
static IN_STRING: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r#""(?:[^"\n]*/)?(?:{TOOLS})(?:[\s"])"#)));
/// A shell command word: at the start of a line, or after `;` `&` `|` `(` or `$(`.
static COMMAND_WORD: LazyLock<Regex> = LazyLock::new(|| {
    rx(&format!(
        r"(?:^|[;&|(]|\$\()\s*(?:sudo\s+)?(?:[0-9A-Za-z_./-]*/)?(?:{TOOLS})(?:\s|$)"
    ))
});
static IN_SCOPE: LazyLock<Regex> = LazyLock::new(|| {
    rx(r"^(?:tools/paddock-dev/src/(?s:.)+\.rs|crates/[^/]+/src/(?s:.)+\.rs|apps/[^/]+/scripts/(?s:.)+|tools/githooks/.+|lefthook\.ya?ml)$")
});
static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)tests\.rs$|_tests?\.rs$"));
static CFG_TEST: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^#\[cfg\(test\)\]"));

const RULE: u32 = 55;
const FIX: &str = "Remove it: Linux checks are CI's Linux jobs on the Linux runner (docs/rules.md rule 101). A site that is fine carries `// conformance: no-local-vm — <why>`.";

/// Whether `file` is local gate code: in scope and not the CI-only code of paddock-dev (`src/gates/`, `src/ci_*`).
pub fn in_scope(file: &str) -> bool {
    if !IN_SCOPE.is_match(file) {
        return false;
    }
    match file.strip_prefix("tools/paddock-dev/src/") {
        Some(rest) => !(rest.starts_with("gates/") || rest.starts_with("ci_")),
        None => true,
    }
}

/// The 1-based lines of `text` (file `file`) that start a VM or container. Empty for a file that is not local gate code.
pub fn local_vm_sites(text: &str, file: &str) -> Vec<usize> {
    if !in_scope(file) || TEST_FILE.is_match(file) {
        return Vec::new();
    }
    let rust = file.ends_with(".rs");
    let body = match CFG_TEST.find(text) {
        Some(m) if rust => &text[..m.start()],
        _ => text,
    };
    let lines: Vec<&str> = body.split('\n').collect();
    let mut out = Vec::new();
    for (i, l) in lines.iter().enumerate() {
        let t = trim(l);
        if t.starts_with("//") || t.starts_with('#') {
            continue;
        }
        if WAIVER.is_match(l) || (i > 0 && WAIVER.is_match(lines[i - 1])) {
            continue;
        }
        if if rust { IN_STRING.is_match(l) } else { COMMAND_WORD.is_match(l) } {
            out.push(i + 1);
        }
    }
    out
}

/// The check.
pub struct C172;

impl Check for C172 {
    fn id(&self) -> &'static str {
        "C172"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "Local gate code never starts a VM or a container (docker, orb, orbctl, vmrun, linux-container.sh)"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::ReportOnly
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("tools/paddock-dev/src/pre_push/x.rs", "fn a() { Command::new(\"docker\"); }\n"),
                ("tools/githooks/x.sh", "docker run x\n"),
            ],
            expect: vec![("tools/paddock-dev/src/pre_push/x.rs", 1), ("tools/githooks/x.sh", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut findings = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter().filter(|f| in_scope(f)) {
            let Some(text) = ctx.read(f) else {
                unread.push(f.clone());
                continue;
            };
            probes += 1;
            for line in local_vm_sites(&text, f) {
                findings.push(Finding::warn(
                    "C172",
                    RULE,
                    f,
                    line,
                    "starts a container or a VM in local gate code: no VM or container runs on this Mac (user, 2026-11-26)",
                    FIX,
                ));
            }
        }
        CheckOutput {
            findings,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} file(s) of local gate code read"),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strings_in_rust_and_command_words_elsewhere() {
        assert_eq!(
            local_vm_sites("fn a() { Command::new(\"docker\"); }\n", "tools/paddock-dev/src/pre_push/x.rs"),
            [1]
        );
        assert_eq!(local_vm_sites("docker run x\n", "tools/githooks/x.sh"), [1]);
        assert_eq!(local_vm_sites("x && orb start\n", "apps/a/scripts/s.sh"), [1]);
        assert!(local_vm_sites("echo dockerfile\n", "tools/githooks/x.sh").is_empty());
    }

    #[test]
    fn ci_code_tests_comments_and_waivers_are_skipped() {
        let docker = "fn a() { Command::new(\"docker\"); }\n";
        assert!(local_vm_sites(docker, "tools/paddock-dev/src/gates/x.rs").is_empty());
        assert!(local_vm_sites(docker, "tools/paddock-dev/src/ci_run.rs").is_empty());
        assert!(local_vm_sites(docker, "tools/paddock-dev/src/pre_push/tests.rs").is_empty());
        assert!(local_vm_sites(&format!("#[cfg(test)]\n{docker}"), "crates/a/src/lib.rs").is_empty());
        assert!(local_vm_sites("// \"docker\" here\n", "crates/a/src/lib.rs").is_empty());
        assert!(
            local_vm_sites(
                "// conformance: no-local-vm — the CI image\nlet d = \"docker\";\n",
                "crates/a/src/lib.rs"
            )
            .is_empty()
        );
    }
}
