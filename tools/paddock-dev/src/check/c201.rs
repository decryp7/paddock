//! C201: no real clock decides a Rust test's verdict (decisions 693, 711, 852, 857; ER-12, ER-21, ER-62). One generic check for a class
//! seen again and again: **a wall clock decides whether a test passes**, so a busy machine turns it red (the sccache probe's 300 ms, the
//! network stall guard, the browser watch, the ipc launch). Older partial checks each read one name list; this one reads the shape. It is
//! meant to replace C30, C71's Rust half and C193's test half.
//!
//! **Blocks from day one** (`Mode::Gate`, ER-41): no report-only entry and no baseline. `areas` lists only areas that are at zero.
//!
//! Read: the Rust test code of the files in scope (a file under a `tests` folder or named `tests.rs` or `*_tests.rs`, and the
//! `#[cfg(test)]` items of any other file), comments and string insides masked. The unit is the **function**.
//! - In an integration-test file (`tests/` folder) every function is read line by line, except one that runs on a clock port (a word of
//!   `fake_clock`, whole word, so `SystemClock` is not `Clock`, and no real clock call in it) or that carries a marker.
//! - In a `#[cfg(test)]` item of a source file a function is read only when it touches the real world (a std word: threads, sockets,
//!   processes, `Instant::now`, `SystemClock`, real sleeps; a word of `real_world_also`; or a call to a function of the same file that
//!   does, or that such a function calls), so a pure judge in a unit test that takes a `Duration` as data needs no marker.
//!
//! One finding per line:
//! - **R1** a `Duration` built from a literal (`Duration::from_millis(300)`) or from a name bound to one in the same file, outside an
//!   assertion and a binding: a time limit of the test's own that reaches a call, a field or a builder.
//! - **R2** a duration string (`"60s"`, `"--timeout=5s"`) given to a program on such a line.
//! - **R3** `.elapsed()`, `duration_since` or `Instant::now() -` outside a print call and outside the message arguments of an assertion,
//!   a `panic!` or a `format!`: elapsed time in a verdict.
//! - **R4** `thread::sleep(`: a real sleep.
//! - **R5** `let _ =` over `wait_timeout`, `recv_timeout` or `*_within(`: a wait result thrown away.
//! - **R6** a name with a hang-guard word that a test binds to a `Duration` of its own: the word promises the shared bound, and every line that
//!   uses it is exempt.
//!
//! Blind spots (a finding is a place to read; a miss is a function the reading skips): a limit passed through a helper in another file, a
//! value computed at run time (`limit * 2`), a Duration inside a macro other than the print and assert forms, and, in a source file's
//! `#[cfg(test)]` items, a real-world start the word lists do not name. A product-code start judged by hand is not read here.
//!
//! **Marker:** `// clock: expires — <the peer that never answers>` (the expiry is the subject of the test), `// clock: data — <why>` (the
//! value is data, not a limit) or `// clock: absence — <what must not happen>` (a wait that can only pass vacuously when slow). The text
//! after the dash is required: a marker without it is no marker. A marker covers its line, the comment block directly above the line, and
//! the line above; on a function's signature line or in the comment and attribute lines directly above it, it covers the function.
//! **Exempt:** a line with a hang-guard word (`hang_guard` of the config), a fake-clock word, `Duration::ZERO` and `Duration::MAX`.
//!
//! **Shipped code** in `product_areas` is read by [`product`], with a marker of its own.
//!
//! **A shipped file has no name of a test.** Many checks and the planner go by the name (`paddock_repo_graph::model::os::is_test_file`) and leave
//! such a file out, so it would be read by none of them. In the whole tree, by [`built`].
//!
//! **Config** is `conformance/c201.toml`, optional: `areas` (path prefixes; default the whole tree), `product_areas` (the same; default none), `hang_guard` (the words that mark a
//! hang bound), `fake_clock` (the one list of clock-port words), `real_world_also`, `fix` (the advice a finding carries). No path or name
//! of one repository is in the code (ER-62). Rust host only.

use super::finding::Finding;
use super::jsre::rx;
use super::lex::rust::{mask, production_lines};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx, Mode};
use paddock_repo_graph::model::os::is_test_file;
use regex::Regex;
use std::sync::LazyLock;

mod built;
mod product;

/// A wait ends when the thing ends (docs/rules.md, from decision 852).
const RULE: u32 = 138;

/// The config file, relative to the root.
pub const CONFIG: &str = "conformance/c201.toml";

/// The advice of a finding when the config has no `fix`.
const FIX: &str = "Judge by progress or an event, not a wall clock (ER-12); a limit the test needs to run out carries `// clock: expires — <the peer that never answers>`.";

/// The advice of a finding in shipped code.
const PRODUCT_FIX: &str = "End it when nothing moves (`Limits::hang_guarded`), or wait for the end itself (`wait_gone`, `waiting_lock`), and answer \"not known\" at the last end; where the time is the matter, say beside it what follows when it is over: `// clock: matter — <why>` (\"it failed\" is no answer). A text that only names a limit says `it ends nothing`.";

/// The advice for a shipped file whose name says test.
const NAME_FIX: &str = "Rename it, so that its name says neither `tests` nor `*_tests` (a command can end in `_`: `setup_tests_.rs` is `setup-tests`), or declare it below `#[cfg(test)]` when it is a test.";

