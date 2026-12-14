//! C50: every app on the shared shell lets the shell open its start, and tests it (ADR 0029; rule 43; ER-21). Five apps opened their main
//! window from the shell's `setup`, inside Tauri's plugin set-up, where building a webview deadlocks the main thread (Spotter 1.0 started
//! with no window, 2026-10-29). The shell now opens the tray and the main window itself (`Builder::tray`, `Builder::launch`,
//! `Builder::add_to`); an app (a `src-tauri/Cargo.toml` depending on `paddock-shell`) must not open its main window itself
//! (`paddock_window::tauri::start` or `create_main`, by path or `use`) nor give `tauri::Builder` a `setup` of its own (it replaces the
//! shell's), must install `paddock_log` (else every shared crate's log line is lost), and one of its Rust tests must run its composed
//! start through `paddock_shell::testing::start` and check `main_window`. A manifest or source that cannot be read is not measured
//! (ER-33).
//!
//! Ported from the JavaScript host (`conformance/src/checks/C50-shell-start.mjs`, retired with decision 371): its answers are recorded
//! in `tests/fixtures/check/recorded/c50-*.json` and `tests/it/check_c50.rs` holds this check to them.

use super::finding::Finding;
use super::jsre::{is_js_space, rx};
use super::record::Precondition;
use super::{Check, CheckOutput, CheckScope, Control, Ctx};
use regex::Regex;
use std::collections::HashSet;
use std::sync::LazyLock;

