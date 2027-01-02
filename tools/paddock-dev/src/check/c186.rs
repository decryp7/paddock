//! C186: code, workflows and checks name no development machine (ER-62: tools, CI and checks are generic and tied to no development PC; a
//! new or moved machine works by configuration alone; found by the 2026-11-29 audit: the S3 store's default endpoint was the user's
//! RustFS address, `172.16.1.220:15000`).
//!
//! Two kinds of literal are flagged, outside prose and history (`docs/` folders, Markdown, changelogs, generated sample data):
//!
//! - **machine**: a name that belongs to one of this family's machines: a host (`d-gtr9`, `decryp7ology-dev`, `d7-mac-mini`), a disk of the
//!   development Mac (`vault-dev`, the disks `/d7` and `/d8`), an address on its network (`172.16.1.*`) or
//!   its user's home folder. Never allowed: read the value from configuration (git config, a declared setting, a file the machine
//!   owns); docs/dev-setup.md is the one place that names them (rule 40). The set is fixed in this file, so the result is the same on every
//!   machine; a machine that is not in the set is not caught (a generic pattern would flag the invented paths of every test, ER-46).
//! - **server**: `dev.decryptology.net`, the project's own Gitea (its container registry, packages and release feed): the repository's
//!   identity, not a machine. Each site is an entry of `conformance/c186-allow.json` (the shared [`super::allow_list`] reader: per file,
//!   per line piece, counted), so the list only ever shrinks (ER-46) and a new site is an error until the user approves it. Where one
//!   constant can hold the value ([`crate::ci_server::REAL`], [`crate::ci_server::REPO`]) the code reads it and carries no entry.
//!   Our own build image needs no entry where a workflow takes it ([`own_image_only`], roadmap 1991).
//!
//! What is read, and how (ER-42): the comment-free text of each code file, through the repository's own lexers (rustc's for Rust,
//! tree-sitter for YAML, shell and TOML-like `#` files); JavaScript and TypeScript have no lexer here, so only whole-line `//` and `*`
//! comments are dropped. Comments are descriptions, not dependencies, and are not read.
//!
//! Blocking (errors, mode gate) since its first green run on the real tree, ci.yml run 9910 (05d4d10aa, 2026-12-08; ER-41; user decision 334).
//! Born in Rust.

use super::allow_list::{self, Admit};
use super::finding::Finding;
use super::jsre::rx;
use super::lex::{self, rust, shell, yaml};
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

/// None of docs/rules.md: ER-62 is a rule of the playbook, and the title and the finding name it.
const RULE: u32 = 0;

/// The allow file: the server's sites.
pub const ALLOW: &str = "conformance/c186-allow.json";
/// The check's own files: they name the patterns.
pub const IMPLEMENTATION: [&str; 3] = [
    "tools/paddock-dev/src/check/c186.rs",
    "tools/paddock-dev/tests/it/check_c186.rs",
    ALLOW,
];

const BROKEN_FIX: &str =
    "Restore conformance/c186-allow.json: {\"allow\": [{\"path\": \"...\", \"site\": \"...\", \"reason\": \"...\", \"count\": 1}]}.";
const MACHINE_FIX: &str = "Read the value from configuration (git config, a declared setting in crates/paddock-ci-config, a file the machine owns) and give the machine's own value in docs/dev-setup.md; a test uses an invented value.";
const SERVER_FIX: &str = "Read the server and repository from `crate::ci_server` (REAL, REPO) or the job's `github.server_url` and `github.repository`; a site that cannot (a container image, a manifest, a published URL) gets an entry in conformance/c186-allow.json with a reason.";

/// The characters a name may not be glued to on either side.
const EDGE: &str = r"[^A-Za-z0-9_<>-]";

static PATTERNS: LazyLock<Vec<(&'static str, Regex)>> = LazyLock::new(|| {
    vec![
        (
            "machine",
            rx(&format!(
                r"(?:^|{EDGE})(d-gtr9|decryp7ology-dev|d7-mac-mini|vault-dev|172\.16\.1\.[0-9]{{1,3}})(?:$|{EDGE})"
            )),
        ),
        // The disks of the development Mac, as a path segment (`/d7`, `/d8/x`).
        ("machine", rx(r"(/d[78])(?:$|[^A-Za-z0-9_.<>-])")),
        (
            "machine",
            rx(r"((?:/Users/|/home/|\\{1,2}Users\\{1,2})decryp7)(?:$|[^A-Za-z0-9_-])"),
        ),
        ("server", SERVER.clone()),
    ]
});

static SERVER: LazyLock<Regex> = LazyLock::new(|| rx(r"(dev\.decryptology\.net)"));

