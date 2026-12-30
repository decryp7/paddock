//! `./dev svg-drift`: the SVG drift check (ER-40: a generated file is never hand-edited; decision 379: the port of
//! `scripts/svg-drift.mjs`, which it replaces). It re-exports every tracked `.drawio` with draw.io's own CLI, the way
//! `diagrams/scripts/export-diagrams.sh` does, and fails when the committed SVG differs from the export.
//!
//! Needs the pinned draw.io desktop (`ci-image/Dockerfile`: `DRAWIO_VERSION`; the CI image has it, a workstation can set `DRAWIO` or
//! `--drawio`). It runs headless: under `xvfb-run -a` when there is no `DISPLAY`, always with `--no-sandbox`. Exits 0 when nothing
//! drifted, 1 on drift, a missing tool or a wrong version (ER-33: a check whose tool is missing never passes), 2 on a bad call.
//!
//! Comparable practice (ER-37, 2026-11-12): projects that check draw.io exports in CI run the drawio-desktop CLI (`--export --format
//! svg`) under xvfb and diff the result (jgraph/drawio-desktop README "Command line usage"). Same here, with the version pinned.
//!
//! What is compared. An export is not byte-stable across machines: the fallback `<text>` that draw.io writes beside every HTML label is
//! wrapped with the host's font metrics, and a label that overflows its cell moves the canvas by a few pixels. So both sides are
//! normalised, then compared:
//!   1. the PNG copy of each HTML label is dropped (as `export-diagrams.sh` does);
//!   2. the random id draw.io gives the root of a diagram that uses adaptive colours (`ge-svg-<random>`) is replaced by a fixed one;
//!   3. the fallback `<text>...</text>` after each `</foreignObject>` inside `<switch>` is reduced to its words;
//!   4. numbers are compared exactly, with two measured exceptions (docs/benchmarks.md, "SVG drift check: font metrics"): the root
//!      `width`, `height` and `viewBox` may differ by up to [`ROOT_TOLERANCE`] px, and the whole drawing may be translated sideways
//!      (every x coordinate by the same amount, at most [`ROOT_TOLERANCE`] px). `rgb(...)` and `#hex` colours are never numbers.
//!
//! `--list` exits 1 when a source has no committed export (the script printed the `::error::` and exited 0, ER-33).
//!
//! Differences from the script, kept on purpose: a bad argument is clap's usage error (exit 2, its own wording); a failed `git
//! ls-files` or an unreadable file is one `::error::` line and exit 1 (the script threw, exit 1); the old `--write` of the generators'
//! test fixture never existed in the script and is not added.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]
use crate::js_value::js_show;
use clap::Args;
use paddock_cli::{CliError, Exit, Report};
use paddock_proc::{Limits, Outcome, RunError, command as proc_command, run_bounded};
use regex::Regex;
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::sync::LazyLock;
use std::time::{Duration, Instant};

/// How long nothing of a draw.io call may move before it is ended. The drawing itself happens in a container, where nobody sees it work.
const EXPORT_STALL: Duration = Duration::from_secs(30 * 60);

/// The most the root width/height/viewBox, and the sideways translation of a whole drawing, may differ between two exports of one
/// diagram that differ only in the host's fonts. Measured 2026-11-12 over 143 committed SVGs against draw.io 32.6.10 on Linux amd64:
/// 132 identical, 10 differ only that way with a maximum of 12 (docs/benchmarks.md). A new host gets its own measured row; do not raise it.
pub const ROOT_TOLERANCE: f64 = 12.0;

const EXPORT_ARGS: [&str; 8] = [
    "--export",
    "--format",
    "svg",
    "--transparent",
    "--embed-svg-fonts",
    "false",
    "--border",
    "16",
];

