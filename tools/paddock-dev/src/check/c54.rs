//! C54: work a person waits for never runs at an OS's starvable background level (rule 52). At those levels a thread gets the CPU or the
//! disk only after all other work, for as long as there is any, so a caller that waits for it (a report on its analysis pool, an import on
//! a lock the indexer holds) waits as long as the machine is busy: `debrief report` timed out on the shared CI Mac (Debrief ADR 0052;
//! family ADR 0020's classes, amended 2026-10-30). Lowered work uses the gentle level: `QOS_CLASS_UTILITY` on macOS, nice 10 on Linux,
//! `THREAD_PRIORITY_BELOW_NORMAL` on Windows.
//!
//! Flagged, outside comments and tests (`#[cfg(test)]` modules, files under `tests/`):
//! - in Rust code, the identifiers of [`STARVABLE`], the thread-priority crate's idle levels, and the raw numbers of the starvable levels
//!   (in `creation_flags(..)`, `PROCESS_CREATION_FLAGS(..)`, `THREAD_PRIORITY(..)` and `ioprio_set(..)`, directly or through a `const`, and
//!   `3 << 13`), except in a match arm that only reads a level (`X =>`);
//! - commands, by the program's basename, with flags from their own argument list: `taskpolicy -b`, `-c background`, `-c maintenance`,
//!   `-d throttle`; `ionice -c3` (or `idle`); `chrt --idle`/`-i`; in Rust strings, launchd `ProgramArguments` and systemd `Exec*=` lines;
//! - service settings in plists, systemd units and the Rust that renders them: launchd `ProcessType` `Background`, `Adaptive` in a plist
//!   without XPC `MachServices`, `LowPriorityIO` or `LowPriorityBackgroundIO` `true` (paired with its own key), systemd
//!   `IOSchedulingClass=idle` and `CPUSchedulingPolicy=idle`, and `paddock_service::ProcessType::Background`.
//!
//! Work nobody waits on carries `conformance: background-qos — <why nobody waits on it>` in a comment (`//`, `<!-- -->` or a `#` line) on the
//! same line, or on a comment-only line right above. A waiver in a string is no waiver; a waiver that waives nothing is a warning.
//!
//! Cost: linear in the file's size. Each character is lexed once; tags, tokens and lines are each visited a bounded number of times
//! (look-ahead is capped); every regular expression has bounded repetition or runs on one line. [`Stats::steps`] counts that work so a test
//! can check it grows linearly.
//!
//! Ported from the JavaScript host (`conformance/src/checks/C54-background-qos.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c54-*.json` and `tests/it/check_c54.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{DOT, has_reason, is_js_space, rx, slice_units, trim};
use super::record::Precondition;
use super::{Check, CheckOutput, Control, Ctx};
use regex::Regex;
use std::collections::{HashMap, HashSet};
use std::sync::LazyLock;

static WAIVER_MARK: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*background-qos\s*([—–-]+)"));
static BARE_WAIVER: LazyLock<Regex> = LazyLock::new(|| rx(r"conformance:\s*background-qos"));

/// The starvable levels, by identifier, with the OS and what the level does.
pub const STARVABLE: [(&str, &str); 13] = [
    (
        "QOS_CLASS_BACKGROUND",
        "macOS QoS BACKGROUND (efficiency cores only, after all other work, throttled I/O)",
    ),
    (
        "PRIO_DARWIN_BG",
        "macOS process background (taskpolicy -b: efficiency cores only, throttled I/O and GPU)",
    ),
    ("IOPOL_THROTTLE", "macOS throttled I/O policy (disk access after all other I/O)"),
    (
        "THREAD_MODE_BACKGROUND_BEGIN",
        "Windows thread background mode (lowest CPU, I/O and memory priority)",
    ),
    (
        "PROCESS_MODE_BACKGROUND_BEGIN",
        "Windows process background mode (lowest CPU, I/O and memory priority)",
    ),
    (
        "IDLE_PRIORITY_CLASS",
        "Windows idle priority class (runs only when nothing else does)",
    ),
    (
        "THREAD_PRIORITY_IDLE",
        "Windows idle thread priority (runs only when nothing else does)",
    ),
    (
        "ProcessPowerThrottling",
        "Windows EcoQoS for a process (efficiency cores, lowest clock)",
    ),
    (
        "ThreadPowerThrottling",
        "Windows EcoQoS for a thread (efficiency cores, lowest clock)",
    ),
    (
        "PROCESS_POWER_THROTTLING_EXECUTION_SPEED",
        "Windows EcoQoS (efficiency cores, lowest clock)",
    ),
    (
        "THREAD_POWER_THROTTLING_EXECUTION_SPEED",
        "Windows EcoQoS (efficiency cores, lowest clock)",
    ),
    ("SCHED_IDLE", "Linux SCHED_IDLE (runs only when nothing else does)"),
    (
        "IOPRIO_CLASS_IDLE",
        "Linux idle I/O class (disk access only when nothing else uses it)",
    ),
];

fn starvable(name: &str) -> Option<&'static str> {
    STARVABLE.iter().find(|(k, _)| *k == name).map(|(_, v)| *v)
}

