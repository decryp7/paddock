//! C111 (rule 3: fix everything locally first; ER-9): every workflow and every composite action parses as YAML. The other workflow
//! checks read the files with line scanners ([`super::util::workflows`]), which accept text a real parser rejects, and a Gitea run that
//! cannot parse a file fails (or silently drops a value) only after the push. The trigger, 2026-11-12: an unquoted `if: !cancelled()` is
//! a YAML tag, not the expression. One finding per problem, with file, line, message and the next step.
//!
//! Runs for the Paddock root (`--app paddock`) only. Files: `.gitea/workflows/*.yml|yaml` and `.gitea/actions/**/action.yml|yaml`.
//! A tree with no such file is "check broken" (an error no waiver covers), never a pass; a file that cannot be read is not measured.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C111-workflow-yaml.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c111-*.json` and `tests/it/check_c111.rs` holds this check to them. The parser is
//! `yaml-rust2`'s event parser instead of the `yaml` package, so it reports the same problems (an unresolved tag, a duplicate map key,
//! text that is not YAML) and the JavaScript package's wording for the first two; a syntax error is worded by the Rust parser and the
//! parser stops at the first one, so a file with a syntax error gets one finding (the JavaScript package listed all).

use super::finding::Finding;
use super::outcome::Outcome;
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;
use yaml_rust2::parser::{Event, MarkedEventReceiver, Parser};
use yaml_rust2::scanner::Marker;

static FILE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"^\.gitea/(workflows/[^/]+|actions/(?:.+/)?action)\.ya?ml$").expect("the C111 file pattern compiles"));

const NEXT: &str = "Fix the YAML at this line. A value that starts with `!`, `*`, `&`, `@` or a backtick must be quoted, for example `if: ${{ !cancelled() }}`. Re-run: ./dev conformance --app paddock --root . --only C111";

/// One open collection: a sequence, or a mapping with the keys it has seen and whether the next node is a key.
enum Frame {
    Seq,
    Map { keys: HashSet<String>, key_next: bool },
}

/// Collects the problems of one document: `(line, message)`.
#[derive(Default)]
struct Reader {
    stack: Vec<Frame>,
    problems: Vec<(usize, String)>,
}

impl Reader {
    /// A node that is a whole key or value ended; the enclosing mapping now expects the other.
    fn node_done(&mut self) {
        if let Some(Frame::Map { key_next, .. }) = self.stack.last_mut() {
            *key_next = !*key_next;
        }
    }

    /// A scalar key of the enclosing mapping, seen again.
    fn key(&mut self, text: &str, at: Marker) {
        if let Some(Frame::Map { keys, key_next: true }) = self.stack.last_mut()
            && !keys.insert(text.to_string())
        {
            self.problems.push((at.line(), "Map keys must be unique".to_string()));
        }
    }
}

impl MarkedEventReceiver for Reader {
    fn on_event(&mut self, ev: Event, at: Marker) {
        match ev {
            Event::Scalar(text, _, _, _) => {
                self.key(&text, at);
                self.node_done();
            }
            Event::SequenceStart(..) => {
                self.stack.push(Frame::Seq);
            }
            Event::MappingStart(..) => {
                self.stack.push(Frame::Map {
                    keys: HashSet::new(),
                    key_next: true,
                });
            }
            Event::SequenceEnd | Event::MappingEnd => {
                self.stack.pop();
                self.node_done();
            }
            Event::Alias(_) => self.node_done(),
            _ => {}
        }
    }
}

/// The problems of one YAML text: `(line, message)`, in the order found.
fn yaml_problems(text: &str) -> Vec<(usize, String)> {
    let mut reader = Reader::default();
    let mut parser = Parser::new_from_str(text);
    if let Err(e) = parser.load(&mut reader, true) {
        reader.problems.push((e.marker().line(), e.info().to_string()));
    }
    // A tag that is not a core `!!` tag resolves to nothing: the value is read wrongly (the parser accepts it).
    for (line, tag) in super::lex::yaml::tags(text) {
        if tag != "!" && !tag.starts_with("!!") && !tag.starts_with("!<") {
            reader.problems.push((line, format!("Unresolved tag: {tag}")));
        }
    }
    reader.problems.sort_by_key(|p| p.0);
    reader.problems
}

/// The check.
pub struct C111;

impl Check for C111 {
    fn id(&self) -> &'static str {
        "C111"
    }

    fn rule(&self) -> u32 {
        3
    }

    fn title(&self) -> &'static str {
        "workflows and actions parse as YAML"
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
                (".gitea/workflows/ok.yml", "name: ci\njobs:\n  a:\n    if: ${{ !cancelled() }}\n"),
                (".gitea/workflows/bad.yml", "name: ci\njobs:\n  a:\n    if: !cancelled()\n"),
                (".gitea/actions/x/action.yml", "x: 1\nx: 2\n"),
                (".gitea/other/not-read.yml", "x: 1\nx: 2\n"),
            ],
            expect: vec![(".gitea/workflows/bad.yml", 4), (".gitea/actions/x/action.yml", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        if ctx.config().app() != "paddock" {
            return CheckOutput {
                findings: Vec::new(),
                probes: 1,
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: "not the Paddock root: nothing to parse".to_string(),
                },
            };
        }
        let files: Vec<String> = ctx.files().iter().filter(|f| FILE.is_match(f)).cloned().collect();
        if files.is_empty() {
            return CheckOutput {
                findings: vec![
                    Finding::error(
                        "C111",
                        3,
                        ".gitea",
                        1,
                        "check broken: no workflow or action file was found to parse",
                        "Run it with --root at the repository root; a tree without .gitea/ should not select C111.",
                    )
                    .unwaivable()
                    .with_outcome(Outcome::CheckBroken),
                ],
                probes: 1,
                completed: true,
                precondition: Precondition {
                    met: true,
                    detail: "no workflow or action file (reported as check broken)".to_string(),
                },
            };
        }
        let mut out = Vec::new();
        for f in &files {
            let Ok(text) = ctx.read_needed(f) else { continue };
            for (line, message) in yaml_problems(&text) {
                out.push(Finding::error("C111", 3, f, line.max(1), format!("YAML: {message}"), NEXT));
            }
        }
        CheckOutput {
            findings: out,
            probes: files.len(),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{} workflow and action files parsed", files.len()),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tag_a_duplicate_key_and_a_syntax_error_are_problems_and_a_quoted_bang_is_not() {
        assert_eq!(
            yaml_problems("a:\n  if: !cancelled()\n"),
            [(2, "Unresolved tag: !cancelled()".to_string())]
        );
        assert_eq!(yaml_problems("x: 1\nx: 2\n"), [(2, "Map keys must be unique".to_string())]);
        assert_eq!(yaml_problems("a: [1\n").len(), 1);
        assert!(yaml_problems("if: '!cancelled()'\nb: !!str 1\nc:\n  - x: 1\n  - x: 2\nd: {y: 1}\ne: {y: 1}\n").is_empty());
    }
}