/// Where each source folder's committed exports live, when that is not `<folder>/svg`. The one declared table: add a line for a
/// folder that keeps its SVGs elsewhere.
pub const EXPORT_DIRS: [(&str, &str); 2] = [
    ("apps/sighter/docs/diagrams", "apps/sighter/docs/images/diagrams/svg"), // its export script is run with out-dir docs/images/diagrams
    ("docs/images/src/drawio", "docs/images"),                               // the two family drawings
];

/// Folders whose `.drawio` files are sources only and have no committed export on purpose.
pub const NO_EXPORT: [&str; 1] = ["diagrams/templates"];

/// A pattern that is a literal of this file (its tests run every one).
fn re(pattern: &str) -> Regex {
    #[allow(clippy::expect_used)]
    Regex::new(pattern).expect("a valid pattern")
}

static LABEL_COPY: LazyLock<Regex> =
    LazyLock::new(|| re(r#"(</foreignObject>)<image [^>]*xlink:href="data:image/png;base64,[^"]*"[^>]*/>"#));
static FALLBACK_START: LazyLock<Regex> = LazyLock::new(|| re(r"</foreignObject><text\b[^>]*>"));
static TAGS: LazyLock<Regex> = LazyLock::new(|| re(r"<[^>]*>"));
static SPACE: LazyLock<Regex> = LazyLock::new(|| re(r"\s+"));
static ROOT_ID: LazyLock<Regex> = LazyLock::new(|| re(r"ge-svg-[A-Za-z0-9_-]+"));
static PIN: LazyLock<Regex> = LazyLock::new(|| re(r"(?m)^ARG DRAWIO_VERSION=(\S+)$"));
static VERSION_LINE: LazyLock<Regex> = LazyLock::new(|| re(r"^\d+\.\d+\.\d+$"));

/// Drop what depends on the exporting host: the PNG copies of labels and the fallback text lines.
pub fn normalise(svg: &str) -> String {
    let s = LABEL_COPY.replace_all(svg, "$1");
    // `(.*?)</text>(?=</switch>)` with `.` matching a newline: the first `</text>` that is followed by `</switch>` closes it.
    let mut out = String::with_capacity(s.len());
    let mut at = 0;
    while let Some(m) = FALLBACK_START.find_at(&s, at) {
        let inner_from = m.end();
        let Some(rel) = s[inner_from..].find("</text></switch>") else {
            break;
        };
        let inner = &s[inner_from..inner_from + rel];
        out.push_str(&s[at..m.start()]);
        let no_tags = TAGS.replace_all(inner, "");
        let words = SPACE.replace_all(&no_tags, "");
        out.push_str("</foreignObject><text>");
        out.push_str(&words);
        out.push_str("</text>");
        at = inner_from + rel + "</text>".len();
    }
    out.push_str(&s[at..]);
    ROOT_ID.replace_all(&out, "ge-svg-ID").into_owned()
}

/// One number of an SVG with its place in the text.
#[derive(Debug, Clone, PartialEq)]
struct Num {
    v: f64,
    at: usize,
    end: usize,
}

fn is_word_or_mark(b: u8) -> bool {
    b.is_ascii_alphanumeric() || matches!(b, b'_' | b'#' | b'.')
}

/// Split into the skeleton (numbers replaced by NUL; `rgb()` stays text) and each number with its place in the string. A number is
/// `-?\d+(\.\d+)?` not preceded by a word character, `#` or `.`; `rgb(...)`/`rgba(...)` is taken whole first.
fn tokens(s: &str) -> (String, Vec<Num>) {
    let b = s.as_bytes();
    let mut skeleton = String::with_capacity(s.len());
    let mut nums = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let rest = &s[i..];
        if rest.starts_with("rgb(") || rest.starts_with("rgba(") {
            let open = i + if rest.starts_with("rgba(") { 5 } else { 4 };
            if let Some(close) = s[open..].find(')') {
                skeleton.push_str(&s[i..open + close + 1]);
                i = open + close + 1;
                continue;
            }
        }
        let preceded = i > 0 && is_word_or_mark(b[i - 1]);
        if !preceded {
            let mut j = i;
            if b[j] == b'-' {
                j += 1;
            }
            let digits = j;
            while j < b.len() && b[j].is_ascii_digit() {
                j += 1;
            }
            if j > digits {
                if j + 1 < b.len() && b[j] == b'.' && b[j + 1].is_ascii_digit() {
                    j += 1;
                    while j < b.len() && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                nums.push(Num {
                    v: s[i..j].parse().unwrap_or(f64::NAN),
                    at: i,
                    end: j,
                });
                skeleton.push('\u{0}');
                i = j;
                continue;
            }
        }
        let ch = rest.chars().next().unwrap_or(' ');
        skeleton.push(ch);
        i += ch.len_utf8();
    }
    (skeleton, nums)
}

/// Whether the number at `at` is an x coordinate: an x-like attribute, `margin-left`, or the x of a path command.
fn is_x(s: &str, at: usize, end: usize) -> bool {
    if s.as_bytes().get(end) == Some(&b'%') {
        return false; // x="50%" is a position in the viewport, not a coordinate
    }
    let before = &s[..at];
    for name in ["x", "cx", "x1", "x2"] {
        if let Some(head) = before.strip_suffix(&format!("{name}=\"")) {
            let prev = head.chars().next_back();
            if prev.is_none_or(|c| c.is_whitespace() || c == '"' || c == '<') {
                return true;
            }
        }
    }
    if before.ends_with("margin-left: ") {
        return true;
    }
    let Some(d) = before.rfind(" d=\"") else {
        return false;
    };
    if before[d + 4..].contains('"') {
        return false;
    }
    let path = &before[d + 4..];
    let Some(letter_at) = path.rfind(|c: char| c.is_ascii_alphabetic()) else {
        return false;
    };
    let letter = path[letter_at..].chars().next().unwrap_or('M').to_ascii_uppercase();
    let index = path[letter_at + 1..]
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|t| !t.is_empty())
        .count();
    match letter {
        'H' => true,
        'V' | 'Z' => false,
        'A' => index % 7 == 5,
        _ => index % 2 == 0, // M L T Q C S: x, y pairs
    }
}

fn clip(skeleton: &str, i: usize) -> String {
    let chars: Vec<char> = skeleton.chars().collect();
    let from = i.saturating_sub(40);
    let to = (i + 60).min(chars.len());
    chars[from.min(chars.len())..to]
        .iter()
        .map(|&c| if c == '\u{0}' { '#' } else { c })
        .collect()
}

/// Whether two already normalised SVGs are the same diagram, up to the host's fonts (see the module doc). `None`, or why not.
pub fn differs(a: &str, b: &str, tolerance: f64) -> Option<String> {
    let (xs_skel, xn) = tokens(a);
    let (ys_skel, yn) = tokens(b);
    if xs_skel != ys_skel || xn.len() != yn.len() {
        let (xc, yc): (Vec<char>, Vec<char>) = (xs_skel.chars().collect(), ys_skel.chars().collect());
        let mut i = 0;
        while i < xc.len() && yc.get(i) == Some(&xc[i]) {
            i += 1;
        }
        return Some(format!(
            "markup differs near \"{}\" (export) against \"{}\" (committed)",
            clip(&xs_skel, i),
            clip(&ys_skel, i)
        ));
    }
    let svg_at = a.find("<svg").map(|n| n as i64).unwrap_or(-1);
    let root_end = a[svg_at.max(0) as usize..]
        .find('>')
        .map(|n| (n as i64) + svg_at.max(0))
        .unwrap_or(-1);
    let mut xs: Vec<(usize, f64)> = Vec::new();
    for k in 0..xn.len() {
        let (p, q) = (xn[k].v, yn[k].v);
        let at = xn[k].at as i64;
        if at > 0 && at < root_end && at > svg_at {
            if (p - q).abs() > tolerance {
                return Some(format!(
                    "the root size is {} in the export and {} in the committed file, more than {} px apart",
                    js_show(p),
                    js_show(q),
                    js_show(tolerance)
                ));
            }
        } else if is_x(a, xn[k].at, xn[k].end) {
            xs.push((k, p - q));
        } else if p != q {
            return Some(format!(
                "number {} (not an x coordinate) is {} in the export and {} in the committed file",
                k + 1,
                js_show(p),
                js_show(q)
            ));
        }
    }
    // The shared shift is the delta most x coordinates have (a tie goes to no shift), so the odd one out is the coordinate that broke it.
    let mut count: Vec<(f64, usize)> = Vec::new();
    for (_, d) in &xs {
        match count.iter_mut().find(|(v, _)| v == d) {
            Some(c) => c.1 += 1,
            None => count.push((*d, 1)),
        }
    }
    count.sort_by(|m, n| {
        n.1.cmp(&m.1)
            .then_with(|| m.0.abs().partial_cmp(&n.0.abs()).unwrap_or(std::cmp::Ordering::Equal))
    });
    let t = count.first().map_or(0.0, |c| c.0);
    if t.abs() > tolerance {
        return Some(format!(
            "x coordinates moved by {} px, more than {}",
            js_show(t),
            js_show(tolerance)
        ));
    }
    if let Some((k, _)) = xs.iter().find(|(_, d)| *d != t) {
        let at = xn[*k].at;
        let from = a[..at].char_indices().rev().nth(29).map_or(0, |(i, _)| i);
        let after = SPACE.replace_all(&a[from..at], " ");
        return Some(format!(
            "x coordinate {} (after \"{after}\") is {} in the export and {} in the committed file, but the other x coordinates differ by {} px: this one moved on its own, not the host's fonts",
            k + 1,
            js_show(xn[*k].v),
            js_show(yn[*k].v),
            js_show(t)
        ));
    }
    None
}

fn dir_of(path: &str) -> &str {
    path.rfind('/').map_or(".", |i| &path[..i])
}

fn stem_of(path: &str) -> &str {
    let name = path.rsplit('/').next().unwrap_or(path);
    name.strip_suffix(".drawio").unwrap_or(name)
}

fn export_dir(dir: &str) -> Option<&'static str> {
    EXPORT_DIRS.iter().find(|(d, _)| *d == dir).map(|(_, v)| *v)
}

