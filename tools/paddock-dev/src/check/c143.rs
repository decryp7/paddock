//! C143 (ER-21 class "a program path that is not a path": `join('.', 'dev')` returns `'dev'` (no leading `./`), so `spawn` looks the
//! program up on PATH, not in the folder. tag.yml's checker ran the wrong `./dev` (or none) from 2026-11-12 until run 8384; fixed in
//! 774eea41c with `resolve`). A call of node:child_process `spawn`, `spawnSync`, `execFile`, `execFileSync` or `fork` whose program
//! argument is a `path.join(..)` / `join(..)` (also `path.posix.join`, `path.win32.join`) with a RELATIVE string literal first part
//! (`'.'`, `'..'`, `''`, `'./x'`, `'scripts'`, not `/x`, `C:\x`, `~`), or a variable whose `const`/`let`/`var` in the same file is such a
//! join, is a finding. Use `resolve(..)` (absolute) or an absolute path. A first part that is an expression (`root`, `__dirname`,
//! `process.cwd()`) is not judged: it is usually absolute. Read in every tracked .mjs/.cjs/.js/.mts/.cts/.ts file that mentions
//! child_process, comments and string contents masked (`mask_ts`, the one JavaScript masker). No parser or type checker: limits are a
//! variable assigned in another file or by a later `=`, a join built from a spread or an alias of `join` (`import { join as j }`), and a
//! program passed through a helper.
//! ER-41: blocking (mode gate) since its first green run on the real tree, ci.yml run 8869 (cdd4c3d10, 2026-11-24).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C143-spawn-joined-path.mjs`, retired with decision 371): its answers are
//! recorded in `tests/fixtures/check/recorded/c143-*.json` and `tests/it/check_c143.rs` holds this check to them.

use super::c71::mask_ts;
use super::finding::Finding;
use super::jsre::{LineIndex, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use regex::Regex;
use std::sync::LazyLock;

static SOURCE: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:mjs|cjs|js|mts|cts|ts)$"));
static CALL: LazyLock<Regex> =
    LazyLock::new(|| rx(r"(?:(?:child_process|cp|childProcess)\s*\.\s*)?(spawn|spawnSync|execFile|execFileSync|fork)\s*\("));
static FUNCTION_BEFORE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfunction\s*\*?\s*$"));
static JOIN: LazyLock<Regex> =
    LazyLock::new(|| rx(r"^\s*(?:await\s+)?(?:(?:node:)?path\s*\.\s*(?:posix\s*\.\s*|win32\s*\.\s*)?)?join\s*\("));