#[rustfmt::skip]
const OTHER: [(&str, &str); 16] = [
    (
        "taskpolicy -b", // conformance: background-qos — a name this check reports, never started
        "macOS taskpolicy -b (the process in background: efficiency cores only, throttled I/O and GPU)", // conformance: background-qos — a name this check reports, never started
    ),
    (
        "taskpolicy -c background", // conformance: background-qos — a name this check reports, never started
        "macOS taskpolicy -c background (QoS BACKGROUND for the process)", // conformance: background-qos — a name this check reports, never started
    ),
    (
        "taskpolicy -c maintenance", // conformance: background-qos — a name this check reports, never started
        "macOS taskpolicy -c maintenance (QoS MAINTENANCE: at the background level)", // conformance: background-qos — a name this check reports, never started
    ),
    (
        "taskpolicy -d throttle", // conformance: background-qos — a name this check reports, never started
        "macOS taskpolicy -d throttle (disk I/O after all other I/O)", // conformance: background-qos — a name this check reports, never started
    ),
    ("ionice -c3", "Linux ionice idle class (disk access only when nothing else uses it)"), // conformance: background-qos — a name this check reports, never started
    ("chrt --idle", "Linux chrt SCHED_IDLE (runs only when nothing else does)"), // conformance: background-qos — a name this check reports, never started
    (
        "thread-priority NormalThreadSchedulePolicy::Idle",
        "Linux SCHED_IDLE through the thread-priority crate",
    ),
    (
        "thread-priority WinAPIThreadPriority::Idle",
        "Windows idle thread priority through the thread-priority crate",
    ),
    (
        "thread-priority WinAPIThreadPriority::BackgroundModeBegin",
        "Windows thread background mode through the thread-priority crate",
    ),
    (
        "launchd ProcessType Background",
        "launchd throttles the whole service like QoS BACKGROUND",
    ),
    (
        "launchd ProcessType Adaptive without XPC",
        "with no XPC request to raise it, an Adaptive service stays throttled like Background",
    ),
    ("launchd LowPriorityIO", "launchd throttles all of the service's disk I/O"),
    (
        "launchd LowPriorityBackgroundIO",
        "launchd throttles the service's disk I/O while it is in the background",
    ),
    (
        "systemd IOSchedulingClass=idle",
        "the service reads and writes the disk only when nothing else does",
    ),
    (
        "systemd CPUSchedulingPolicy=idle",
        "the service runs only when nothing else does (SCHED_IDLE)",
    ),
    (
        "paddock-service ProcessType::Background",
        "renders launchd ProcessType Background (and LowPriorityIO, idle I/O with low_priority)",
    ),
];

/// What a finding's name means.
pub fn describe(name: &str) -> String {
    if let Some(d) = starvable(name) {
        return d.to_string();
    }
    if let Some((_, d)) = OTHER.iter().find(|(k, _)| *k == name) {
        return d.to_string();
    }
    name.split(' ')
        .next()
        .and_then(starvable)
        .map_or_else(|| name.to_string(), str::to_string)
}

/// What the scans count: every character lexed, every tag, token and line visited.
#[derive(Debug, Default)]
pub struct Stats {
    /// The work done so far.
    pub steps: usize,
}

struct Pattern {
    re: LazyLock<Regex>,
    name: &'static str,
}

static PATHS: [Pattern; 3] = [
    Pattern {
        re: LazyLock::new(|| rx(r"\bNormalThreadSchedulePolicy\s{0,4}::\s{0,4}Idle\b")),
        name: "thread-priority NormalThreadSchedulePolicy::Idle",
    },
    Pattern {
        re: LazyLock::new(|| rx(r"\bWinAPIThreadPriority\s{0,4}::\s{0,4}Idle\b")),
        name: "thread-priority WinAPIThreadPriority::Idle",
    },
    Pattern {
        re: LazyLock::new(|| rx(r"\bWinAPIThreadPriority\s{0,4}::\s{0,4}BackgroundModeBegin\b")),
        name: "thread-priority WinAPIThreadPriority::BackgroundModeBegin",
    },
];

// ---- reading a file into code, strings and comments, line by line -------------------------------------------------------

/// A string literal's contents: the line it starts on, the count of `;`, `{` and `}` before it, and its text as written.
#[derive(Debug)]
struct Lit {
    line: usize,
    stmt: usize,
    text: String,
}

/// A source as code (strings and comments blanked) and comments by 0-based line, with its string literals.
#[derive(Debug, Default)]
struct Lexed {
    code: Vec<String>,
    comments: Vec<String>,
    literals: Vec<Lit>,
}

fn is_word(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// `n` blanks for a character: one per UTF-16 unit, as the JavaScript host counted.
fn blank(c: char) -> String {
    " ".repeat(c.len_utf16())
}

struct RustLexer<'a> {
    t: Vec<char>,
    i: usize,
    line: usize,
    stmt: usize,
    out: Lexed,
    stats: &'a mut Stats,
}

impl RustLexer<'_> {
    fn comment_char(&mut self, ch: char) {
        self.stats.steps += 1;
        if ch == '\n' {
            self.line += 1;
        } else {
            self.out.comments[self.line].push(ch);
            self.out.code[self.line].push_str(&blank(ch));
        }
    }

    fn starts_with(&self, s: &str, at: usize) -> bool {
        s.chars().enumerate().all(|(k, c)| self.t.get(at + k) == Some(&c))
    }

    /// A string literal's body from `i` up to `close`; escapes are skipped only in a normal string.
    fn literal(&mut self, close: &str, escapes: bool) {
        let start = self.line;
        let mut s = String::new();
        while self.i < self.t.len() && !self.starts_with(close, self.i) {
            let step = if escapes && self.t[self.i] == '\\' { 2 } else { 1 };
            for k in 0..step {
                let Some(&ch) = self.t.get(self.i + k) else { break };
                self.stats.steps += 1;
                s.push(ch);
                if ch == '\n' {
                    self.line += 1;
                } else {
                    self.out.code[self.line].push_str(&blank(ch));
                }
            }
            self.i += step;
        }
        self.out.literals.push(Lit {
            line: start,
            stmt: self.stmt,
            text: s,
        });
        self.out.code[self.line].push_str(close);
        self.i += close.chars().count();
    }

    /// `b?r#*"` at `i` (within eight units): its length and its hashes.
    fn raw_open(&self) -> Option<(usize, usize)> {
        let mut p = self.i;
        if self.t.get(p) == Some(&'b') {
            p += 1;
        }
        if self.t.get(p) != Some(&'r') {
            return None;
        }
        p += 1;
        let mut hashes = 0;
        while self.t.get(p) == Some(&'#') {
            hashes += 1;
            p += 1;
        }
        (self.t.get(p) == Some(&'"') && p + 1 - self.i <= 8).then_some((p + 1 - self.i, hashes))
    }

    /// The length of a char literal at `i` (`'x'`, `'\n'`, `'\u{..}'`), or `None`.
    fn char_literal(&self) -> Option<usize> {
        let at = |k: usize| self.t.get(self.i + k).copied();
        if at(1) == Some('\\') {
            if at(2) == Some('u') && at(3) == Some('{') {
                let mut k = 4;
                while at(k).is_some_and(|c| c.is_ascii_hexdigit()) {
                    k += 1;
                }
                if k > 4 && at(k) == Some('}') && at(k + 1) == Some('\'') && k + 2 <= 12 {
                    return Some(k + 2);
                }
            }
            if at(2).is_some_and(|c| !matches!(c, '\n' | '\r' | '\u{2028}' | '\u{2029}') && c.len_utf16() == 1) && at(3) == Some('\'') {
                return Some(4);
            }
            return None;
        }
        let c = at(1)?;
        (!matches!(c, '\'' | '\n') && c.len_utf16() == 1 && at(2) == Some('\'')).then_some(3)
    }
}