/// The committed export of a source: the table's folder, else `<dir>/svg/<name>.svg`. `None` only for a folder declared in
/// [`NO_EXPORT`]; any other source gets a path, and the caller reports a missing file as an error ("not measured", never a note).
pub fn committed_svg(drawio: &str) -> Option<String> {
    let dir = dir_of(drawio);
    if NO_EXPORT.contains(&dir) {
        return None;
    }
    let svg_dir = export_dir(dir).map_or_else(|| format!("{dir}/svg"), str::to_string);
    Some(format!("{svg_dir}/{}.svg", stem_of(drawio)))
}

/// The command that regenerates a source's committed export.
pub fn regenerate(drawio: &str, files: &BTreeSet<String>) -> String {
    let dir = dir_of(drawio);
    let name = stem_of(drawio);
    if dir == "docs/images/src/drawio" {
        return format!(
            r#"out=$(mktemp -d) && diagrams/scripts/export-diagrams.sh "$PWD/{dir}" "$out" {name} && cp "$out/svg/{name}.svg" docs/images/{name}.svg"#
        );
    }
    if let Some(rest) = dir.strip_prefix("apps/")
        && let Some((app, inner)) = rest.split_once('/')
    {
        let app = format!("apps/{app}");
        if files.contains(&format!("{app}/scripts/export-diagrams.sh")) {
            let svg_dir = export_dir(dir).map_or_else(|| format!("{dir}/svg"), str::to_string);
            let out_full = svg_dir[app.len() + 1..].to_string();
            let out = out_full.strip_suffix("/svg").unwrap_or(&out_full);
            return format!("(cd {app} && scripts/export-diagrams.sh {inner} {out} {name})");
        }
    }
    format!("diagrams/scripts/export-diagrams.sh   (adapt: copy it into the app's scripts/ as the other apps do, then run it for {name})")
}