static LITERAL: LazyLock<Regex> = LazyLock::new(|| rx(r"Duration::(from_(secs|millis|micros|nanos|secs_f64|secs_f32|mins|hours)|new)\("));
static DURATION_STRING: LazyLock<Regex> = LazyLock::new(|| rx(r#""(?:--?[A-Za-z-]+[= ])?[0-9]+(?:\.[0-9]+)?(?:ms|s|m|h)""#));
static FN_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+([A-Za-z_][A-Za-z0-9_]*)"));
static FN_ITEM: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*(?:pub(?:\([a-z: ]+\))?\s+)?(?:(?:async|const|unsafe)\s+)*fn\s+[A-Za-z_]"));
static BINDING: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"^\s*(?:pub(?:\([a-z]+\))?\s+)?(?:const|static|let(?:\s+mut)?)\s+([A-Za-z_][A-Za-z0-9_]*)\s*(?::\s*[^=]+)?=\s*(?:std::time::|time::)?Duration::(from_|new\()",
    )
});
/// A marker with its reason: the dash and some text after it are part of it.
static MARKER: LazyLock<Regex> = LazyLock::new(|| rx(r"//\s*clock: (?:expires|data|absence) — \S"));
/// A macro whose call is printing or asserting.
static MACRO: LazyLock<Regex> = LazyLock::new(|| {
    rx(
        r"\b(e?print(?:ln)?|format|panic|write(?:ln)?|unreachable|todo|unimplemented|(?:debug_)?assert(?:_eq|_ne)?)!\s*\(|\blog::[a-z]+!\s*\(",
    )
});

/// What `conformance/c201.toml` holds.
#[derive(Debug, Default)]
pub struct Settings {
    /// Path prefixes the check reads; empty means the whole tree.
    pub areas: Vec<String>,
    /// Path prefixes whose shipped code is read too ([`product`]); empty means none.
    pub product_areas: Vec<String>,
    /// Words that mark a hang bound; none means no word is one.
    pub hang_guard: Vec<String>,
    /// Words that mark a clock the test drives (replaces the default).
    pub fake_clock: Option<Vec<String>>,
    /// Words that mark a function as touching the real world, besides the built-in std ones (threads, sockets, processes, real clocks).
    pub real_world_also: Vec<String>,
    /// The advice a finding carries (replaces the default).
    pub fix: Option<String>,
}

impl Settings {
    /// Reads the config text; a text that is not a table of the known keys is `Err` with what to fix.
    pub fn parse(text: &str) -> Result<Settings, String> {
        let table: toml::Table = text.parse().map_err(|e| format!("{CONFIG}: {e}"))?;
        let list = |k: &str| -> Result<Option<Vec<String>>, String> {
            match table.get(k) {
                None => Ok(None),
                Some(toml::Value::Array(a)) => a
                    .iter()
                    .map(|v| {
                        v.as_str()
                            .map(str::to_string)
                            .ok_or_else(|| format!("{CONFIG}: `{k}` holds only strings"))
                    })
                    .collect::<Result<Vec<_>, _>>()
                    .map(Some),
                Some(_) => Err(format!("{CONFIG}: `{k}` is a list of strings")),
            }
        };
        if let Some(k) = table
            .keys()
            .find(|k| !["areas", "product_areas", "hang_guard", "fake_clock", "real_world_also", "fix"].contains(&k.as_str()))
        {
            return Err(format!("{CONFIG}: unknown key `{k}`"));
        }
        let fix = match table.get("fix") {
            None => None,
            Some(toml::Value::String(s)) => Some(s.clone()),
            Some(_) => return Err(format!("{CONFIG}: `fix` is a string")),
        };
        Ok(Settings {
            areas: list("areas")?.unwrap_or_default(),
            product_areas: list("product_areas")?.unwrap_or_default(),
            hang_guard: list("hang_guard")?.unwrap_or_default(),
            fake_clock: list("fake_clock")?,
            real_world_also: list("real_world_also")?.unwrap_or_default(),
            fix,
        })
    }

    fn fake(&self) -> Vec<String> {
        self.fake_clock.clone().unwrap_or_else(|| {
            ["Clock", "ManualClock", "FakeClock", ".advance("]
                .iter()
                .map(|s| (*s).to_string())
                .collect()
        })
    }

    fn real(&self) -> Vec<String> {
        let mut all: Vec<String> = [
            "thread::spawn",
            "thread::scope",
            "thread::sleep",
            ".spawn(",
            "TcpStream",
            "TcpListener",
            "UdpSocket",
            "UnixStream",
            "UnixListener",
            "Command::new",
            "Instant::now",
            "SystemTime::now",
            "SystemClock",
            "wait_timeout",
            "recv_timeout",
        ]
        .iter()
        .map(|s| (*s).to_string())
        .collect();
        all.extend(self.real_world_also.iter().cloned());
        all
    }

    fn in_scope(&self, rel: &str) -> bool {
        self.areas.is_empty() || self.areas.iter().any(|a| rel.starts_with(a.as_str()))
    }
}

/// Which rule a finding is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Rule {
    /// A duration string (`"60s"`) given to a program.
    R2,
    /// A literal limit reaches a call, a field or a builder.
    R1,
    /// Elapsed time in a verdict.
    R3,
    /// A real sleep.
    R4,
    /// A discarded wait result.
    R5,
    /// A hang bound of the test's own.
    R6,
}

/// Whether line `i` carries a marker: on it, on the line above, or in the comment block directly above.
fn marked(raw: &[&str], i: usize, marker: &Regex) -> bool {
    if marker.is_match(raw[i]) || (i > 0 && marker.is_match(raw[i - 1])) {
        return true;
    }
    let mut k = i;
    while k > 0 && raw[k - 1].trim_start().starts_with("//") {
        k -= 1;
        if marker.is_match(raw[k]) {
            return true;
        }
    }
    false
}

/// Whether the `{` at byte `c` of masked line `j` opens a block or a closure body, not a struct literal: a type name before it (an
/// upper-case word) is a literal unless the line is an `if`, `while`, `match` or `for`; a `)`, `|`, `=>`, `->`, `else`, `loop` or a
/// lower-case word is a block. A brace alone on its line takes the line above.
fn opens_block(m: &[&str], j: usize, c: usize) -> bool {
    let mut line = j;
    let mut before = m[j][..c].to_string();
    while before.trim().is_empty() && line > 0 {
        line -= 1;
        before = m[line].to_string();
    }
    let t = before.trim_end();
    if t.is_empty() {
        return true;
    }
    if t.ends_with(')') || t.ends_with('|') || t.ends_with("=>") || t.ends_with("->") {
        return true;
    }
    let word: String = t
        .chars()
        .rev()
        .take_while(|c| c.is_alphanumeric() || *c == '_')
        .collect::<Vec<_>>()
        .into_iter()
        .rev()
        .collect();
    let control = ["if ", "while ", "match ", "for "]
        .iter()
        .any(|k| t.contains(k) || t.starts_with(k.trim_end()));
    let is_type = word.chars().next().is_some_and(|c| c.is_uppercase());
    !(is_type && !control)
}