/// A Rust source as code (strings and comments blanked), comments and string literals, all 0-based lines. Knows nested block comments, raw
/// and byte strings, char literals and lifetimes.
fn lex_rust(text: &str, stats: &mut Stats) -> Lexed {
    let n = text.split('\n').count();
    let mut lx = RustLexer {
        t: text.chars().collect(),
        i: 0,
        line: 0,
        stmt: 0,
        out: Lexed {
            code: vec![String::new(); n],
            comments: vec![String::new(); n],
            literals: Vec::new(),
        },
        stats,
    };
    while lx.i < lx.t.len() {
        lx.stats.steps += 1;
        let c = lx.t[lx.i];
        let prev = if lx.i == 0 { ' ' } else { lx.t[lx.i - 1] };
        let next = lx.t.get(lx.i + 1).copied();
        if c == '/' && next == Some('/') {
            while lx.i < lx.t.len() && lx.t[lx.i] != '\n' {
                lx.comment_char(lx.t[lx.i]);
                lx.i += 1;
            }
        } else if c == '/' && next == Some('*') {
            let mut depth = 0;
            while lx.i < lx.t.len() {
                if lx.starts_with("/*", lx.i) {
                    depth += 1;
                    lx.comment_char('/');
                    lx.comment_char('*');
                    lx.i += 2;
                } else if lx.starts_with("*/", lx.i) {
                    depth -= 1;
                    lx.comment_char('*');
                    lx.comment_char('/');
                    lx.i += 2;
                    if depth == 0 {
                        break;
                    }
                } else {
                    lx.comment_char(lx.t[lx.i]);
                    lx.i += 1;
                }
            }
        } else if !is_word(prev) && lx.raw_open().is_some() {
            let (len, hashes) = lx.raw_open().unwrap_or((0, 0));
            let open: String = lx.t[lx.i..lx.i + len].iter().collect();
            lx.out.code[lx.line].push_str(&open);
            lx.i += len;
            lx.literal(&format!("\"{}", "#".repeat(hashes)), false);
        } else if c == '"' || (c == 'b' && next == Some('"') && !is_word(prev)) {
            let open = if c == 'b' { "b\"" } else { "\"" };
            lx.out.code[lx.line].push_str(open);
            lx.i += open.len();
            lx.literal("\"", true);
        } else if c == '\'' {
            let len = lx.char_literal();
            match len {
                Some(len) => {
                    let inner: usize = lx.t[lx.i + 1..lx.i + len - 1].iter().map(|c| c.len_utf16()).sum();
                    lx.out.code[lx.line].push_str(&format!("'{}'", " ".repeat(inner)));
                    lx.i += len;
                }
                None => {
                    lx.out.code[lx.line].push('\'');
                    lx.i += 1;
                }
            }
        } else {
            if c == '\n' {
                lx.line += 1;
            } else {
                lx.out.code[lx.line].push(c);
            }
            if matches!(c, ';' | '{' | '}') {
                lx.stmt += 1;
            }
            lx.i += 1;
        }
    }
    lx.out
}

/// A plist as code and comments by line: `<!-- -->` is the comment.
fn lex_plist(text: &str, stats: &mut Stats) -> Lexed {
    let mut out = Lexed::default();
    let mut in_comment = false;
    for raw in text.split('\n') {
        let (mut c, mut k) = (String::new(), String::new());
        let mut rest = raw;
        while let Some(ch) = rest.chars().next() {
            stats.steps += 1;
            if !in_comment && rest.starts_with("<!--") {
                in_comment = true;
                rest = &rest[4..];
            } else if in_comment && rest.starts_with("-->") {
                in_comment = false;
                rest = &rest[3..];
            } else {
                if in_comment {
                    k.push(ch)
                } else {
                    c.push(ch)
                }
                rest = &rest[ch.len_utf8()..];
            }
        }
        out.code.push(c);
        out.comments.push(k);
    }
    out
}

/// A systemd unit as code and comments by line: a line starting with `#` or `;` is a comment (systemd has no trailing ones).
fn lex_unit(text: &str, stats: &mut Stats) -> Lexed {
    static COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"^\s*[#;]"));
    let mut out = Lexed::default();
    for raw in text.split('\n') {
        stats.steps += 1;
        let comment = COMMENT.is_match(raw);
        out.code.push(if comment { String::new() } else { raw.to_string() });
        out.comments.push(if comment { raw.to_string() } else { String::new() });
    }
    out
}

// ---- tests are not where levels are chosen ------------------------------------------------------------------------------

static TEST_FILE: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)tests/|(?:^|/)(?:tests|[\w-]+_tests?)\.rs$"));
static CFG_TEST_MOD: LazyLock<Regex> =
    LazyLock::new(|| rx(r"^\s*(?:#\[[^\]\n]{0,80}\]\s*)*(?:pub(?:\([^)\n]{0,20}\))?\s+)?mod\s+\w+\s*\{"));

/// The 0-based lines inside `#[cfg(test)] mod name { .. }`; each character is looked at once.
fn cfg_test_lines(code: &[String], stats: &mut Stats) -> HashSet<usize> {
    let joined: Vec<char> = code.join("\n").chars().collect();
    let mut out = HashSet::new();
    let (mut from, mut line, mut counted) = (0usize, 0usize, 0usize);
    let mut line_at = |offset: usize, line: &mut usize| {
        while counted < offset {
            if joined.get(counted) == Some(&'\n') {
                *line += 1;
            }
            counted += 1;
        }
        *line
    };
    let marker: Vec<char> = "#[cfg(test)]".chars().collect();
    while let Some(at) = (from..joined.len()).find(|&p| joined[p..].starts_with(&marker)) {
        from = at + 12;
        let window: String = joined[from..(from + 200).min(joined.len())].iter().collect();
        let Some(m) = CFG_TEST_MOD.find(&window) else {
            continue;
        };
        let mut i = from + m.as_str().chars().count();
        let mut depth = 1i64;
        while i < joined.len() && depth > 0 {
            stats.steps += 1;
            match joined[i] {
                '{' => depth += 1,
                '}' => depth -= 1,
                _ => {}
            }
            i += 1;
        }
        let first = line_at(at, &mut line);
        let last = line_at(i, &mut line);
        out.extend(first..=last);
        from = i;
    }
    out
}