/// The pinned draw.io version: the Dockerfile's `ARG`, the single source.
pub fn pinned_version(root: &Path) -> Result<String, String> {
    let text = std::fs::read_to_string(root.join("ci-image/Dockerfile")).map_err(|e| format!("ci-image/Dockerfile cannot be read: {e}"))?;
    PIN.captures(&text)
        .map(|c| c[1].to_string())
        .ok_or_else(|| "ci-image/Dockerfile has no ARG DRAWIO_VERSION".to_string())
}

/// What a child process did.
pub struct Ran {
    /// Its exit code (`None`: it did not start or was killed).
    pub code: Option<i32>,
    /// What it printed.
    pub stdout: String,
    /// What it printed on its error stream.
    pub stderr: String,
    /// Why it could not start, when it could not.
    pub error: Option<String>,
    /// How long it took.
    pub ms: u128,
}

/// The processes the check starts: the one port a test replaces.
pub trait Runtime {
    /// `git ls-files -z` of the repository.
    fn tracked_files(&self, root: &Path) -> Result<String, String>;
    /// Whether `xvfb-run` is installed.
    fn has_xvfb(&self) -> bool;
    /// Runs a program and waits.
    fn run(&self, program: &str, args: &[String]) -> Ran;
}

/// The real processes.
pub struct Real;