/// The bracket depth at the start of each line of the masked text.
fn depths(m: &[&str]) -> Vec<usize> {
    let mut d = 0usize;
    m.iter()
        .map(|l| {
            let at_start = d;
            for c in l.chars() {
                match c {
                    '(' | '[' | '{' => d += 1,
                    ')' | ']' | '}' => d = d.saturating_sub(1),
                    _ => {}
                }
            }
            at_start
        })
        .collect()
}

/// Whether line `i` is covered by a marker: its own marker (`marked`), or the marker above the first line of the statement it belongs to,
/// up to the statement's closing `;`. The coverage stops at a `{` that opens a block or a closure body: a marker above
/// `std::thread::scope(|s| { .. })` or `if big { .. }` covers the head of the statement, not what is inside. `depth[j]` is the bracket depth
/// at the start of line `j` of the masked text.
fn covered(raw: &[&str], m: &[&str], depth: &[usize], i: usize, marker: &Regex) -> bool {
    if marked(raw, i, marker) {
        return true;
    }
    let boundary = |j: usize| {
        // The line before `j` that holds code ends a statement, opens a block, closes one or is an attribute.
        match (0..j).rev().find(|&k| !m[k].trim().is_empty()) {
            None => true,
            Some(k) => {
                let t = m[k].trim_end();
                t.ends_with(';')
                    || t.ends_with('}')
                    || (t.ends_with('{') && opens_block(m, k, t.len() - 1))
                    || (t.trim_start().starts_with("#[") && t.ends_with(']'))
            }
        }
    };
    // The first line of the statement `i` is in: the nearest line at or above it that starts one at the lowest depth seen.
    let mut low = depth[i];
    let mut start = i;
    for j in (0..=i).rev() {
        low = low.min(depth[j]);
        if depth[j] <= low && boundary(j) && !m[j].trim().is_empty() {
            start = j;
            break;
        }
    }
    if !marked(raw, start, marker) {
        return false;
    }
    // A block opened between the statement's first line and line `i` that is still open at `i` hides `i` from the marker.
    let mut open: Vec<bool> = Vec::new(); // true: a block
    for (j, line) in m.iter().enumerate().take(i).skip(start) {
        for (c, ch) in line.char_indices() {
            match ch {
                '{' => open.push(opens_block(m, j, c)),
                '(' | '[' => open.push(false),
                ')' | ']' | '}' => {
                    open.pop();
                }
                _ => {}
            }
        }
    }
    !open.iter().any(|&block| block)
}

/// A function carries a marker on its own signature line or on the attribute and comment lines directly above it.
fn fn_marked(raw: &[&str], start: usize, marker: &Regex) -> bool {
    if marker.is_match(raw[start]) {
        return true;
    }
    let mut i = start;
    while i > 0 {
        let t = raw[i - 1].trim_start();
        if t.starts_with("#[") || t.starts_with("//") {
            if marker.is_match(t) {
                return true;
            }
            i -= 1;
        } else {
            break;
        }
    }
    false
}

/// Whether `word` at byte `at` of `line` is a whole word.
fn word_at(line: &str, at: usize, word: &str) -> bool {
    let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
    !id(line[..at].chars().next_back()) && !id(line[at + word.len()..].chars().next())
}

fn has_word(line: &str, word: &str) -> bool {
    let mut from = 0;
    while let Some(p) = line[from..].find(word) {
        let at = from + p;
        let before = line[..at].chars().next_back();
        let after = line[at + word.len()..].chars().next();
        let id = |c: Option<char>| c.is_some_and(|c| c.is_alphanumeric() || c == '_');
        if !id(before) && !id(after) {
            return true;
        }
        from = at + word.len();
    }
    false
}

/// Byte ranges of the masked text.
type Regions = Vec<(usize, usize)>;

/// The call of an assertion: where its arguments start and end, and whether it compares two values (`assert_eq!`, `assert_ne!`).
type Assert = (usize, usize, bool);

/// The byte ranges of the masked text inside macro calls: `(printing, asserting)`. Printing: every argument of a print, format, panic
/// or log call, and the message arguments of an assertion (after its condition, or after its two compared values). Asserting: the whole
/// call of an assertion.
fn macro_regions(masked: &str) -> (Regions, Vec<Assert>) {
    let b = masked.as_bytes();
    let (mut printing, mut asserting) = (Vec::new(), Vec::new());
    for c in MACRO.captures_iter(masked) {
        let whole = c.get(0).map(|m| m.end()).unwrap_or(0);
        let name = c.get(1).map(|m| m.as_str()).unwrap_or("log");
        let (mut depth, mut commas, mut end) = (1usize, Vec::new(), None);
        for (k, &ch) in b.iter().enumerate().skip(whole) {
            match ch {
                b'(' | b'[' | b'{' => depth += 1,
                b')' | b']' | b'}' => {
                    depth -= 1;
                    if depth == 0 {
                        end = Some(k);
                        break;
                    }
                }
                b',' if depth == 1 => commas.push(k),
                _ => {}
            }
        }
        let Some(end) = end else { continue };
        if name.contains("assert") {
            let compares = name.ends_with("_eq") || name.ends_with("_ne");
            asserting.push((whole, end, compares));
            let skip = if compares { 2 } else { 1 };
            if let Some(&at) = commas.get(skip - 1) {
                printing.push((at, end));
            }
        } else {
            printing.push((whole, end));
        }
    }
    (printing, asserting)
}

fn in_assert(asserts: &[Assert], at: usize) -> bool {
    asserts.iter().any(|&(a, b, _)| at >= a && at < b)
}