// ---- the scans ----------------------------------------------------------------------------------------------------------

/// Whether the code after `end` on the line only reads a level in a match arm (`X =>`, `Some(X) =>`).
fn is_arm(l: &str, end: usize) -> bool {
    static ARM: LazyLock<Regex> = LazyLock::new(|| rx(r"^[\s)]{0,8}=>"));
    ARM.is_match(slice_units(l, end, 12))
}

/// The scan's sink: a finding at a 0-based line, once per line and name, and none in a test module.
struct Sink<'a> {
    tests: &'a HashSet<usize>,
    seen: HashSet<(usize, String)>,
    found: Vec<(usize, String)>,
}

impl Sink<'_> {
    fn push(&mut self, line: usize, name: &str) {
        if self.tests.contains(&line) || !self.seen.insert((line, name.to_string())) {
            return;
        }
        self.found.push((line, name.to_string()));
    }
}

fn scan_identifiers(code: &[String], stats: &mut Stats, sink: &mut Sink) {
    static IDENT: LazyLock<Regex> = LazyLock::new(|| rx(r"[A-Za-z_][A-Za-z0-9_]*"));
    static SHIFT: LazyLock<Regex> = LazyLock::new(|| rx(r"3\s{0,4}<<\s{0,4}(?:13|IOPRIO_CLASS_SHIFT)\b"));
    for (i, l) in code.iter().enumerate() {
        for m in IDENT.find_iter(l) {
            stats.steps += 1;
            if starvable(m.as_str()).is_some() && !is_arm(l, m.end()) {
                sink.push(i, m.as_str());
            }
        }
        for p in &PATHS {
            for m in p.re.find_iter(l) {
                if !is_arm(l, m.end()) {
                    sink.push(i, p.name);
                }
            }
        }
        // `(?<![\w.])3 << 13`: a hit counts only when no word character or dot stands before the 3.
        let mut at = 0;
        while let Some(m) = SHIFT.find_at(l, at) {
            let before = l[..m.start()].chars().next_back();
            if !before.is_some_and(|c| is_word(c) || c == '.') {
                sink.push(i, "IOPRIO_CLASS_IDLE (3 << 13)");
                break;
            }
            at = m.start() + 1;
            while !l.is_char_boundary(at) {
                at += 1;
            }
        }
    }
}

/// The numbers in a text as `(?<![\w.])(-?)(0x[0-9a-fA-F_]+|[0-9][0-9_]*)(?![\w.])` finds them.
fn numbers(s: &str) -> Vec<f64> {
    let t: Vec<char> = s.chars().collect();
    let dot_or_word = |c: Option<&char>| c.is_some_and(|&c| is_word(c) || c == '.');
    let mut out = Vec::new();
    let mut p = 0;
    while p < t.len() {
        if p > 0 && dot_or_word(t.get(p - 1)) {
            p += 1;
            continue;
        }
        let neg = t[p] == '-';
        let s0 = if neg { p + 1 } else { p };
        let mut e = s0;
        let hex =
            t.get(s0) == Some(&'0') && t.get(s0 + 1) == Some(&'x') && t.get(s0 + 2).is_some_and(|c| c.is_ascii_hexdigit() || *c == '_');
        if hex {
            e = s0 + 2;
            while t.get(e).is_some_and(|c| c.is_ascii_hexdigit() || *c == '_') {
                e += 1;
            }
        } else if t.get(s0).is_some_and(|c| c.is_ascii_digit()) {
            e = s0 + 1;
            while t.get(e).is_some_and(|c| c.is_ascii_digit() || *c == '_') {
                e += 1;
            }
        }
        if e == s0 || dot_or_word(t.get(e)) {
            p += 1;
            continue;
        }
        let digits: String = t[s0..e].iter().filter(|c| **c != '_').collect();
        let v = if hex {
            let h = &digits[2..];
            if h.is_empty() {
                f64::NAN
            } else {
                u128::from_str_radix(h, 16).map_or(f64::NAN, |v| v as f64)
            }
        } else {
            digits.parse::<f64>().unwrap_or(f64::NAN)
        };
        out.push(if neg { -v } else { v });
        p = e;
    }
    out
}

/// `const NAME: T = expr;` (one line) as NAME to the numbers in expr.
fn constants(code: &[String], stats: &mut Stats) -> HashMap<String, Vec<f64>> {
    static CONST: LazyLock<Regex> = LazyLock::new(|| rx(r"\b(?:const|static)\s+([A-Z][A-Z0-9_]{0,60})\s*:[^=;]{0,80}=([^;]{1,200});"));
    let mut out = HashMap::new();
    for l in code {
        stats.steps += 1;
        if let Some(m) = CONST.captures(l) {
            out.insert(m[1].to_string(), numbers(&m[2]));
        }
    }
    out
}

fn to_int32(v: f64) -> i32 {
    if !v.is_finite() {
        return 0;
    }
    (v.trunc().rem_euclid(4_294_967_296.0) as u32) as i32
}

/// What a raw number is, by the call it is passed to.
fn raw_name(call: &str, v: f64) -> Option<&'static str> {
    match call {
        "creation_flags" | "PROCESS_CREATION_FLAGS" => match v {
            64.0 => Some("IDLE_PRIORITY_CLASS (0x40)"),
            1_048_576.0 => Some("PROCESS_MODE_BACKGROUND_BEGIN (0x100000)"),
            _ => None,
        },
        "THREAD_PRIORITY" => match v {
            65_536.0 => Some("THREAD_MODE_BACKGROUND_BEGIN (0x10000)"),
            -15.0 => Some("THREAD_PRIORITY_IDLE (-15)"),
            _ => None,
        },
        _ => (v >= 0.0 && to_int32(v) >> 13 == 3).then_some("IOPRIO_CLASS_IDLE (3 << 13)"),
    }
}