impl Runtime for Real {
    fn tracked_files(&self, root: &Path) -> Result<String, String> {
        let mut cmd = crate::git_env::git();
        cmd.arg("-C").arg(root).args(["ls-files", "-z"]);
        let out = run_bounded(cmd, Limits::hang_guarded().max_output(1 << 28)).map_err(|e| format!("git cannot run: {e}"))?;
        if !matches!(out.outcome, Outcome::Exited(s) if s.success()) {
            return Err(format!("git ls-files failed: {}", out.stderr().shown().trim()));
        }
        Ok(out.stdout().text()?)
    }

    fn has_xvfb(&self) -> bool {
        let mut cmd = proc_command("sh");
        cmd.args(["-c", "command -v xvfb-run"]);
        let asked = run_bounded(cmd, Limits::hang_guarded());
        // It either ended by itself, or there is no answer.
        let asked = asked.map_err(|e| e.to_string()).and_then(|o| match o.outcome {
            Outcome::Exited(s) => Ok(s.success()),
            other => Err(format!("the question did not end by itself ({other:?})")),
        });
        crate::log_text::or_warn(
            asked,
            "svg-drift: whether xvfb-run is installed is not known, so draw.io starts without it",
        )
        .unwrap_or(false)
    }

    fn run(&self, program: &str, args: &[String]) -> Ran {
        let started = Instant::now();
        let mut cmd = proc_command(program);
        cmd.args(args);
        let limits = Limits::hang_guarded().stall(EXPORT_STALL).max_output(1 << 28);
        let ms = |s: Instant| s.elapsed().as_millis();
        match run_bounded(cmd, limits) {
            Ok(o) => Ran {
                code: match o.outcome {
                    Outcome::Exited(s) => s.code(),
                    _ => None,
                },
                stdout: o.stdout().shown(),
                stderr: o.stderr().shown(),
                // A good end is compared with what was expected, so a part of it is no answer.
                error: match (o.success(), o.stdout().text(), o.stderr().text()) {
                    (true, Err(cut), _) | (true, _, Err(cut)) => Some(cut.to_string()),
                    _ => None,
                },
                ms: ms(started),
            },
            Err(e) => Ran {
                code: None,
                stdout: String::new(),
                stderr: String::new(),
                error: Some(match e {
                    RunError::NotFound(_) => "ENOENT".to_string(),
                    RunError::PermissionDenied(_) => "EACCES".to_string(),
                    other => other.to_string(),
                }),
                ms: ms(started),
            },
        }
    }
}