/// Our own build image at a version, a digest or both, as a whole word or a whole quoted text.
static OWN_IMAGE: LazyLock<Regex> = LazyLock::new(|| {
    rx(r#"(^|[\s'"])dev\.decryptology\.net/decryp7/paddock-ci(?::v[0-9]+(?:@sha256:[0-9a-f]{64})?|@sha256:[0-9a-f]{64})($|[\s'"])"#)
});

/// A line that says in which image a job or a service runs.
static IMAGE_KEY: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:container|image):\s"));

/// Whether the workflow line `code` names the server for our own build image and for nothing else. It is read as a line: a line of a script
/// that looks the same passes too, and names the same image.
fn own_image_only(path: &str, code: &str) -> bool {
    path.starts_with(".gitea/workflows/") && IMAGE_KEY.is_match(code) && !SERVER.is_match(&OWN_IMAGE.replace_all(code, "$1$2"))
}

/// One site: its 1-based line, kind, the flagged text and the whole line as written.
#[derive(Debug, PartialEq, Eq)]
pub struct Site {
    /// The 1-based line.
    pub line: usize,
    /// `machine` or `server`.
    pub kind: &'static str,
    /// The flagged text.
    pub site: String,
    /// The whole line, for the allow entries.
    pub text: String,
}

/// What a machine name is, for the message: the name itself is not echoed, so the recorded answers (ER-46) hold no machine value; the
/// file and line locate it.
fn machine_class(site: &str) -> &'static str {
    if site.starts_with("/d") || site.starts_with("vault") {
        "a disk"
    } else if site.starts_with(|c: char| c.is_ascii_digit()) {
        "an address"
    } else if site.contains("Users") || site.starts_with("/home/") {
        "a user's home"
    } else {
        "a host"
    }
}

/// The language a code file is lexed as, or `None` for a file this check does not read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Lang {
    Rust,
    Yaml,
    /// Shell, TOML, Dockerfile and the others whose comment is a `#` that starts a word.
    Hash,
    /// JavaScript and TypeScript: whole-line comments only.
    Script,
    /// JSON and the rest: no comments.
    Plain,
}

fn lang_of(path: &str) -> Option<Lang> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map(|(_, e)| e.to_ascii_lowercase());
    match ext.as_deref() {
        Some("rs") => Some(Lang::Rust),
        Some("yml" | "yaml") => Some(Lang::Yaml),
        Some("sh" | "bash" | "toml" | "ps1" | "py") => Some(Lang::Hash),
        Some("mjs" | "cjs" | "js" | "ts") => Some(Lang::Script),
        Some("json" | "cmd" | "bat") => Some(Lang::Plain),
        Some(_) => None,
        None if name == "dev" || name == "Dockerfile" => Some(Lang::Hash),
        None => None,
    }
}

/// Whether `path` is a file the check reads: code, CI config and checks; not prose, history, generated data or the check's own files.
pub fn is_read(path: &str) -> bool {
    if IMPLEMENTATION.contains(&path)
        || path.starts_with("conformance/reserved/")
        || path.starts_with(".claude/densepack")
        || path == ".paddock-owner.toml"
    {
        return false;
    }
    if path.split('/').any(|c| matches!(c, "docs" | "node_modules" | "samples")) || path.ends_with("package-lock.json") {
        return false;
    }
    lang_of(path).is_some()
}