const RAW_CALLS: [&str; 4] = ["creation_flags", "PROCESS_CREATION_FLAGS", "THREAD_PRIORITY", "ioprio_set"];

fn scan_raw_numbers(code: &[String], consts: &HashMap<String, Vec<f64>>, stats: &mut Stats, sink: &mut Sink) {
    static CONST_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"\b[A-Z][A-Z0-9_]{0,60}\b"));
    for (i, l) in code.iter().enumerate() {
        let chars: Vec<char> = l.chars().collect();
        for call in RAW_CALLS {
            let needle: Vec<char> = format!("{call}(").chars().collect();
            let mut from = 0;
            while let Some(at) = (from..chars.len()).find(|&p| chars[p..].starts_with(&needle)) {
                let mut j = at + needle.len();
                if at > 0 && is_word(chars[at - 1]) {
                    from = j;
                    continue;
                }
                let args_from = j;
                let mut depth = 1;
                while j < chars.len() && depth > 0 {
                    stats.steps += 1;
                    match chars[j] {
                        '(' => depth += 1,
                        ')' => depth -= 1,
                        _ => {}
                    }
                    j += 1;
                }
                let args: String = chars[args_from.min(j.saturating_sub(1))..j.saturating_sub(1)].iter().collect();
                for v in numbers(&args) {
                    if let Some(n) = raw_name(call, v) {
                        sink.push(i, n);
                    }
                }
                for m in CONST_NAME.find_iter(&args) {
                    for &v in consts.get(m.as_str()).map_or(&[][..], |v| v.as_slice()) {
                        if let Some(n) = raw_name(call, v) {
                            let n = n.strip_suffix(')').unwrap_or(n);
                            sink.push(i, &format!("{n}, through {})", m.as_str()));
                        }
                    }
                }
                from = j; // resume after the closing parenthesis: nothing inside is scanned twice
            }
        }
    }
}

/// One word of a command with the argument list it belongs to.
struct Token {
    line: usize,
    t: String,
    list: String,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Rust,
    Plist,
    Unit,
}

fn words(s: &str) -> impl Iterator<Item = &str> {
    s.split(is_js_space).filter(|t| !t.is_empty())
}

/// Command tokens with the argument list each belongs to. In Rust a program named by a literal of its own (`Command::new("taskpolicy")`)
/// takes the literals of the same statement; a program inside a literal with spaces (a shell line) takes the rest of that literal. In a
/// plist the list is the `<array>`; in a unit, the `Exec*=` line.
fn command_tokens(kind: Kind, lexed: &Lexed, stats: &mut Stats) -> Vec<Token> {
    static TAG: LazyLock<Regex> = LazyLock::new(|| rx(r"<(/?)(array|string)\b[^<>]{0,40}>(?:([^<]{0,400})</string>)?"));
    static EXEC: LazyLock<Regex> = LazyLock::new(|| rx(&format!(r"^\s*Exec\w*\s*=\s*({DOT}*)$")));
    static PREFIX: LazyLock<Regex> = LazyLock::new(|| rx(r"^[-@:+!]+"));
    let mut tokens = Vec::new();
    let mut add = |line: usize, t: &str, list: String| {
        stats.steps += 1;
        tokens.push(Token {
            line,
            t: t.to_string(),
            list,
        });
    };
    match kind {
        Kind::Rust => {
            for (k, lit) in lexed.literals.iter().enumerate() {
                let shell = trim(&lit.text).chars().any(is_js_space);
                let mut line = lit.line;
                for part in lit.text.split_inclusive('\n') {
                    let (body, newline) = part.strip_suffix('\n').map_or((part, false), |b| (b, true));
                    for t in words(body) {
                        add(line, t, if shell { format!("lit{k}") } else { format!("stmt{}", lit.stmt) });
                    }
                    if newline {
                        line += 1;
                    }
                }
            }
        }
        Kind::Plist => {
            let mut array = 0;
            for (i, l) in lexed.code.iter().enumerate() {
                for m in TAG.captures_iter(l) {
                    if &m[2] == "array" {
                        array += 1;
                    } else if let Some(body) = m.get(3) {
                        let shell = trim(body.as_str()).chars().any(is_js_space);
                        let at = m.get(0).map_or(0, |x| x.start());
                        for t in words(body.as_str()) {
                            add(i, t, if shell { format!("str{i}:{at}") } else { format!("array{array}") });
                        }
                    }
                }
            }
        }
        Kind::Unit => {
            for (i, l) in lexed.code.iter().enumerate() {
                let Some(m) = EXEC.captures(l) else { continue };
                let mut ws: Vec<String> = words(&m[1]).map(str::to_string).collect();
                if ws.is_empty() {
                    continue;
                }
                // systemd's prefixes belong to the first word only; with `@` the second word is argv[0], not an argument.
                let prefix = PREFIX.find(&ws[0]).map_or(String::new(), |p| p.as_str().to_string());
                ws[0] = ws[0][prefix.len()..].to_string();
                if prefix.contains('@') && ws.len() > 1 {
                    ws.remove(1);
                }
                for t in &ws {
                    add(i, t, format!("line{i}"));
                }
            }
        }
    }
    tokens
}

const LOOK_AHEAD: usize = 8;
const PROGRAMS: [&str; 3] = ["taskpolicy", "ionice", "chrt"];

fn basename(t: &str) -> &str {
    t.rsplit('/').next().unwrap_or("")
}

fn is_separator(t: &str) -> bool {
    matches!(t, ";" | "&&" | "||" | "|" | "&")
}