/// What a run needs besides the repository.
pub struct Settings {
    /// The repository.
    pub root: PathBuf,
    /// The draw.io command.
    pub drawio: String,
    /// Only list the sources.
    pub list: bool,
    /// Leave the exports in this folder (under the source folder's path).
    pub keep: Option<PathBuf>,
    /// Whether `DISPLAY` is set.
    pub display: bool,
    /// Where scratch folders go (`SVG_DRIFT_TMP`, else the tool's own state folder of the repository).
    pub tmp: PathBuf,
}

fn err_line(file: &str, msg: &str) -> String {
    if file.is_empty() {
        format!("::error::{msg}")
    } else {
        format!("::error file={file}::{msg}")
    }
}

/// Runs draw.io headless; under `xvfb-run -a` when `via_xvfb`.
fn drawio_run(rt: &dyn Runtime, drawio: &str, args: &[String], via_xvfb: bool) -> (Ran, String) {
    let (program, rest): (&str, Vec<String>) = if via_xvfb {
        (
            "xvfb-run",
            ["-a".to_string(), drawio.to_string()]
                .into_iter()
                .chain(args.iter().cloned())
                .collect(),
        )
    } else {
        (drawio, args.to_vec())
    };
    let cmd = std::iter::once(program.to_string())
        .chain(rest.iter().cloned())
        .collect::<Vec<_>>()
        .join(" ");
    (rt.run(program, &rest), cmd)
}