/// Whether the value that starts at byte `pos` of the masked text is a compared value, not a limit given to a call: it follows a
/// comparison operator (`==`, `!=`, `<`, `>`, `<=`, `>=`), or it is a top-level argument of `assert_eq!` / `assert_ne!` (wrapped at most
/// in `Some(`, `Ok(`, `Err(` or a tuple). `assert!(rx.recv_timeout(Duration::from_millis(300)).is_ok())` is a call's argument: not compared.
fn compared(masked: &str, asserts: &[Assert], pos: usize) -> bool {
    let b = masked.as_bytes();
    let mut k = pos;
    while k > 0 && b[k - 1].is_ascii_whitespace() {
        k -= 1;
    }
    let before = |n: usize| if k >= n { &b[k - n..k] } else { &b[0..0] };
    if before(2) == b"==" || before(2) == b"!=" || before(2) == b"<=" || before(2) == b">=" {
        return true;
    }
    if k > 0 && (b[k - 1] == b'<' || b[k - 1] == b'>') && !(k > 1 && (b[k - 2] == b'-' || b[k - 2] == b'=')) {
        return true;
    }
    // The innermost `assert_eq!` / `assert_ne!` around the value.
    let Some(&(start, _, _)) = asserts
        .iter()
        .filter(|&&(a, e, eq)| eq && pos >= a && pos < e)
        .max_by_key(|&&(a, _, _)| a)
    else {
        return false;
    };
    let mut stack: Vec<usize> = Vec::new();
    for (i, &c) in b.iter().enumerate().take(pos).skip(start) {
        match c {
            b'(' | b'[' | b'{' => stack.push(i),
            b')' | b']' | b'}' => {
                stack.pop();
            }
            _ => {}
        }
    }
    stack.iter().all(|&open| {
        if b[open] != b'(' {
            return false;
        }
        let mut j = open;
        while j > start && b[j - 1].is_ascii_whitespace() {
            j -= 1;
        }
        if j == start || b[j - 1] == b',' || b[j - 1] == b'(' {
            return true; // a tuple or a group
        }
        let word_end = j;
        while j > start && (b[j - 1].is_ascii_alphanumeric() || b[j - 1] == b'_') {
            j -= 1;
        }
        matches!(&masked[j..word_end], "Some" | "Ok" | "Err")
    })
}

fn within(regions: &[(usize, usize)], at: usize) -> bool {
    regions.iter().any(|&(a, b)| at >= a && at < b)
}

/// The line spans (0-based, inclusive) of the outermost `fn` items of the masked text, by brace matching. A signature that ends in `;` has none.
fn fn_spans(m: &[&str]) -> Vec<(usize, usize)> {
    let mut out = Vec::new();
    let mut i = 0;
    while i < m.len() {
        if !FN_ITEM.is_match(m[i]) {
            i += 1;
            continue;
        }
        // The body opens at the first `{` after the signature; a `;` first means a declaration with no body.
        let (mut depth, mut opened, mut end) = (0usize, false, None);
        'scan: for (j, line) in m.iter().enumerate().skip(i) {
            for c in line.chars() {
                match c {
                    '{' => {
                        depth += 1;
                        opened = true;
                    }
                    '}' if opened => {
                        depth = depth.saturating_sub(1);
                        if depth == 0 {
                            end = Some(j);
                            break 'scan;
                        }
                    }
                    ';' if !opened => break 'scan,
                    _ => {}
                }
            }
        }
        match end {
            Some(e) => {
                out.push((i, e));
                i = e + 1;
            }
            None => i += 1,
        }
    }
    out
}

/// Whether `name` at byte `at` of `body` is a call: a whole word followed by `(`.
fn calls_at(body: &str, at: usize, name: &str) -> bool {
    let before = body[..at].chars().next_back();
    let rest = &body[at + name.len()..];
    !before.is_some_and(|c| c.is_alphanumeric() || c == '_') && rest.trim_start().starts_with('(')
}

/// A fake-clock word: a method (`.advance(`) is found as text, a type by whole word (`Clock` is not `SystemClock`).
fn has_fake(text: &str, word: &str) -> bool {
    if word.chars().all(|c| c.is_alphanumeric() || c == '_') {
        has_word(text, word)
    } else {
        text.contains(word)
    }
}