#[rustfmt::skip]
fn scan_commands(tokens: &[Token], sink: &mut Sink) {
    static IONICE_IDLE: LazyLock<Regex> = LazyLock::new(|| rx(r"^(?:-c3|-cidle|--class=(?:3|idle))$"));
    for (i, tok) in tokens.iter().enumerate() {
        let prog = basename(&tok.t);
        if !PROGRAMS.contains(&prog) {
            continue;
        }
        // Its own argument list: the next tokens of the same list, up to a shell separator or another of these programs.
        let mut next: Vec<&str> = Vec::new();
        for x in tokens.iter().skip(i + 1).take(LOOK_AHEAD) {
            if x.list != tok.list || is_separator(&x.t) || PROGRAMS.contains(&basename(&x.t)) {
                break;
            }
            next.push(x.t.trim_end_matches([';', '&', '|']));
            if x.t.ends_with([';', '&', '|']) {
                break;
            }
        }
        let has = |w: &str| next.contains(&w);
        let pair = |a: &str, b: &str| next.iter().enumerate().any(|(k, t)| *t == a && next.get(k + 1) == Some(&b));
        let name = match prog {
            "taskpolicy" => {
                if has("-b") {
                    Some("taskpolicy -b") // conformance: background-qos — a name this check reports, never started
                } else if pair("-c", "background") || has("-cbackground") {
                    Some("taskpolicy -c background") // conformance: background-qos — a name this check reports, never started
                } else if pair("-c", "maintenance") || has("-cmaintenance") {
                    Some("taskpolicy -c maintenance") // conformance: background-qos — a name this check reports, never started
                } else if pair("-d", "throttle") || has("-dthrottle") {
                    Some("taskpolicy -d throttle") // conformance: background-qos — a name this check reports, never started
                } else {
                    None
                }
            }
            "ionice" => {
                let idle = next.iter().any(|t| IONICE_IDLE.is_match(t));
                (idle || pair("-c", "3") || pair("-c", "idle") || pair("--class", "3") || pair("--class", "idle")).then_some("ionice -c3") // conformance: background-qos — a name this check reports, never started
            }
            _ => (has("--idle") || has("-i")).then_some("chrt --idle"), // conformance: background-qos — a name this check reports, never started
        };
        if let Some(name) = name {
            sink.push(tok.line, name);
        }
    }
}

const KEY_NAMES: [&str; 4] = ["ProcessType", "LowPriorityIO", "LowPriorityBackgroundIO", "MachServices"];
const VALUE_WORDS: [&str; 4] = ["Background", "Adaptive", "Standard", "Interactive"];

struct Tag {
    line: usize,
    close: bool,
    name: String,
    content: String,
}

/// The tags of a text (a plist, or a Rust string literal that holds one), each with its line.
fn from_text(tags: &mut Vec<Tag>, text: &str, first_line: usize, stats: &mut Stats) {
    static TAG: LazyLock<Regex> =
        LazyLock::new(|| rx(r"<(/?)(plist|key|string|true|false|integer|dict|array|real|date|data)\b[^<>]{0,60}>"));
    let mut line = first_line;
    let mut last = 0;
    for m in TAG.captures_iter(text) {
        let whole = m.get(0).map_or(0..0, |x| x.range());
        line += text.as_bytes()[last..whole.start].iter().filter(|b| **b == b'\n').count();
        last = whole.start;
        stats.steps += 1;
        let end = whole.end;
        let upto = text[end..].find('<').map_or(text.len(), |p| end + p);
        let content = trim(slice_units(&text[..upto], end, 200)).to_string();
        tags.push(Tag {
            line,
            close: &m[1] == "/",
            name: m[2].to_string(),
            content,
        });
    }
}

/// Plist text as a stream of tags, each with its line: from a plist's code, or from Rust string literals. In Rust a bare literal that
/// looks like a plist key (`key(o, "RunAtLoad")`) is a key, and a bare `ProcessType` value is a string.
fn plist_tags(kind: Kind, lexed: &Lexed, stats: &mut Stats) -> Vec<Tag> {
    static KEYLIKE: LazyLock<Regex> = LazyLock::new(|| rx(r"^[A-Z][A-Za-z0-9]{2,40}$"));
    let mut tags = Vec::new();
    if kind == Kind::Plist {
        from_text(&mut tags, &lexed.code.join("\n"), 0, stats);
    } else {
        for lit in &lexed.literals {
            stats.steps += 1;
            if VALUE_WORDS.contains(&lit.text.as_str()) {
                tags.push(Tag {
                    line: lit.line,
                    close: false,
                    name: "string".into(),
                    content: lit.text.clone(),
                });
            } else if KEY_NAMES.contains(&lit.text.as_str()) || KEYLIKE.is_match(&lit.text) {
                tags.push(Tag {
                    line: lit.line,
                    close: false,
                    name: "key".into(),
                    content: lit.text.clone(),
                });
            } else {
                from_text(&mut tags, &lit.text, lit.line, stats);
            }
        }
    }
    tags
}

/// Each key with the value tag right after it (in Rust, within two lines; a value farther away belongs to code this cannot follow);
/// `Adaptive` counts only in a plist (from `<plist`) without `MachServices`.
#[rustfmt::skip]
fn scan_plist(kind: Kind, tags: &[Tag], sink: &mut Sink) {
    struct Block {
        xpc: bool,
        adaptive: Vec<usize>,
    }
    fn flush(block: &Block, sink: &mut Sink) {
        if !block.xpc {
            for &l in &block.adaptive {
                sink.push(l, "launchd ProcessType Adaptive without XPC");
            }
        }
    }
    let mut block = Block {
        xpc: false,
        adaptive: Vec::new(),
    };
    let mut key: Option<&Tag> = None;
    for t in tags {
        if t.name == "plist" && !t.close {
            flush(&block, sink);
            block = Block {
                xpc: false,
                adaptive: Vec::new(),
            };
            key = None;
        } else if t.name == "key" {
            if !t.close {
                key = Some(t);
                if t.content == "MachServices" {
                    block.xpc = true;
                }
            }
        } else if let Some(k) = key.filter(|_| !t.close) {
            let near = kind != Kind::Rust || t.line as i64 - k.line as i64 <= 2;
            if near && k.content == "ProcessType" && t.name == "string" { // conformance: background-qos — a name this check reports, never started
                if t.content == "Background" {
                    sink.push(k.line, "launchd ProcessType Background");
                } else if t.content == "Adaptive" {
                    block.adaptive.push(k.line);
                }
            } else if near && (k.content == "LowPriorityIO" || k.content == "LowPriorityBackgroundIO") && t.name == "true" {
                sink.push(k.line, &format!("launchd {}", k.content));
            }
            key = None;
        }
    }
    flush(&block, sink);
}