/// The check. Every line it prints goes through `out` as it happens (an export takes minutes); the exit code is the verdict.
pub fn check(rt: &dyn Runtime, s: &Settings, out: &mut dyn FnMut(&str)) -> Exit {
    let tracked = match rt.tracked_files(&s.root) {
        Ok(t) => t,
        Err(e) => {
            out(&err_line(
                "",
                &format!("svg-drift: the tracked files cannot be listed: {e}. Next step: run it inside the repository."),
            ));
            return Exit::Failure;
        }
    };
    let files: BTreeSet<String> = tracked.split('\0').filter(|f| !f.is_empty()).map(str::to_string).collect();
    let sources: Vec<&String> = files.iter().filter(|f| f.ends_with(".drawio")).collect();
    let mut checked: Vec<(String, String)> = Vec::new();
    let mut exempt = 0;
    let mut missing = 0;
    for src in &sources {
        match committed_svg(src) {
            None => exempt += 1,
            Some(svg) if files.contains(&svg) => checked.push(((*src).clone(), svg)),
            Some(svg) => {
                missing += 1;
                out(&err_line(
                    src,
                    &format!(
                        "svg-drift: {src} has no committed {svg}, so its export was not measured. Fix: {} and commit the SVG, or, if the SVGs live elsewhere, declare the folder in EXPORT_DIRS (tools/paddock-dev/src/svg_drift.rs); a source without an export on purpose goes in NO_EXPORT.",
                        regenerate(src, &files)
                    ),
                ));
            }
        }
    }
    out(&format!(
        "svg-drift: {} .drawio sources, {} with a committed SVG, {exempt} declared without one, {missing} missing",
        sources.len(),
        checked.len()
    ));
    if s.list {
        // ER-33: a source whose export was not measured is not a clean list (the script exited 0 after printing the errors).
        return if missing > 0 { Exit::Failure } else { Exit::Ok };
    }
    if checked.is_empty() {
        out(&err_line(
            "",
            "svg-drift: no .drawio source has a committed SVG, so the check saw nothing (ER-33). Fix: the layout is <dir>/svg/<name>.svg; see diagrams/README.md.",
        ));
        return Exit::Failure;
    }

    // Precondition (ER-33): the tool exists and is the pinned version.
    let via_xvfb = !s.display && rt.has_xvfb();
    let want = match pinned_version(&s.root) {
        Ok(w) => w,
        Err(e) => {
            out(&err_line(
                "ci-image/Dockerfile",
                &format!("svg-drift: {e}. Fix: restore the pin line."),
            ));
            return Exit::Failure;
        }
    };
    let (v, _) = drawio_run(rt, &s.drawio, &["--version".to_string(), "--no-sandbox".to_string()], via_xvfb);
    // Electron prints D-Bus noise around the version, so take the last line that is one.
    let got = format!("{}\n{}", v.stdout, v.stderr)
        .split('\n')
        .map(str::trim)
        .rfind(|l| VERSION_LINE.is_match(l))
        .unwrap_or("")
        .to_string();
    if v.error.is_some() || v.code != Some(0) || got != want {
        let what = match &v.error {
            Some(e) => format!("not runnable ({e})"),
            None => format!("'{got}' (exit {})", v.code.map_or("null".to_string(), |c| c.to_string())),
        };
        out(&err_line(
            "ci-image/Dockerfile",
            &format!(
                "svg-drift: draw.io '{}' is {what}, the pin is {want}. Fix: use the CI image built with DRAWIO_VERSION={want} (ci-image/README.md), or set DRAWIO to that version of draw.io desktop.",
                s.drawio
            ),
        ));
        return Exit::Failure;
    }

    let scratch = match std::fs::create_dir_all(&s.tmp).map_err(|e| e.to_string()).and_then(|()| {
        tempfile::Builder::new()
            .prefix("svg-drift-")
            .tempdir_in(&s.tmp)
            .map_err(|e| e.to_string())
    }) {
        Ok(d) => d,
        Err(e) => {
            out(&err_line(
                "",
                &format!(
                    "svg-drift: a scratch folder cannot be made in {}: {e}. Fix: set SVG_DRIFT_TMP to a writable folder.",
                    s.tmp.display()
                ),
            ));
            return Exit::Failure;
        }
    };
    let mut drifted = missing;
    let mut same = 0;
    let dirs: Vec<&str> = {
        let mut seen: Vec<&str> = Vec::new();
        for (src, _) in &checked {
            let d = dir_of(src);
            if !seen.contains(&d) {
                seen.push(d);
            }
        }
        seen
    };
    for (n, dir) in dirs.iter().enumerate() {
        let target = match &s.keep {
            Some(k) => k.join(dir),
            None => scratch.path().join(n.to_string()),
        };
        if let Err(e) = std::fs::create_dir_all(&target) {
            out(&err_line(dir, &format!("svg-drift: {} cannot be made: {e}.", target.display())));
            return Exit::Failure;
        }
        let mut args: Vec<String> = EXPORT_ARGS.iter().map(ToString::to_string).collect();
        args.extend([
            "--output".to_string(),
            target.display().to_string(),
            s.root.join(dir).display().to_string(),
            "--no-sandbox".to_string(),
        ]);
        let (r, cmd) = drawio_run(rt, &s.drawio, &args, via_xvfb);
        let status = r.code.map_or("null".to_string(), |c| c.to_string());
        out(&format!("svg-drift: exported {dir} in {} ms (exit {status})", r.ms));
        if r.code != Some(0) {
            let tail = {
                let t = r.stderr.trim();
                let lines: Vec<&str> = t.split('\n').collect();
                lines[lines.len().saturating_sub(3)..].join(" | ")
            };
            out(&err_line(
                dir,
                &format!(
                    "svg-drift: draw.io failed on {dir} (exit {status}). Command: {cmd}. Tail of stderr: {tail}. Fix: open the diagram in draw.io and export it by hand to see the error."
                ),
            ));
            return Exit::Failure;
        }
        let made: BTreeSet<String> = match crate::look::listing(&target) {
            Ok(all) => all.iter().map(|e| e.file_name().to_string_lossy().into_owned()).collect(),
            Err(e) => {
                out(&err_line(
                    dir,
                    &format!(
                        "svg-drift: what draw.io wrote for {dir} is not known: {} cannot be read: {e}. Fix: {}.",
                        target.display(),
                        match &s.keep {
                            Some(_) => "make the folder of --keep readable, or name another one",
                            // The scratch folder is gone when this is read.
                            None => "set SVG_DRIFT_TMP to another folder and run it again",
                        }
                    ),
                ));
                return Exit::Failure;
            }
        };
        for (src, svg) in checked.iter().filter(|(src, _)| dir_of(src) == *dir) {
            let name = format!("{}.svg", stem_of(src));
            if !made.contains(&name) {
                out(&err_line(
                    src,
                    &format!("svg-drift: draw.io wrote no {name} for {src}. Fix: open it in draw.io; it may be empty or invalid."),
                ));
                drifted += 1;
                continue;
            }
            let read = |p: &Path| std::fs::read_to_string(p);
            let (fresh, committed) = match (read(&target.join(&name)), read(&s.root.join(svg))) {
                (Ok(a), Ok(b)) => (normalise(&a), normalise(&b)),
                (Err(e), _) | (_, Err(e)) => {
                    out(&err_line(
                        svg,
                        &format!("svg-drift: {svg} or its fresh export cannot be read: {e}."),
                    ));
                    drifted += 1;
                    continue;
                }
            };
            match differs(&fresh, &committed, ROOT_TOLERANCE) {
                Some(why) => {
                    drifted += 1;
                    out(&err_line(
                        svg,
                        &format!(
                            "{svg} differs from a fresh export of {src}: {why}. The SVG is generated (ER-40), never hand-edited: change the .drawio and regenerate with {}, then commit both.",
                            regenerate(src, &files)
                        ),
                    ));
                }
                None => same += 1,
            }
        }
    }
    out(&format!(
        "svg-drift: {same} up to date, {drifted} drifted (draw.io {want}, {}, root and sideways translation tolerance {} px)",
        if via_xvfb { "xvfb" } else { "display" },
        js_show(ROOT_TOLERANCE)
    ));
    if drifted > 0 { Exit::Failure } else { Exit::Ok }
}