/// The 1-based lines of test code in `text` that let a real clock decide, with the rule. `test_file`: the whole file is test code.
pub fn scan(text: &str, test_file: bool, settings: &Settings) -> Vec<(usize, Rule)> {
    let masked = mask(text);
    let production = production_lines(text);
    let m: Vec<&str> = masked.split('\n').collect();
    let raw: Vec<&str> = text.split('\n').collect();
    let n = m.len().min(raw.len());
    let (fake, real) = (settings.fake(), settings.real());
    let hang = &settings.hang_guard;
    let test_line = |i: usize| test_file || (!m[i].trim().is_empty() && production[i].trim().is_empty());
    let (printing, asserting) = macro_regions(&masked);
    let mut starts = Vec::with_capacity(n);
    let depth = depths(&m);
    let mut at = 0;
    for l in &m {
        starts.push(at);
        at += l.len() + 1;
    }
    let marked = |i: usize| covered(&raw, &m, &depth, i, &MARKER);
    // The names a literal Duration is bound to in test code of this file.
    let mut names: Vec<(String, usize)> = Vec::new();
    let mut out = Vec::new();
    for (i, line) in m.iter().enumerate().take(n) {
        if test_line(i)
            && !marked(i)
            && let Some(c) = BINDING.captures(line)
        {
            if hang.iter().any(|h| c[1].contains(h.as_str())) {
                out.push((i + 1, Rule::R6));
            } else {
                names.push((c[1].to_string(), i));
            }
        }
    }
    let spans = fn_spans(&m[..n]);
    let bodies: Vec<String> = spans.iter().map(|&(a, b)| m[a..=b].join("\n")).collect();
    let names_of: Vec<Option<String>> = spans
        .iter()
        .map(|&(a, _)| FN_NAME.captures(m[a]).map(|c| c[1].to_string()))
        .collect();
    let calls = |k: usize, j: usize| {
        names_of[j]
            .as_deref()
            .is_some_and(|nm| bodies[k].match_indices(nm).any(|(at, _)| calls_at(&bodies[k], at, nm)))
    };
    let exempt: Vec<bool> = spans
        .iter()
        .enumerate()
        .map(|(k, &(start, _))| {
            let body = &bodies[k];
            let real_clock = ["Instant::now", "SystemTime::now", "SystemClock", "thread::sleep"]
                .iter()
                .any(|w| body.contains(w));
            !test_line(start) || fn_marked(&raw, start, &MARKER) || (fake.iter().any(|f| has_fake(body, f)) && !real_clock)
        })
        .collect();
    let mut active: Vec<bool> = if test_file {
        // An integration-test file: every function is read.
        exempt.iter().map(|e| !e).collect()
    } else {
        // A source file's test items: a function that touches the real world, by a word of its own or by calling a function of this
        // file that does (a helper that starts a server), repeated until nothing is added.
        let mut touches: Vec<bool> = bodies.iter().map(|b| real.iter().any(|w| b.contains(w.as_str()))).collect();
        loop {
            let mut changed = false;
            for k in 0..spans.len() {
                if !touches[k] && (0..spans.len()).any(|j| touches[j] && j != k && calls(k, j)) {
                    touches[k] = true;
                    changed = true;
                }
            }
            if !changed {
                break;
            }
        }
        (0..spans.len()).map(|k| touches[k] && !exempt[k]).collect()
    };
    // What a read function calls is read too: a limits helper (`fn quick() -> Limits`) hands its literals to the real world.
    loop {
        let mut changed = false;
        for k in 0..spans.len() {
            if !active[k] {
                continue;
            }
            for j in 0..spans.len() {
                if !active[j] && !exempt[j] && j != k && calls(k, j) {
                    active[j] = true;
                    changed = true;
                }
            }
        }
        if !changed {
            break;
        }
    }
    for (k, &(start, end)) in spans.iter().enumerate() {
        if !active[k] {
            continue;
        }
        for i in start..=end {
            if !test_line(i) || m[i].trim().is_empty() || marked(i) {
                continue;
            }
            let l = m[i];
            if hang.iter().any(|h| l.contains(h.as_str())) || fake.iter().any(|f| has_fake(l, f)) {
                continue;
            }
            let first = starts[i] + (l.len() - l.trim_start().len());
            let in_print = within(&printing, first);
            let outside = |pat: &str, regions: &[(usize, usize)]| l.match_indices(pat).any(|(p, _)| !within(regions, starts[i] + p));
            if l.contains("thread::sleep(") {
                out.push((i + 1, Rule::R4));
            } else if l.contains("let _ =") && ["wait_timeout", "recv_timeout", "_within("].iter().any(|w| l.contains(w)) {
                out.push((i + 1, Rule::R5));
            } else if [".elapsed()", "duration_since", "Instant::now() -"]
                .iter()
                .any(|p| outside(p, &printing))
            {
                out.push((i + 1, Rule::R3));
            } else if BINDING.captures(l).is_none() {
                let clean = l
                    .replace("Duration::ZERO", "Duration::ZER0")
                    .replace("Duration::MAX", "Duration::MA_");
                let literal = LITERAL
                    .find_iter(&clean)
                    .any(|f| !compared(&masked, &asserting, starts[i] + f.start()));
                let through_name = names.iter().any(|(nm, at)| {
                    *at != i
                        && l.match_indices(nm.as_str())
                            .any(|(p, _)| word_at(l, p, nm) && !compared(&masked, &asserting, starts[i] + p))
                });
                if literal || through_name {
                    out.push((i + 1, Rule::R1));
                } else if !in_print && !in_assert(&asserting, first) && DURATION_STRING.is_match(raw[i]) {
                    out.push((i + 1, Rule::R2));
                }
            }
        }
    }
    out.sort_unstable_by_key(|(l, _)| *l);
    out.dedup();
    out
}

fn read(rel: &str) -> bool {
    rel.ends_with(".rs") && !rel.split('/').any(|s| s == "target" || s == "node_modules")
}

/// The files of this run that a build for users holds and whose name says test.
fn misnamed(ctx: &Ctx) -> Vec<Finding> {
    let asked = ctx.files();
    let named: Vec<&String> = asked
        .iter()
        .filter(|f| read(f) && is_test_file(f) && !built::in_tests_folder(f))
        .collect();
    if named.is_empty() {
        return Vec::new();
    }
    // How a file is built stands in the others, so all of them are read, also for one file.
    let mut unread = Vec::new();
    let mut texts = Vec::new();
    for f in ctx.tree_files().iter().filter(|f| read(f)) {
        match ctx.read(f) {
            Some(text) => texts.push((f.clone(), text)),
            None => unread.push(f.clone()),
        }
    }
    let texts: Vec<(&str, &str)> = texts.iter().map(|(f, t)| (f.as_str(), t.as_str())).collect();
    let for_tests = built::only_in_a_test_build(&texts);
    let unread = unread.into_iter().map(|f| {
        let message = "the file can't be read, so nobody knows which files it declares for tests only";
        Finding::error("C201", RULE, &f, 1, message, "Repair the file.").with_outcome(super::outcome::Outcome::NotMeasured)
    });
    let shipped = named.into_iter().filter(|f| !for_tests.contains(*f)).map(|f| {
        let message = "this file is shipped, and its name says test: the checks that go by the name do not read it";
        Finding::error("C201", RULE, f, 1, message, NAME_FIX)
    });
    unread.chain(shipped).collect()
}

/// The check.
pub struct C201;