/// `text` with its comments blanked.
fn without_comments(text: &str, lang: Lang) -> String {
    match lang {
        Lang::Rust => lex::blank_ranges(text, &rust::comment_ranges(text)),
        Lang::Yaml => lex::blank_ranges(text, &yaml::comment_ranges(text)),
        Lang::Hash => lex::blank_ranges(text, &shell::comment_ranges(text)),
        Lang::Script => text
            .split('\n')
            .map(|l| {
                let t = l.trim_start();
                if t.starts_with("//") || t.starts_with("/*") || t.starts_with('*') {
                    ""
                } else {
                    l
                }
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Lang::Plain => text.to_string(),
    }
}

/// Every machine-specific literal of the file `path` with content `text`, one per line and kind, in line order.
pub fn sites(path: &str, text: &str) -> Vec<Site> {
    let Some(lang) = lang_of(path) else { return Vec::new() };
    let code = without_comments(text, lang);
    let original: Vec<&str> = text.split('\n').collect();
    let mut out = Vec::new();
    for (i, raw) in code.split('\n').enumerate() {
        let line = raw.strip_suffix('\r').unwrap_or(raw);
        for (kind, re) in PATTERNS.iter() {
            if let Some(m) = re.captures(line)
                && !(*kind == "server" && own_image_only(path, line))
            {
                let site = m.get(1).map_or("", |g| g.as_str());
                out.push(Site {
                    line: i + 1,
                    kind,
                    site: site.to_string(),
                    text: original.get(i).map_or("", |l| l.strip_suffix('\r').unwrap_or(l)).to_string(),
                });
            }
        }
    }
    out
}

static SPEC: allow_list::Spec = allow_list::Spec {
    id: "C186",
    rule: RULE,
    file: ALLOW,
    unseen: "a machine or server name",
    restore: BROKEN_FIX,
    growth_blocks: true,
    revert_counts: true,
};

/// The check.
pub struct C186;

impl Check for C186 {
    fn id(&self) -> &'static str {
        "C186"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "code, workflows and checks name no development machine (ER-62); the project's server only where listed"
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

    fn allow_list(&self) -> Option<&'static allow_list::Spec> {
        Some(&SPEC)
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    ALLOW,
                    "{\"allow\":[{\"path\":\"x/ok.yml\",\"site\":\"dev.decryptology.net\",\"reason\":\"the project's own registry\"}]}",
                ),
                // Red: a host in a runner label's job, a disk path in code, an address in a default.
                ("x/bad.yml", "jobs:\n  a:\n    runs-on: d-gtr9\n"),
                (
                    "x/bad.rs",
                    "const R: &str = \"/Volumes/vault-dev/x\";\nconst E: &str = \"172.16.1.220:15000\";\n",
                ),
                // Green: the listed server, a comment naming a machine, an invented value, a near miss.
                ("x/ok.yml", "# d-gtr9 is described here\nimage: dev.decryptology.net/x\n"),
                (
                    "x/ok.rs",
                    "// vault-dev in a comment\nconst V: &str = \"/Volumes/ci\"; // d7\nconst S: &str = \"d70-x\";\n",
                ),
                // Prose is not read.
                ("docs/prose-of-a-fixture.md", "d-gtr9\n"),
            ],
            expect: vec![("x/bad.yml", 3), ("x/bad.rs", 1), ("x/bad.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let (mut allow, ()) = match allow_list::read(ctx, &SPEC, allow_list::entries_only(ALLOW)) {
            Ok(read) => read,
            Err(broken) => return *broken,
        };
        let mut findings = Vec::new();
        for f in ctx.files().iter() {
            if !is_read(f) {
                continue;
            }
            let text = match allow.read(ctx, f) {
                Ok(Some(text)) => text,
                Ok(None) => continue,
                Err(unread) => {
                    findings.push(*unread);
                    continue;
                }
            };
            for s in sites(f, &text) {
                let (kind, site) = (s.kind, &s.site);
                if kind == "server" {
                    let message = match allow.admit(f, |entry| s.text.contains(entry)) {
                        Admit::Allowed => continue,
                        Admit::Beyond => format!("the project's server `{site}` beyond the count of its allow entry"),
                        Admit::Unlisted => format!("the project's server `{site}` is not in conformance/c186-allow.json"),
                    };
                    findings.push(Finding::error("C186", RULE, f, s.line, message, SERVER_FIX));
                } else {
                    findings.push(Finding::error(
                        "C186",
                        RULE,
                        f,
                        s.line,
                        format!(
                            "names a development machine ({}); a new or moved machine must work by configuration alone (ER-62)",
                            machine_class(site)
                        ),
                        MACHINE_FIX,
                    ));
                }
            }
        }
        allow.output(ctx, findings)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kinds(path: &str, text: &str) -> Vec<String> {
        sites(path, text)
            .iter()
            .map(|s| format!("{}:{}:{}", s.line, s.kind, s.site))
            .collect()
    }

    #[test]
    fn machine_names_addresses_and_homes_are_found_in_code() {
        assert_eq!(
            kinds(
                "a.rs",
                "let a = \"d-gtr9\";\nlet b = \"/Volumes/vault-dev/x\";\nlet c = \"172.16.1.220:15000\";\n"
            ),
            ["1:machine:d-gtr9", "2:machine:vault-dev", "3:machine:172.16.1.220"]
        );
        assert_eq!(
            kinds("a.sh", "cd /Users/decryp7/x\nssh decryp7ology-dev\n"),
            ["1:machine:/Users/decryp7", "2:machine:decryp7ology-dev"]
        );
        assert_eq!(kinds("a.json", "{\"disk\": \"/d7/x\"}\n"), ["1:machine:/d7"]);
    }

    #[test]
    fn a_machine_is_named_by_its_class_never_echoed() {
        let class = |text: &str| machine_class(&sites("a.rs", text)[0].site);
        assert_eq!(class("x = \"d-gtr9\""), "a host");
        assert_eq!(class("x = \"vault-dev\""), "a disk");
        assert_eq!(class("x = \"/d7/x\""), "a disk");
        assert_eq!(class("x = \"172.16.1.9\""), "an address");
        assert_eq!(class("x = \"/Users/decryp7/x\""), "a user's home");
    }

    #[test]
    fn comments_placeholders_invented_values_and_near_misses_are_not() {
        assert!(kinds("a.rs", "// d-gtr9\n/* vault-dev */ let x = 1; // d7\n").is_empty());
        assert!(kinds("a.yml", "# runs on d-gtr9\nx: 1 # d8\n").is_empty());
        assert!(kinds("a.sh", "echo hi # decryp7ology-dev\n").is_empty());
        assert!(kinds("a.mjs", "// d-gtr9\n * vault-dev\n").is_empty());
        assert!(
            kinds(
                "a.rs",
                "let p = \"<dev-targets>/wt\"; let u = \"\\u{d7}\"; let q = \"/Volumes/ci\"; let r = \"d70\"; let h = \"/Users/ana\";\n"
            )
            .is_empty()
        );
        assert!(kinds("a.rs", "let ip = \"172.16.0.9\"; let t = \"172.16.10.1\";\n").is_empty());
    }

    #[test]
    fn the_server_is_its_own_kind_and_a_line_is_judged_as_written() {
        let s = sites("a.yml", "image: dev.decryptology.net/decryp7/x\r\n");
        assert_eq!(
            (s[0].kind, s[0].site.as_str(), s[0].text.as_str()),
            ("server", "dev.decryptology.net", "image: dev.decryptology.net/decryp7/x")
        );
    }

    #[test]
    fn a_workflow_takes_our_own_build_image_without_an_entry_and_nothing_else() {
        let workflow = ".gitea/workflows/a.yml";
        let image = "dev.decryptology.net/decryp7/paddock-ci";
        let digest = "0123456789abcdef".repeat(4);
        for line in [
            format!("      image: {image}:v3"),
            format!("      image: \"{image}:v12\" # the same as ci.yml"),
            format!("    container: {image}@sha256:{digest}"),
            format!("      image: {image}:v5@sha256:{digest}"),
            format!("    container: ${{{{ matrix.os == 'ubuntu-latest' && '{image}:v3' || '' }}}}"),
            format!("    container: ${{{{ (inputs.kit && '{image}:v4' || '{image}:v3') || '' }}}}"),
        ] {
            assert!(kinds(workflow, &line).is_empty(), "{line}");
        }
        for line in [
            "      image: dev.decryptology.net/decryp7/other:v3".to_string(),
            "      image: dev.decryptology.net/else/paddock-ci:v3".to_string(),
            "      image: dev.decryptology.net/decryp7/paddock-ci-x:v3".to_string(),
            format!("      image: {image}"),
            format!("      image: {image}:latest"),
            format!("      image: {image}:${{{{ inputs.tag }}}}"),
            format!("      image: {image}:v3-x"),
            format!("      image: {image}@sha256:{}", &digest[1..]),
            format!("      image: {image}:v5@sha256:{}", &digest[1..]),
            format!("      image: x.{image}:v3"),
            format!("    container: ${{{{ a && '{image}:v3' || 'dev.decryptology.net/decryp7/other:v3' }}}}"),
            format!("        run: docker pull {image}:v3"),
            format!("      - uses: docker://{image}:v3"),
            format!("            {image}:v3"),
        ] {
            assert_eq!(kinds(workflow, &line), ["1:server:dev.decryptology.net"], "{line}");
        }
        // Another file, and a machine in such a line.
        let line = format!("image: {image}:v3");
        for path in [".gitea/actions/a/action.yml", "apps/a/compose.yml", "x/.gitea/workflows/a.yml"] {
            assert_eq!(kinds(path, &line), ["1:server:dev.decryptology.net"], "{path}");
        }
        assert_eq!(
            kinds(workflow, &format!("image: '{image}:v3' || '172.16.1.9/x'")),
            ["1:machine:172.16.1.9"]
        );
    }

    #[test]
    fn code_files_only() {
        for f in [
            "tools/x/src/a.rs",
            ".gitea/workflows/ci.yml",
            "dev",
            "scripts/a.mjs",
            "crates/Cargo.toml",
            "ci-image/Dockerfile",
        ] {
            assert!(is_read(f), "{f}");
        }
        for f in [
            "docs/prose-of-a-fixture.md",
            "apps/a/docs/x.rs",
            "README.md",
            "package-lock.json",
            ALLOW,
            "apps/debrief/samples/g.py",
            "conformance/reserved/C1-x",
        ] {
            assert!(!is_read(f), "{f}");
        }
    }
}