/// Arguments of `svg-drift`.
#[derive(Args)]
pub struct SvgDriftArgs {
    /// The repository (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<PathBuf>,
    /// The draw.io command (default: `DRAWIO`, else `drawio`).
    #[arg(long)]
    drawio: Option<String>,
    /// Only list the sources and their exports.
    #[arg(long)]
    list: bool,
    /// Leave the exports in this folder, under each source folder's path.
    #[arg(long)]
    keep: Option<PathBuf>,
}

/// `svg-drift`.
pub fn command(a: &SvgDriftArgs) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(a.root.as_deref())?;
    let drawio = a
        .drawio
        .clone()
        .or_else(|| crate::process_env::var("DRAWIO").filter(|v| !v.is_empty()))
        .unwrap_or_else(|| "drawio".to_string());
    let tmp = crate::process_env::var("SVG_DRIFT_TMP").filter(|v| !v.is_empty()).map_or_else(
        || {
            crate::git::state_dir(
                crate::kept_names::For::NothingKept("one tempfile folder per run, removed on every exit; `SVG_DRIFT_TMP` replaces it"),
                &root,
            )
            .join("svg-drift")
        },
        PathBuf::from,
    );
    let settings = Settings {
        root,
        drawio,
        list: a.list,
        keep: a.keep.clone(),
        display: crate::process_env::var("DISPLAY").is_some_and(|d| !d.is_empty()),
        tmp,
    };
    let exit = check(&Real, &settings, &mut |l| println!("{l}"));
    Ok(Report::new(serde_json::json!({ "exit": exit.code() }), String::new()).with_exit(exit))
}