/// JavaScript's `/\/\/.*$/gm`: `.*` stops at a line terminator, where `$` holds.
static LINE_COMMENT: LazyLock<Regex> = LazyLock::new(|| rx(r"//[^\n\r\u{2028}\u{2029}]*"));
static OWN_WINDOW: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock_window::tauri::(start|create_main)\b"));
static WINDOW_USE: LazyLock<Regex> = LazyLock::new(|| rx(r"use\s+paddock_window::tauri::\{([^}]*)\}"));
static USED_NAME: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|[,\s])(start|create_main)\b"));
/// The origins of a builder but the bare `app(` call, whose look-behinds [`origin`] applies by hand.
static ORIGIN: LazyLock<Regex> = LazyLock::new(|| rx(r"tauri::Builder::(default|new)\s*\(\s*\)|\.add_to\s*\(|app\s*\("));
static FN: LazyLock<Regex> = LazyLock::new(|| rx(r"\bfn\s+\w+"));
static SETUP: LazyLock<Regex> = LazyLock::new(|| rx(r"\.setup\s*\("));
static LET: LazyLock<Regex> = LazyLock::new(|| rx(r"\blet\s+(?:mut\s+)?([A-Za-z_]\w*)\s*(?::[^=]+)?="));
static NAME_AFTER: LazyLock<Regex> = LazyLock::new(|| rx(r"\A\s*:"));
static START_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock_shell::testing::start\b"));
static START_USE: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock_shell::testing::\{[^}]*\bstart\b"));
static START_CALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\bstart\s*\("));
static MAIN_WINDOW: LazyLock<Regex> = LazyLock::new(|| rx(r"\bmain_window\b"));
static SHELL_LOG: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock_shell::logging::install\s*\("));
static LOG_PATH: LazyLock<Regex> = LazyLock::new(|| rx(r"paddock_log::"));
static INSTALL: LazyLock<Regex> = LazyLock::new(|| rx(r"\.install\s*\("));
static CARGO: LazyLock<Regex> = LazyLock::new(|| rx(r"(^|/)src-tauri/Cargo\.toml$"));
static SHELL_DEP: LazyLock<Regex> = LazyLock::new(|| rx(r"(?m)^\s*paddock-shell\s*[.=]"));

fn code(text: &str) -> String {
    LINE_COMMENT.replace_all(text, "").into_owned()
}

/// Whether `src` opens the main window itself: `paddock_window::tauri::start` or `create_main`, by path or imported.
fn opens_its_own_window(src: &str) -> bool {
    OWN_WINDOW.is_match(src) || WINDOW_USE.captures_iter(src).any(|m| USED_NAME.is_match(&m[1]))
}

/// The first byte where a builder starts in `statement`: `tauri::Builder::default()`/`new()`, `.add_to(`, or an `app(` call that is
/// not part of a longer name or path and not a `fn app(` (JavaScript's `(?<![\w:])(?<!fn\s)app\s*\(`).
fn origin(statement: &str) -> Option<usize> {
    for m in ORIGIN.find_iter(statement) {
        if !m.as_str().starts_with("app") {
            return Some(m.start());
        }
        let before = &statement[..m.start()];
        let prev = before.chars().next_back();
        if prev.is_some_and(|c| c.is_ascii_alphanumeric() || c == '_' || c == ':') {
            continue;
        }
        let mut back = before.chars().rev();
        let fn_before = matches!((back.next(), back.next(), back.next()), (Some(s), Some('n'), Some('f')) if is_js_space(s));
        if fn_before {
            continue;
        }
        return Some(m.start());
    }
    None
}

/// Whether `src` gives a `tauri::Builder` a `setup` of its own (it would replace the one `Builder::add_to` gives it): on a
/// `tauri::Builder::default()`/`new()`, after an `add_to(...)` or `app(...)` call, or on a binding of any of those.
fn sets_up_tauri(src: &str) -> bool {
    let mut tainted: HashSet<String> = HashSet::new();
    for statement in src.split(';') {
        // A binding is followed within its function only.
        if FN.is_match(statement) {
            tainted.clear();
        }
        let mut from = origin(statement);
        for name in &tainted {
            let word = rx(&format!(r"\b{name}\b"));
            let hit = word.find_iter(statement).find(|m| !NAME_AFTER.is_match(&statement[m.end()..]));
            if let Some(m) = hit
                && from.is_none_or(|f| m.start() < f)
            {
                from = Some(m.start());
            }
        }
        let Some(from) = from else { continue };
        if SETUP.is_match(&statement[from..]) {
            return true;
        }
        // The binding the builder goes into (`let b = …` before it in the statement).
        if let Some(last) = LET
            .captures_iter(statement)
            .filter(|c| c.get(0).is_some_and(|m| m.start() < from))
            .last()
        {
            tainted.insert(last[1].to_string());
        }
    }
    false
}

/// What is wrong with one app: `tests` and `sources` are the texts of its Rust tests and its other Rust sources.
pub fn start_problems(tests: &[String], sources: &[String]) -> Vec<String> {
    let mut out = Vec::new();
    let starts: Vec<String> = tests
        .iter()
        .map(|t| code(t))
        .filter(|c| START_PATH.is_match(c) || (START_USE.is_match(c) && START_CALL.is_match(c)))
        .collect();
    if starts.is_empty() {
        out.push("no start test: none of its Rust tests runs the composed start through paddock_shell::testing::start".to_string());
    } else if !starts.iter().any(|c| MAIN_WINDOW.is_match(c)) {
        out.push("the start test never checks main_window (that the main window opened)".to_string());
    }
    let src: Vec<String> = sources.iter().map(|s| code(s)).collect();
    if src.iter().any(|s| opens_its_own_window(s)) {
        out.push(
            "opens its own main window (paddock_window::tauri::start or create_main): the shell opens it (Builder::launch and Builder::add_to)"
                .to_string(),
        );
    }
    if src.iter().any(|s| sets_up_tauri(s)) {
        out.push(
            "gives tauri::Builder a setup of its own, which replaces the start Builder::add_to gives it: put the app's set-up in the shell's setup"
                .to_string(),
        );
    }
    let logs = |c: &String| SHELL_LOG.is_match(c) || (LOG_PATH.is_match(c) && INSTALL.is_match(c));
    if !src.iter().any(logs) {
        out.push("installs no paddock_log: the shared crates' log lines (the start's error among them) go nowhere".to_string());
    }
    out
}

/// The check.
pub struct C50;

impl Check for C50 {
    fn id(&self) -> &'static str {
        "C50"
    }

    fn rule(&self) -> u32 {
        43
    }

    fn title(&self) -> &'static str {
        "Every app on the shell lets the shell open its start, and tests it"
    }

    /// Apps only (docs/gates.toml `[[not_gated]]` C50, user approved 2026-11-23): Dyno opens its own main window until its start is fixed
    /// (ADR 0029), and the JavaScript twin was on no conformance line, so the root line must not fail on it. An app's own run still
    /// finds it, as `c50_runs_in_the_apps_line_only_and_still_finds_an_app_that_opens_its_own_window` shows.
    fn scope(&self) -> CheckScope {
        CheckScope::Apps
    }

    fn control(&self) -> Control {
        Control {
            files: vec![
                (
                    "apps/a/app/src-tauri/Cargo.toml",
                    "[dependencies]\npaddock-shell = { path = \"x\" }\n",
                ),
                (
                    "apps/a/app/src-tauri/src/lib.rs",
                    "fn run() { paddock_shell::logging::install(&id); }\n",
                ),
                (
                    "apps/a/app/src-tauri/tests/start.rs",
                    "fn t() { assert!(paddock_shell::testing::start(|| x()).unwrap().main_window); }\n",
                ),
                (
                    "apps/b/app/src-tauri/Cargo.toml",
                    "[dependencies]\npaddock-shell = { path = \"x\" }\n",
                ),
                (
                    "apps/b/app/src-tauri/src/lib.rs",
                    "fn run() { paddock_shell::logging::install(&id); }\n",
                ),
                ("apps/c/app/src-tauri/Cargo.toml", "[dependencies]\ntauri = \"2\"\n"),
            ],
            expect: vec![("apps/b/app/src-tauri/Cargo.toml", 1)],
        }
    }

    fn run(&self, ctx: &Ctx) -> CheckOutput {
        let mut out = Vec::new();
        let mut unread = Vec::new();
        let mut probes = 0;
        let files = ctx.files();
        for cargo_path in files.iter().filter(|f| CARGO.is_match(f)) {
            probes += 1;
            let Some(cargo) = ctx.read(cargo_path) else {
                unread.push(cargo_path.clone());
                continue;
            };
            if !SHELL_DEP.is_match(&cargo) {
                continue;
            }
            let dir = &cargo_path[..cargo_path.len() - "Cargo.toml".len()];
            let mut read_all = |prefix: &str| -> Vec<String> {
                files
                    .iter()
                    .filter(|f| f.starts_with(dir) && f.ends_with(".rs") && f.starts_with(&format!("{dir}{prefix}")))
                    .filter_map(|f| match ctx.read(f) {
                        Some(t) => Some(t.to_string()),
                        None => {
                            unread.push(f.clone());
                            None
                        }
                    })
                    .collect()
            };
            let tests = read_all("tests/");
            let sources = read_all("src/");
            for message in start_problems(&tests, &sources) {
                out.push(Finding::error(
                    "C50",
                    43,
                    cargo_path,
                    1,
                    message,
                    "Compose the app in one function (`pub fn app(builder, shell, launch, tray_backend)` with `shell.tray(..).launch(launch).add_to(builder)`), use it in `run`, and test it with `paddock_shell::testing::start` and a `HeadlessTray` (see templates/repo).",
                ));
            }
        }
        CheckOutput {
            findings: out,
            probes: probes.max(1),
            completed: true,
            precondition: Precondition {
                met: true,
                detail: format!("{probes} src-tauri manifests read"),
            },
        }
        .unless_unread(&unread)
    }
}