impl Check for C201 {
    fn id(&self) -> &'static str {
        "C201"
    }

    fn rule(&self) -> u32 {
        RULE
    }

    fn title(&self) -> &'static str {
        "no real clock decides a Rust test's verdict: no literal limit, real sleep, elapsed compare or discarded wait; shipped code says why a wait ends after a time"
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

    fn control(&self) -> Control {
        // The probe's shapes (the sccache probe tests, 2026-12-21): each must be seen; the same with a hang guard or a marker must not.
        let bad = "#[test]\nfn t() {\n    let l = Limits { probe: Duration::from_millis(300), ..quick() };\n    std::thread::sleep(std::time::Duration::from_secs(1));\n    let _ = rx.recv_timeout(w);\n    assert!(t.elapsed() < w);\n}\n";
        let good = "#[test]\nfn t() {\n    let l = Limits { probe: HANG_GUARD, ..quick() };\n    // clock: expires — a peer that never answers\n    let m = Limits { probe: Duration::from_millis(50), ..quick() };\n    clock.advance(Duration::from_secs(5));\n}\n";
        Control {
            files: vec![
                (
                    "conformance/c201.toml",
                    "hang_guard = [\"HANG_GUARD\"]\nproduct_areas = [\"crates/a/\"]\n",
                ),
                ("crates/a/src/wait.rs", "fn w() {\n    rx.recv_timeout(LIMIT);\n}\n"),
                // Shipped, whatever its name says, beside one that only tests have.
                ("crates/a/src/lib.rs", "pub mod setup_tests;\n#[cfg(test)]\nmod kind;\n"),
                ("crates/a/src/setup_tests.rs", "fn w() {\n    rx.recv_timeout(LIMIT);\n}\n"),
                ("crates/a/src/kind.rs", "fn w() {\n    rx.recv_timeout(LIMIT);\n}\n"),
                ("crates/a/tests/it/bad.rs", bad),
                ("crates/b/tests/it/good.rs", good),
            ],
            expect: vec![
                ("crates/a/src/setup_tests.rs", 1),
                ("crates/a/src/setup_tests.rs", 2),
                ("crates/a/src/wait.rs", 2),
                ("crates/a/tests/it/bad.rs", 3),
                ("crates/a/tests/it/bad.rs", 4),
                ("crates/a/tests/it/bad.rs", 5),
                ("crates/a/tests/it/bad.rs", 6),
            ],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let settings = match ctx.read(CONFIG).map(|t| Settings::parse(&t)) {
            // Not there. One that can't be read is an error of the run (`Tree::read`).
            None => Settings::default(),
            Some(Ok(s)) => s,
            Some(Err(why)) => {
                // A broken config reads nothing and says so: never a silent pass (ER-33).
                return CheckOutput {
                    findings: vec![Finding::error(
                        "C201",
                        RULE,
                        CONFIG,
                        1,
                        why,
                        "Fix the file: `areas`, `hang_guard` and `fake_clock` are lists of strings.",
                    )],
                    probes: 0,
                    completed: true,
                    precondition: Precondition {
                        met: true,
                        detail: "config unreadable".into(),
                    },
                };
            }
        };
        let mut findings = Vec::new();
        let mut probes = 0;
        let product = |f: &str| settings.product_areas.iter().any(|a| f.starts_with(a.as_str()));
        let files = ctx.files();
        let read = files.iter().filter(|f| read(f) && (settings.in_scope(f) || product(f)));
        let texts: Vec<(&str, std::rc::Rc<String>)> = read.filter_map(|f| Some((f.as_str(), ctx.read(f)?))).collect();
        let texts: Vec<(&str, &str)> = texts.iter().map(|(f, t)| (*f, t.as_str())).collect();
        let for_tests = built::only_in_a_test_build(&texts);
        let test_file = |f: &str| built::in_tests_folder(f) || for_tests.contains(f);
        for (f, text) in texts.iter().filter(|(f, _)| settings.in_scope(f)) {
            probes += 1;
            for (line, rule) in scan(text, test_file(f), &settings) {
                let what = match rule {
                    Rule::R2 => "a duration string is given to a program",
                    Rule::R1 => "a fixed Duration literal reaches a call, field or builder of a test",
                    Rule::R3 => "elapsed time decides a test's verdict",
                    Rule::R4 => "a real sleep in a test",
                    Rule::R5 => "a wait result is thrown away",
                    Rule::R6 => "a hang bound of the test's own has the name of the shared one",
                };
                findings.push(Finding::error(
                    "C201",
                    RULE,
                    f,
                    line,
                    format!("{what}: a busy machine turns it red"),
                    settings.fix.as_deref().unwrap_or(FIX),
                ));
            }
        }
        let (mut shipped, mut in_tests, mut cfg_test) = (0, 0, 0);
        for (f, text) in texts.iter().filter(|(f, _)| product(f)) {
            if built::in_tests_folder(f) {
                in_tests += 1;
                continue;
            }
            if for_tests.contains(*f) {
                cfg_test += 1;
                continue;
            }
            shipped += 1;
            probes += 1;
            findings.extend(product::scan(text).into_iter().map(|line| {
                Finding::error(
                    "C201",
                    RULE,
                    f,
                    line,
                    "a wait ends here after a time: on a slow machine that turns slow into failed",
                    PRODUCT_FIX,
                )
            }));
        }
        findings.extend(misnamed(ctx));
        CheckOutput {
            findings,
            probes,
            completed: true,
            precondition: Precondition {
                met: probes > 0 || ctx.is_in_memory(),
                detail: format!(
                    "{probes} Rust files read, {shipped} of them for the ends of waits in shipped code; there {in_tests} were left out because they lie in a tests folder, {cfg_test} because only a test build has them (`#[cfg(test)]`)"
                ),
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn settings() -> Settings {
        Settings {
            hang_guard: vec!["HANG_GUARD".into()],
            ..Settings::default()
        }
    }

    /// An integration-test file: every function is read.
    fn hits(text: &str) -> Vec<(usize, Rule)> {
        scan(text, true, &settings())
    }

    /// The `#[cfg(test)]` items of a source file: a function is read when it touches the real world.
    fn unit_hits(text: &str) -> Vec<(usize, Rule)> {
        scan(text, false, &settings())
    }

    #[test]
    fn every_function_of_an_integration_test_file_is_read() {
        let t = "fn t() {\n    let l = Limits { probe: Duration::from_millis(300) };\n    run(Duration::from_secs(5));\n    const W: Duration = Duration::from_secs(2);\n    run(W);\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R1), (3, Rule::R1), (5, Rule::R1)]);
    }

    #[test]
    fn a_pure_judge_in_a_unit_test_item_needs_no_marker() {
        let t = "#[cfg(test)]\nmod tests {\n    fn t() {\n        let s = backoff(3, Duration::from_secs(1));\n        run(Duration::from_millis(5));\n    }\n    fn u() {\n        let s = TcpStream::connect(a);\n        run(Duration::from_millis(5));\n    }\n}\n";
        assert_eq!(unit_hits(t), vec![(9, Rule::R1)]);
    }

    #[test]
    fn assertions_zero_hang_guard_fake_clocks_and_markers_are_not_findings() {
        let t = "fn t() {\n    assert_eq!(d, Duration::from_secs(1));\n    assert!(\n        matches!(s, Retrying { after } if after == Duration::from_secs(2)),\n    );\n    run(Duration::ZERO);\n    run(HANG_GUARD);\n    clock.advance(Duration::from_secs(9));\n    // clock: expires — the peer is silent\n    run(Duration::from_millis(50));\n    run(Duration::from_secs(3)); // clock: data — a size\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn a_marker_covers_the_comment_block_above_its_line() {
        let t = "fn t() {\n    // clock: expires — the peer never answers\n    // (a second line of the reason)\n    run(Duration::from_millis(50));\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
        let gap = "fn t() {\n    // clock: expires — the peer never answers\n    let x = 1;\n    run(Duration::from_millis(50));\n}\n";
        assert_eq!(hits(gap), vec![(4, Rule::R1)]);
    }

    #[test]
    fn a_call_argument_inside_an_assertion_is_read_but_a_compared_value_is_not() {
        let t = "fn t() {\n    assert!(rx.recv_timeout(Duration::from_millis(300)).is_ok());\n    assert_eq!(l.accept(Duration::from_millis(1)).err().map(|e| e.kind()), Some(TimedOut));\n    assert_eq!(d, Duration::from_secs(1));\n    assert_eq!(d, Some(Duration::from_secs(1)));\n    assert_ne!((a, Duration::from_secs(2)), x);\n    assert!(t < Duration::from_secs(1));\n    assert!(matches!(s, S { after } if after >= Duration::from_secs(2)));\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R1), (3, Rule::R1)]);
        let named = "fn t() {\n    const W: Duration = Duration::from_secs(2);\n    assert!(rx.recv_timeout(W).is_ok());\n    assert_eq!(d, W);\n}\n";
        assert_eq!(hits(named), vec![(3, Rule::R1)]);
    }

    #[test]
    fn a_marker_covers_the_whole_statement_below_it() {
        let t = "fn t() {\n    // clock: expires — the peer never answers\n    let r = client\n        .call(\n            a,\n            Duration::from_millis(5),\n        );\n    run(Duration::from_millis(5));\n}\n";
        assert_eq!(hits(t), vec![(8, Rule::R1)]);
    }

    #[test]
    fn a_marker_above_a_block_does_not_cover_what_is_inside_it() {
        let scope = "fn t() {\n    // clock: expires — the peer never answers\n    std::thread::scope(|s| {\n        a.call(b, Duration::from_millis(300));\n        rx.recv_timeout(Duration::from_millis(500));\n    });\n}\n";
        assert_eq!(hits(scope), vec![(4, Rule::R1), (5, Rule::R1)]);
        let cond = "fn t() {\n    // clock: expires — the peer never answers\n    if big {\n        l.accept(Duration::from_millis(300));\n    }\n}\n";
        assert_eq!(hits(cond), vec![(4, Rule::R1)]);
        let literal = "fn t() {\n    // clock: expires — the peer never answers\n    let l = Limits {\n        probe: Duration::from_millis(5),\n    };\n}\n";
        assert!(
            hits(literal).is_empty(),
            "a struct literal is part of its statement: {:?}",
            hits(literal)
        );
        let inner = "fn t() {\n    std::thread::scope(|s| {\n        // clock: expires — the peer never answers\n        a.call(b, Duration::from_millis(300));\n    });\n}\n";
        assert!(hits(inner).is_empty(), "{:?}", hits(inner));
    }

    /// Where a brace stands is counted in bytes, by who finds it and by who looks at what is before it. The name is as long as `Limits {`: counted
    /// in letters, the look would end in front of the type.
    #[test]
    fn a_marker_covers_the_same_behind_letters_of_two_bytes() {
        let block = "fn t() {\n    // clock: expires — the peer never answers\n    let r = f(|| {\n        if éé {\n            l.accept(Duration::from_millis(300));\n        }\n    });\n}\n";
        assert_eq!(hits(block), vec![(5, Rule::R1)], "inside a block");
        let literal = "fn t() {\n    // clock: expires — the peer never answers\n    let éééééééé = Limits {\n        probe: Duration::from_millis(5),\n    };\n}\n";
        assert!(
            hits(literal).is_empty(),
            "a struct literal is part of its statement: {:?}",
            hits(literal)
        );
        let deeper = "fn t() {\n    // clock: expires — the peer never answers\n    let éééééééé = Limits {\n        probe: Some(\n            Duration::from_millis(5),\n        ),\n    };\n}\n";
        assert!(hits(deeper).is_empty(), "{:?}", hits(deeper));
    }

    #[test]
    fn a_marker_needs_its_reason() {
        for bare in [
            "// clock: expires",
            "// clock: expires —",
            "// clock: data - a size",
            "// clock: absence",
        ] {
            let t = format!("fn t() {{\n    {bare}\n    run(Duration::from_millis(50));\n}}\n");
            assert_eq!(hits(&t), vec![(3, Rule::R1)], "{bare}");
        }
        let t = "fn t() {\n    // clock: absence — the child must not run on\n    std::thread::sleep(w);\n}\n";
        assert!(hits(t).is_empty());
    }

    #[test]
    fn a_function_on_a_clock_port_has_no_wall_clock_but_a_real_clock_beside_it_does() {
        let port = "fn t() {\n    let c = ManualClock::new();\n    let h = std::thread::spawn(move || run(Duration::from_secs(30)));\n}\n";
        assert!(hits(port).is_empty(), "{:?}", hits(port));
        let both = "fn t() {\n    let c = ManualClock::new();\n    let t = Instant::now();\n    run(Duration::from_secs(30));\n}\n";
        assert_eq!(hits(both), vec![(4, Rule::R1)]);
        let system = "fn t() {\n    let c = SystemClock;\n    run(Duration::from_secs(30));\n}\n";
        assert_eq!(hits(system), vec![(3, Rule::R1)], "SystemClock is not the word Clock");
    }

    #[test]
    fn a_marker_above_the_function_covers_all_of_it() {
        let t = "// clock: expires — the peer never answers\n#[test]\nfn t() {\n    let s = TcpStream::connect(a);\n    run(Duration::from_millis(5));\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
    }

    #[test]
    fn in_a_unit_test_item_a_helper_that_touches_the_real_world_counts_and_a_limits_helper_is_read() {
        let t = "#[cfg(test)]\nmod tests {\n    fn serve() { let l = TcpListener::bind(a); }\n    fn t() {\n        serve();\n        run(Duration::from_secs(3));\n    }\n    fn quick() -> Limits {\n        Limits { probe: Duration::from_millis(1500) }\n    }\n    fn u() {\n        let s = TcpStream::connect(a);\n        run(quick());\n    }\n    fn pure() {\n        run(Duration::from_secs(3));\n    }\n}\n";
        assert_eq!(unit_hits(t), vec![(6, Rule::R1), (9, Rule::R1)]);
    }

    #[test]
    fn a_sleep_an_elapsed_compare_a_discarded_wait_and_a_duration_string_are_r4_r3_r5_r2() {
        let t = "fn t() {\n    thread::sleep(w);\n    assert!(t.elapsed() < w);\n    let _ = cv.wait_timeout(g, w);\n    cmd.arg(\"60s\");\n}\n";
        assert_eq!(hits(t), vec![(2, Rule::R4), (3, Rule::R3), (4, Rule::R5), (5, Rule::R2)]);
    }

    /// Nine tests had a `HANG_GUARD` of 30 to 60 seconds, and the check let every line with it through.
    #[test]
    fn a_hang_guard_of_the_tests_own_is_no_hang_guard() {
        let t = "const HANG_GUARD: Duration = Duration::from_secs(30);\nfn t() {\n    run(HANG_GUARD);\n}\n";
        assert_eq!(hits(t), vec![(1, Rule::R6)]);
        let longer = "const CHILD_HANG_GUARD: std::time::Duration = std::time::Duration::from_secs(45);\n";
        assert_eq!(hits(longer), vec![(1, Rule::R6)]);
        let unit = "#[cfg(test)]\nmod tests {\n    const HANG_GUARD: Duration = Duration::from_secs(60);\n}\n";
        assert_eq!(unit_hits(unit), vec![(3, Rule::R6)]);
        let shared = "use paddock_testkit::HANG_GUARD;\nconst BOUND: Duration = HANG_GUARD;\nfn t() {\n    run(HANG_GUARD);\n}\n";
        assert!(hits(shared).is_empty());
        let shipped = "pub const HANG_GUARD: Duration = Duration::from_secs(300);\n";
        assert!(unit_hits(shipped).is_empty(), "where it is made");
    }

    #[test]
    fn elapsed_time_in_a_print_or_a_failure_message_is_not_a_verdict() {
        let t = "fn t() {\n    eprintln!(\n        \"{:?}\",\n        t.elapsed()\n    );\n    assert!(\n        ok,\n        \"took {:?}\",\n        t.elapsed()\n    );\n    assert_eq!(a, b, \"{:?}\", t.elapsed());\n    panic!(\"{}\", t.elapsed());\n}\n";
        assert!(hits(t).is_empty(), "{:?}", hits(t));
        let cond = "fn t() {\n    assert!(t.elapsed() < w, \"{:?}\", t.elapsed());\n}\n";
        assert_eq!(hits(cond), vec![(2, Rule::R3)]);
    }

    #[test]
    fn production_code_comments_and_strings_are_not_read() {
        let prod = "pub fn f() { run(Duration::from_secs(5)); }\n#[cfg(test)]\nmod tests {\n    fn t() {\n        let s = TcpStream::connect(a);\n        run(Duration::from_secs(5));\n    }\n}\n";
        assert_eq!(scan(prod, false, &settings()), vec![(6, Rule::R1)]);
        let c = "fn t() {\n    // run(Duration::from_secs(5));\n    let x = \"Duration::from_secs(5)\";\n}\n";
        assert!(hits(c).is_empty());
    }

    #[test]
    fn the_config_holds_the_areas_the_words_and_the_advice() {
        let s = Settings::parse("areas = [\"crates/a/\"]\nhang_guard = [\"BOUND\"]\nreal_world_also = [\"Rig::up\"]\nfix = \"use BOUND\"")
            .unwrap();
        assert!(s.in_scope("crates/a/x.rs") && !s.in_scope("crates/b/x.rs"));
        assert_eq!(s.fix.as_deref(), Some("use BOUND"));
        assert!(scan("fn t() {\n    run(BOUND);\n}\n", true, &s).is_empty());
        assert_eq!(
            scan(
                "#[cfg(test)]\nmod t {\n    fn t() {\n        Rig::up();\n        run(Duration::from_secs(1));\n    }\n}\n",
                false,
                &s
            ),
            vec![(5, Rule::R1)]
        );
        assert!(Settings::parse("areaz = []").is_err() && Settings::parse("areas = 3").is_err() && Settings::parse("fix = 3").is_err());
        assert!(Settings::default().hang_guard.is_empty(), "no word of one repository is built in");
    }
}