/// systemd `Key=value` lines: a unit's code lines, or the lines of Rust string literals (split at `\n` escapes too).
fn unit_lines(kind: Kind, lexed: &Lexed) -> Vec<(usize, String)> {
    if kind == Kind::Unit {
        return lexed.code.iter().cloned().enumerate().collect();
    }
    let mut out = Vec::new();
    for lit in &lexed.literals {
        let mut line = lit.line;
        let mut rest = lit.text.as_str();
        loop {
            // The next `\n` (a newline) or `\\n` (the escape as written) splits; `split(/(\n|\\n)/)` keeps both as parts.
            let nl = rest.find('\n');
            let esc = rest.find("\\n");
            let cut = match (nl, esc) {
                (Some(a), Some(b)) => Some(if a <= b { (a, 1, true) } else { (b, 2, false) }),
                (Some(a), None) => Some((a, 1, true)),
                (None, Some(b)) => Some((b, 2, false)),
                (None, None) => None,
            };
            match cut {
                Some((at, len, real)) => {
                    out.push((line, rest[..at].to_string()));
                    if real {
                        line += 1;
                    }
                    rest = &rest[at + len..];
                }
                None => {
                    out.push((line, rest.to_string()));
                    break;
                }
            }
        }
    }
    out
}

fn scan_unit(lines: &[(usize, String)], stats: &mut Stats, sink: &mut Sink) {
    static SETTING: LazyLock<Regex> =
        LazyLock::new(|| rx(r"^(?:\s|\\t){0,8}(IOSchedulingClass|CPUSchedulingPolicy)[ \t]{0,8}=[ \t]{0,8}([A-Za-z0-9-]{1,20})"));
    for (line, text) in lines {
        stats.steps += 1;
        let Some(m) = SETTING.captures(text) else { continue };
        if &m[1] == "IOSchedulingClass" && (&m[2] == "idle" || &m[2] == "3") {
            sink.push(*line, "systemd IOSchedulingClass=idle");
        }
        if &m[1] == "CPUSchedulingPolicy" && &m[2] == "idle" {
            sink.push(*line, "systemd CPUSchedulingPolicy=idle");
        }
    }
}

fn scan_service_type(code: &[String], sink: &mut Sink) {
    static SERVICE: LazyLock<Regex> = LazyLock::new(|| rx(r"\bProcessType\s{0,4}::\s{0,4}Background\b"));
    for (i, l) in code.iter().enumerate() {
        for m in SERVICE.find_iter(l) {
            if !is_arm(l, m.end()) {
                sink.push(i, "paddock-service ProcessType::Background");
            }
        }
    }
}

// ---- putting it together ------------------------------------------------------------------------------------------------

fn kind_of(file: &str) -> Option<Kind> {
    static UNIT: LazyLock<Regex> = LazyLock::new(|| rx(r"\.(?:service|socket|timer)$"));
    static CONF: LazyLock<Regex> = LazyLock::new(|| rx(r"(?:^|/)systemd/.+\.conf$"));
    if file.ends_with(".rs") {
        Some(Kind::Rust)
    } else if file.ends_with(".plist") {
        Some(Kind::Plist)
    } else if UNIT.is_match(file) || CONF.is_match(file) {
        Some(Kind::Unit)
    } else {
        None
    }
}

/// Whether a use is waived.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Waived {
    /// No waiver covers it.
    No,
    /// A waiver names the marker but gives no reason.
    NoReason,
    /// A waiver with a reason.
    Reason,
}

/// One starvable use: its 1-based line, what it is and whether a waiver covers it.
#[derive(Debug, PartialEq, Eq)]
pub struct Use {
    /// The 1-based line.
    pub line: usize,
    /// What it is.
    pub name: String,
    /// The waiver state.
    pub waived: Waived,
}

/// The starvable uses in a file, by line, with the 1-based lines of inline waivers that waived nothing. `stats.steps` grows with the
/// work done.
pub fn starvable_uses(text: &str, file: &str, stats: &mut Stats) -> (Vec<Use>, Vec<usize>) {
    let Some(kind) = kind_of(file) else {
        return (Vec::new(), Vec::new());
    };
    if TEST_FILE.is_match(file) {
        return (Vec::new(), Vec::new());
    }
    let lexed = match kind {
        Kind::Rust => lex_rust(text, stats),
        Kind::Plist => lex_plist(text, stats),
        Kind::Unit => lex_unit(text, stats),
    };
    let tests = if kind == Kind::Rust {
        cfg_test_lines(&lexed.code, stats)
    } else {
        HashSet::new()
    };
    let mut sink = Sink {
        tests: &tests,
        seen: HashSet::new(),
        found: Vec::new(),
    };
    if kind == Kind::Rust {
        scan_identifiers(&lexed.code, stats, &mut sink);
        let consts = constants(&lexed.code, stats);
        scan_raw_numbers(&lexed.code, &consts, stats, &mut sink);
        scan_service_type(&lexed.code, &mut sink);
    }
    scan_commands(&command_tokens(kind, &lexed, stats), &mut sink);
    if kind != Kind::Unit {
        scan_plist(kind, &plist_tags(kind, &lexed, stats), &mut sink);
    }
    scan_unit(&unit_lines(kind, &lexed), stats, &mut sink);

    let mut found = sink.found;
    let comment = |l: usize| lexed.comments.get(l).map_or("", String::as_str);
    let waiver_only_line = |l: usize| lexed.code.get(l).is_some_and(|c| trim(c).is_empty()) && BARE_WAIVER.is_match(comment(l));
    found.sort_by(|a, b| a.0.cmp(&b.0).then_with(|| a.1.cmp(&b.1)));
    let mut used = HashSet::new();
    let mut uses = Vec::new();
    for (line, name) in found {
        let at = if BARE_WAIVER.is_match(comment(line)) {
            Some(line)
        } else if line > 0 && waiver_only_line(line - 1) {
            Some(line - 1)
        } else {
            None
        };
        if let Some(a) = at {
            used.insert(a);
        }
        let waived = match at {
            None => Waived::No,
            Some(a) if has_reason(comment(a), &WAIVER_MARK) => Waived::Reason,
            Some(_) => Waived::NoReason,
        };
        uses.push(Use {
            line: line + 1,
            name,
            waived,
        });
    }
    let unused = lexed
        .comments
        .iter()
        .enumerate()
        .filter(|(l, c)| BARE_WAIVER.is_match(c) && !used.contains(l) && !tests.contains(l))
        .map(|(l, _)| l + 1)
        .collect();
    (uses, unused)
}