static SINGLE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?s)^\s*'(.*?)'\s*(?:,|\))"));
static DOUBLE: LazyLock<Regex> = LazyLock::new(|| rx(r#"(?s)^\s*"(.*?)"\s*(?:,|\))"#));
static IDENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*([A-Za-z_$][\w$]*)\s*$"));
static ABSOLUTE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:[\\/]|[A-Za-z]:|~)"));

/// A JavaScript identifier character, or `$`; for what a match may not follow.
fn word_or_dollar(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '$'
}

/// The `[start, end)` of the first argument of the call whose `(` is at `open` (masked `code` gives the structure).
fn first_arg(code: &str, open: usize) -> (usize, usize) {
    let mut depth = 0;
    for (i, c) in code[open..].char_indices() {
        match c {
            '(' | '[' | '{' => depth += 1,
            ')' | ']' | '}' => {
                depth -= 1;
                if depth == 0 {
                    return (open + 1, open + i);
                }
            }
            ',' if depth == 1 => return (open + 1, open + i),
            _ => {}
        }
    }
    (open + 1, code.len())
}

/// Whether `part` (a string literal's content) is a relative path: not absolute, not a drive, not `~`.
pub fn is_relative_part(part: &str) -> bool {
    !ABSOLUTE.is_match(part)
}

/// Whether `expr` (original text) is a join call whose first part is a relative string literal.
pub fn relative_join(expr: &str) -> bool {
    let Some(m) = JOIN.find(expr) else { return false };
    let rest = &expr[m.end()..];
    let first = match rest.trim_start_matches(super::jsre::is_js_space).chars().next() {
        Some('\'') => SINGLE.captures(rest),
        Some('"') => DOUBLE.captures(rest),
        _ => None,
    };
    first.is_some_and(|c| is_relative_part(&c[1]))
}

/// One hit: the 1-based line and the message.
#[derive(Debug, PartialEq, Eq)]
pub struct Hit {
    /// The line of the call.
    pub line: usize,
    /// What is wrong.
    pub message: String,
}

/// Byte offsets of the same character in the masked text and the original (one blank per character: [`mask_ts`]).
struct Offsets {
    same: bool,
    masked_char: Vec<usize>,
    text_byte: Vec<usize>,
}

impl Offsets {
    fn new(text: &str, masked: &str) -> Offsets {
        if text.len() == masked.len() && text.is_ascii() {
            return Offsets {
                same: true,
                masked_char: Vec::new(),
                text_byte: Vec::new(),
            };
        }
        let mut text_byte: Vec<usize> = text.char_indices().map(|(i, _)| i).collect();
        text_byte.push(text.len());
        let mut masked_char = vec![0; masked.len() + 1];
        let mut n = 0;
        for (i, c) in masked.char_indices() {
            for k in 0..c.len_utf8() {
                masked_char[i + k] = n;
            }
            n += 1;
        }
        masked_char[masked.len()] = n;
        Offsets {
            same: false,
            masked_char,
            text_byte,
        }
    }

    /// The byte offset in the original text of the masked byte offset `at`.
    fn text(&self, at: usize) -> usize {
        if self.same { at } else { self.text_byte[self.masked_char[at]] }
    }
}

/// The calls of `text` whose program is a join with a relative first part.
pub fn joined_program_calls(text: &str) -> Vec<Hit> {
    if !text.contains("child_process") {
        return Vec::new();
    }
    let code = mask_ts(text);
    let offsets = Offsets::new(text, &code);
    let lines = LineIndex::new(text);
    let mut out = Vec::new();
    let mut pos = 0;
    while pos <= code.len() {
        let Some(caps) = CALL.captures_at(&code, pos) else { break };
        let Some(m) = caps.get(0) else { break };
        // The JavaScript pattern has `(?<![\w$])` in front: a match after a word character is not one; look again one character on.
        if code[..m.start()].chars().next_back().is_some_and(word_or_dollar) {
            pos = m.start() + code[m.start()..].chars().next().map_or(1, char::len_utf8);
            continue;
        }
        pos = m.end();
        let before: String = {
            let mut tail: Vec<char> = code[..m.start()].chars().rev().take(20).collect();
            tail.reverse();
            tail.into_iter().collect()
        };
        if FUNCTION_BEFORE.is_match(&before) {
            continue; // a declaration, not a call
        }
        let open = m.end() - 1;
        let (a, b) = first_arg(&code, open);
        let arg = &text[offsets.text(a)..offsets.text(b)];
        let mut why: Option<String> = None;
        if relative_join(arg) {
            why = Some(format!("`{}`", arg.split_whitespace().collect::<Vec<_>>().join(" ")));
        } else if let Some(ident) = IDENT.captures(&code[a..b]) {
            let name = regex::escape(&ident[1]);
            let assign = rx(&format!(r"(?:const|let|var)\s+{name}\s*=\s*"));
            let mut at = 0;
            while let Some(d) = assign.find_at(&code, at) {
                if code[..d.start()].chars().next_back().is_some_and(|c| word_or_dollar(c) || c == '.') {
                    at = d.start() + 1;
                    continue;
                }
                at = d.end();
                let from = offsets.text(d.end());
                let rest: String = text[from..].chars().take(400).collect();
                if relative_join(&rest) {
                    why = Some(format!(
                        "`{}`, assigned on line {} from a join with a relative first part",
                        &ident[1],
                        lines.line(offsets.text(d.start()))
                    ));
                    break;
                }
            }
        }
        if let Some(why) = why {
            let call = &caps[1];
            out.push(Hit {
                line: lines.line(offsets.text(m.start())),
                message: format!(
                    "{call}(..) takes the program {why}: `join('.', 'x')` returns `'x'`, which is looked up on PATH, not in the folder"
                ),
            });
        }
    }
    out
}

/// The check.
pub struct C143;

impl Check for C143 {
    fn id(&self) -> &'static str {
        "C143"
    }

    fn rule(&self) -> u32 {
        21
    }

    fn title(&self) -> &'static str {
        "A spawned program is never a join with a relative first part"
    }

    fn scope(&self) -> CheckScope {
        CheckScope::Root
    }

    fn mode(&self) -> Mode {
        Mode::Gate
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "scripts/a.mjs",
                    "import { spawn } from 'node:child_process';\nspawn(join('.', 'dev'), []);\n",
                ),
                (
                    "scripts/b.mjs",
                    "import { spawn } from 'node:child_process';\nspawn(resolve(root, 'dev'), []);\n",
                ),
                ("scripts/c.mjs", "spawn(join('.', 'dev'));\n"),
            ],
            expect: vec![("scripts/a.mjs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread: Vec<String> = Vec::new();
        let mut probes = 0;
        for f in ctx.files().iter() {
            if !SOURCE.is_match(f) || f.contains("node_modules/") {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            probes += 1;
            for hit in joined_program_calls(&text) {
                out.push(Finding::error(
                    "C143",
                    21,
                    f,
                    hit.line,
                    hit.message,
                    "Use `resolve(..)` (absolute, from the process folder) or an absolute path as the program; `join` never adds the leading `./`.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} JavaScript and TypeScript sources read"),
            },
        }
        .unless_unread(&unread)
    }
}