static HINT: LazyLock<Regex> = LazyLock::new(|| {
    let mut words: Vec<&str> = STARVABLE.iter().map(|(k, _)| *k).collect();
    words.extend([
        "taskpolicy",
        "ionice",
        "chrt",
        "ThreadSchedulePolicy",
        "WinAPIThreadPriority",
        "ProcessType",
        "LowPriority",
        "SchedulingClass",
        "SchedulingPolicy",
        "creation_flags",
        "PROCESS_CREATION_FLAGS",
        "ioprio",
        "<<",
        "background-qos",
    ]);
    rx(&words.join("|"))
});

/// The check.
pub struct C54;

impl Check for C54 {
    fn id(&self) -> &'static str {
        "C54"
    }

    fn rule(&self) -> u32 {
        52
    }

    fn title(&self) -> &'static str {
        "Work a person waits for never runs at an OS starvable background level"
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                ("crates/a/src/bad.rs", "fn lower() {\n    set(QOS_CLASS_BACKGROUND);\n}\n"),
                ("crates/a/src/good.rs", "fn lower() { set(QOS_CLASS_UTILITY) }\n"),
                (
                    "crates/a/src/waived.rs",
                    "// conformance: background-qos — idle maintenance nobody waits on\nset(QOS_CLASS_BACKGROUND);\n",
                ),
                ("crates/a/tests/it/skipped.rs", "set(QOS_CLASS_BACKGROUND);\n"),
            ],
            expect: vec![("crates/a/src/bad.rs", 2)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        const FIX: &str = "Give the thread its rule 52 role: bulk work (long, with progress and Cancel) runs at `QOS_CLASS_UTILITY` on macOS, nice 10 on Linux, `THREAD_PRIORITY_BELOW_NORMAL` on Windows; live work (a person waits on it within a deadline or for a screen to fill) may use the first two but stays at the normal level on Windows; work nobody waits on carries a `conformance: background-qos — <why nobody waits on it>` comment.";
        let mut out = Vec::new();
        let mut probes = 0;
        let mut unread: Vec<String> = Vec::new();
        for f in ctx.files().iter() {
            if kind_of(f).is_none() {
                continue;
            }
            let Some(text) = ctx.read(f) else {
                unread.push(f.to_string());
                continue;
            };
            if text.is_empty() || !HINT.is_match(&text) {
                continue;
            }
            probes += 1;
            let (uses, unused) = starvable_uses(&text, f, &mut Stats::default());
            for u in &uses {
                match u.waived {
                    Waived::Reason => {}
                    Waived::NoReason => out.push(Finding::error(
                        "C54",
                        52,
                        f,
                        u.line,
                        "the background-qos waiver gives no reason",
                        "Write `conformance: background-qos — <why nobody waits on it>`.",
                    )),
                    Waived::No => out.push(Finding::error(
                        "C54",
                        52,
                        f,
                        u.line,
                        format!(
                            "{}: {}; a caller waiting for this work waits as long as the machine is busy",
                            u.name,
                            describe(&u.name)
                        ),
                        FIX,
                    )),
                }
            }
            for line in unused {
                out.push(Finding::warn(
                    "C54",
                    52,
                    f,
                    line,
                    "the background-qos waiver waives nothing (no starvable level on its line or the next)",
                    "Delete the waiver, or move it next to the use it explains.",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} sources that name a starvable level, a command or a service setting read"),
            },
        }
        .unless_unread(&unread)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn names(text: &str, file: &str) -> Vec<(usize, String)> {
        starvable_uses(text, file, &mut Stats::default())
            .0
            .into_iter()
            .map(|u| (u.line, u.name))
            .collect()
    }

    fn rs(text: &str) -> Vec<(usize, String)> {
        names(text, "src/x.rs")
    }

    #[test]
    fn a_waiver_with_a_reason_without_one_and_in_a_string() {
        let bg = "unsafe { libc::pthread_set_qos_class_self_np(libc::qos_class_t::QOS_CLASS_BACKGROUND, 0) };";
        let waived = |text: &str| starvable_uses(text, "src/x.rs", &mut Stats::default()).0[0].waived;
        assert_eq!(
            waived(&format!("// conformance: background-qos — cache sweeps nobody waits on\n{bg}")),
            Waived::Reason
        );
        assert_eq!(waived(&format!("{bg} // conformance: background-qos")), Waived::NoReason);
        assert_eq!(
            waived(&format!("let s = \"// conformance: background-qos — nobody waits\";\n{bg}")),
            Waived::No
        );
        assert_eq!(
            waived(&format!(
                "set(QOS_CLASS_UTILITY); // conformance: background-qos — idle sweep\n{bg}"
            )),
            Waived::No
        );
    }

    #[test]
    fn commands_are_read_by_their_own_argument_list() {
        assert_eq!(
            rs("let c = Command::new(\"taskpolicy\").arg(\"-b\").arg(exe).spawn()?;\n"),
            [(1, "taskpolicy -b".to_string())]
        );
        assert!(rs("Command::new(\"taskpolicy\").args([\"-c\", \"utility\", exe]).spawn()?;\nlet ls = [\"-b\"];\n").is_empty());
        assert!(rs("sh(\"taskpolicy -c utility make; ls -b\");\n").is_empty());
    }

    #[test]
    fn each_character_is_lexed_once() {
        let text = "/* /* */ */ \"\\\" r#\"x\"# 'a' 'b\n";
        let mut few = Stats::default();
        starvable_uses(&text.repeat(10), "src/x.rs", &mut few);
        let mut many = Stats::default();
        starvable_uses(&text.repeat(100), "src/x.rs", &mut many);
        assert!(
            many.steps <= 15 * few.steps,
            "{} steps for 10 copies, {} for 100",
            few.steps,
            many.steps
        );
    }

    #[test]
    fn raw_numbers_are_read_as_the_javascript_pattern_reads_them() {
        assert_eq!(numbers("0x0010_0000 | CREATE_NO_WINDOW.0"), [1_048_576.0]);
        assert_eq!(numbers("-15"), [-15.0]);
        assert!(numbers("a1 x.5 7y").is_empty());
        assert_eq!(to_int32(3.0 * 8192.0), 24576);
    }
}
