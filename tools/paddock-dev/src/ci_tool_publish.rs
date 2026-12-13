//! `dev ci tool-publish`: the writer of the tool packages (ADR 0022 section 3.3 R0b, ADR 0126; user decision 379: the port of
//! `conformance/ci/dev-tool-publish.sh`, whose twin is deleted). One mechanism for every tool of `tools/` that has an `inputs.txt`
//! (`paddock-dev`, `throttle`, `devkit`): the file is `<package base>/<tool>/<hash>/<tool>-<target>[.exe]` plus the same name with
//! `.sha256`, uploaded binary first and checksum last (a reader treats the checksum as "complete"), where `<hash>` is
//! [`input_hash::compute_for`] over `tools/<tool>/inputs.txt`.
//!
//! Two modes, as the script had:
//!
//!  - `main` (`dev-tool.yml` on main): builds the tool release-mode in a fresh folder, checks it, and uploads it to the main store with
//!    `PUBLISH_TOKEN`. Every refusal is one `::error::dev-tool:` line and exit 1.
//!  - `ci-tier --file <tool>` (a train's prebuild job): uploads the tool the job holds to the CI tier with `CI_PUBLISH_TOKEN`, builds
//!    nothing, writes only for a `train/*` ref, never writes the main store, and never fails the job: one `::warning::` and one
//!    `dev-tool-prebuild: published <state>` line, exit 0.
//!
//! The network is the [`Wire`] port: the real adapter is one `curl` per request with the token in its standard-input config (never an
//! argument, curl_config), a test drives the same code against a fake server. `PUT` goes through `--upload-file` (Gitea answers 500 to a
//! body curl labelled as a form, run 7769).

use crate::curl_config;
use crate::input_hash::{self, Real};
use clap::{Args, ValueEnum};
use paddock_ci_config::settings::{PADDOCK_DEV_CI_PACKAGES, PADDOCK_DEV_HASH, PADDOCK_DEV_PACKAGES, PADDOCK_DEV_TOKEN};
use paddock_proc::Limits;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The main store (the generic package registry of `paddock-build-inputs`).
pub const MAIN_STORE: &str = "https://dev.decryptology.net/api/packages/paddock-build-inputs/generic";
/// The CI tier (the generic package registry of `paddock-build-ci`).
pub const CI_TIER: &str = "https://dev.decryptology.net/api/packages/paddock-build-ci/generic";

/// Which store this run writes.
#[derive(Clone, Copy, PartialEq, Eq, Debug, ValueEnum)]
pub enum Mode {
    /// Build and publish to the main store (a run on main).
    Main,
    /// Publish a held tool to the CI tier (a train's prebuild job); never fails.
    CiTier,
}

/// `dev ci tool-publish`.
#[derive(Args)]
pub struct PublishArgs {
    /// The tool: the folder name below `tools/` (`paddock-dev`, `throttle`, `devkit`).
    #[arg(long, default_value = "paddock-dev")]
    pub tool: String,
    /// Which store to write.
    #[arg(long, value_enum, default_value = "main")]
    pub mode: Mode,
    /// The tool file to upload (`ci-tier` only; `main` builds its own).
    #[arg(long)]
    pub file: Option<PathBuf>,
}

/// One HTTP verb of the port.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Verb {
    /// Read; the body goes to the `out` file.
    Get,
    /// Upload the file (`-T`).
    Put,
    /// Delete a version.
    Delete,
}

/// The network the writer uses: the HTTP status of one request (0 when none came), the body written to `out`.
pub trait Wire {
    /// `verb url` with `token` as `Authorization: token <token>`, sending `body` for a PUT, the answer into `out`.
    fn request(&self, verb: Verb, url: &str, token: &str, body: Option<&Path>, out: &Path, max_secs: u64) -> u16;
}

/// The real adapter: one `curl`, everything (the token included) on its standard input.
pub struct Curl;

impl Curl {
    /// The curl config of one request; every value goes through [`curl_config`].
    pub fn config(verb: Verb, url: &str, token: &str, body: Option<&Path>, out: &Path, max_secs: u64) -> String {
        let mut c = curl_config::line("url", url);
        if !token.is_empty() {
            c.push_str(&curl_config::line("header", &format!("Authorization: token {token}")));
        }
        match verb {
            Verb::Get => {}
            Verb::Put => {
                if let Some(b) = body {
                    c.push_str(&curl_config::line("upload-file", &b.to_string_lossy()));
                }
            }
            Verb::Delete => c.push_str(&curl_config::line("request", "DELETE")),
        }
        c.push_str(&curl_config::line("output", &out.to_string_lossy()));
        c.push_str(&curl_config::line("write-out", "%{http_code}"));
        c.push_str(&curl_config::line("connect-timeout", "10"));
        c.push_str(&curl_config::line("max-time", &max_secs.to_string()));
        c
    }
}

impl Wire for Curl {
    fn request(&self, verb: Verb, url: &str, token: &str, body: Option<&Path>, out: &Path, max_secs: u64) -> u16 {
        if url.contains(['\n', '\r']) || token.contains(['\n', '\r']) {
            return 0;
        }
        let mut cmd = paddock_proc::command("curl");
        cmd.args(["-q", "-sS", "-K", "-"]);
        let cfg = Curl::config(verb, url, token, body, out, max_secs);
        match paddock_proc::run_bounded_with_input(cmd, cfg.into_bytes(), Limits::new(Duration::from_secs(max_secs + 30))) {
            Ok(o) if o.success() => o.stdout_text().trim().parse().unwrap_or(0),
            _ => 0,
        }
    }
}

/// What one upload ended as.
#[derive(Debug, PartialEq, Eq)]
pub enum Outcome {
    /// Uploaded (or completed).
    Published,
    /// Nothing to do, with the store that holds it.
    Already(&'static str),
    /// Refused or failed: the outcome state and the message with its next step.
    Failed(String, String),
}

/// Where a tool's files go and what they are.
pub struct Entry<'a> {
    /// The package base URL.
    pub base: &'a str,
    /// The tool (the package name).
    pub tool: &'a str,
    /// The input hash (the version).
    pub hash: &'a str,
    /// The binary's file name in the package.
    pub name: &'a str,
    /// A folder the writer owns: it holds `<name>` and `<name>.sha256` and receives the answers.
    pub work: &'a Path,
}

impl Entry<'_> {
    fn url(&self, file: &str) -> String {
        format!("{}/{}/{}/{file}", self.base.trim_end_matches('/'), self.tool, self.hash)
    }
}

fn sha_of(path: &Path) -> Option<Vec<u8>> {
    std::fs::read(path).ok()
}

/// Whether the stored `file` is byte for byte the one in the work folder (its status in the second place).
fn same_as_stored(w: &dyn Wire, e: &Entry, token: &str, file: &str) -> (bool, u16) {
    let stored = e.work.join("stored");
    let code = w.request(Verb::Get, &e.url(file), token, None, &stored, 300);
    (code == 200 && sha_of(&stored) == sha_of(&e.work.join(file)), code)
}

fn put(w: &dyn Wire, e: &Entry, token: &str, file: &str) -> u16 {
    w.request(
        Verb::Put,
        &e.url(file),
        token,
        Some(&e.work.join(file)),
        &e.work.join("put.out"),
        300,
    )
}

fn put_text(e: &Entry) -> String {
    let t = std::fs::read_to_string(e.work.join("put.out")).unwrap_or_default();
    t.chars().take(200).collect::<String>().replace('\n', " ")
}

/// Uploads `<name>` then `<name>.sha256` (both in `e.work`) with `token`. A `409` (the file exists) counts only when the stored file
/// is the one in the work folder, so a checksum is never paired with a binary it does not describe. In `CiTier` mode a stored binary
/// that differs and has no checksum is a half entry no reader uses: the version is deleted and uploaded again.
pub fn upload(w: &dyn Wire, e: &Entry, token: &str, mode: Mode, notes: &mut Vec<String>) -> Outcome {
    let sha = format!("{}.sha256", e.name);
    let fail = |state: String, msg: String| Outcome::Failed(state, msg);
    match put(w, e, token, e.name) {
        201 | 200 => {}
        409 => {
            let (same, scode) = same_as_stored(w, e, token, e.name);
            if same {
                notes.push(format!("::notice::dev-tool: {} already exists under {} and is identical (another run, or a half entry, left it); completing it.", e.name, e.hash));
            } else if mode == Mode::Main {
                return if scode == 200 {
                    fail(
                        "failed: differs".into(),
                        format!(
                            "{} already exists under {} and differs from the one this job built (another toolchain or a half-finished run): not publishing a checksum for it. Delete the version {} from the package {}, then run again.",
                            e.name, e.hash, e.hash, e.tool
                        ),
                    )
                } else {
                    fail(
                        "failed: unreadable".into(),
                        format!(
                            "{} already exists under {} but reading it back failed (HTTP {scode}), so it cannot be checked.",
                            e.name, e.hash
                        ),
                    )
                };
            } else {
                let code = w.request(Verb::Get, &e.url(&sha), token, None, &e.work.join("sha.out"), 300);
                if code == 200 {
                    return fail(
                        "failed: a complete entry differs".into(),
                        format!(
                            "{} under {} differs from this job's tool and its checksum exists: a complete entry is never replaced. Next step: if the stored one is wrong, delete the version {} from {} in paddock-build-ci by hand.",
                            e.name, e.hash, e.hash, e.tool
                        ),
                    );
                }
                let del = w.request(
                    Verb::Delete,
                    &format!("{}/{}/{}", e.base.trim_end_matches('/'), e.tool, e.hash),
                    token,
                    None,
                    &e.work.join("del.out"),
                    300,
                );
                if del != 200 && del != 204 {
                    return fail(
                        format!("failed: HTTP {del} on delete"),
                        format!(
                            "the half entry {} could not be deleted (HTTP {del}). Next step: delete the version {} from {} in paddock-build-ci by hand.",
                            e.hash, e.hash, e.tool
                        ),
                    );
                }
                let again = put(w, e, token, e.name);
                if again != 201 && again != 200 {
                    return fail(
                        format!("failed: HTTP {again}"),
                        format!(
                            "upload of {} failed (HTTP {again}) after deleting the half entry {}.",
                            e.name, e.hash
                        ),
                    );
                }
            }
        }
        code => {
            return fail(
                format!("failed: HTTP {code}"),
                format!(
                    "upload of {} failed (HTTP {code}: {}). 401 or 403: the token lacks write:package; 404: the package owner in the base URL is wrong; 5xx: the server's own text is in the parentheses.",
                    e.name,
                    put_text(e)
                ),
            );
        }
    }
    match put(w, e, token, &sha) {
        201 | 200 => {}
        409 => {
            if same_as_stored(w, e, token, &sha).0 {
                notes.push(format!(
                    "::notice::dev-tool: {sha} already exists under {} and is identical.",
                    e.hash
                ));
            } else if mode == Mode::Main {
                return fail(
                    "failed: the checksum differs".into(),
                    format!(
                        "{sha} already exists under {} and differs from the one this job built: not replaced. Delete the version {} from the package {}, then run again.",
                        e.hash, e.hash, e.tool
                    ),
                );
            } else {
                return fail(
                    "failed: the checksum differs".into(),
                    format!(
                        "{sha} under {} differs from this job's: not replaced. Next step: delete the version {} from {} in paddock-build-ci by hand if the stored one is wrong.",
                        e.hash, e.hash, e.tool
                    ),
                );
            }
        }
        code => {
            return fail(
                format!("failed: HTTP {code}"),
                format!(
                    "upload of {sha} failed (HTTP {code}); the binary is stored without its checksum, which no reader uses, and the next run completes it."
                ),
            );
        }
    }
    Outcome::Published
}

/// The target triple of the compiler (`host:` of `rustc -vV`) and its release.
fn host_of(vv: &str) -> (String, String) {
    let pick = |k: &str| vv.lines().find_map(|l| l.strip_prefix(k)).unwrap_or("").trim().to_string();
    (pick("host: "), pick("release: "))
}

fn exe_suffix() -> &'static str {
    if cfg!(windows) { ".exe" } else { "" }
}

fn sha256_hex(bytes: &[u8]) -> String {
    use sha2::{Digest, Sha256};
    input_hash::hex(&Sha256::digest(bytes))
}

/// The files of a tool in a work folder: the binary under its package name and the checksum file (`<sum>  <name>`).
fn stage(work: &Path, from: &Path, name: &str) -> Result<String, String> {
    let bytes = std::fs::read(from).map_err(|e| format!("{} cannot be read: {e}", from.display()))?;
    std::fs::write(work.join(name), &bytes).map_err(|e| format!("cannot stage {name}: {e}"))?;
    let sum = sha256_hex(&bytes);
    std::fs::write(work.join(format!("{name}.sha256")), format!("{sum}  {name}\n"))
        .map_err(|e| format!("cannot stage the checksum: {e}"))?;
    Ok(sum)
}

/// A tool name is a folder name below `tools/`: letters, digits and dashes.
fn valid_tool(t: &str) -> bool {
    !t.is_empty() && t.chars().all(|c| c.is_ascii_alphanumeric() || c == '-')
}

/// `dev ci tool-publish`: the exit code. `wire` is the network, `env` the process environment.
pub fn run(a: &PublishArgs, wire: &dyn Wire, env: &dyn Fn(&str) -> Option<String>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let cwd = std::env::current_dir().unwrap_or_default();
    match a.mode {
        Mode::Main => main_mode(a, wire, env, &cwd, out, err),
        Mode::CiTier => ci_tier(a, wire, env, &cwd, out),
    }
}

fn summary(env: &dyn Fn(&str) -> Option<String>, line: &str) {
    if let Some(p) = env("GITHUB_STEP_SUMMARY").filter(|p| !p.is_empty())
        && let Ok(mut f) = std::fs::OpenOptions::new().append(true).create(true).open(p)
    {
        let _ = writeln!(f, "{line}");
    }
}

/// The hash of `tool` for the checkout at `root`, and whether its inputs are clean.
fn hash_of(root: &Path, tool: &str, env: &dyn Fn(&str) -> Option<String>) -> Result<(String, bool), String> {
    let vars: Vec<(String, String)> = crate::process_env::vars().collect();
    input_hash::compute_for(&Real, env, &vars, root, &format!("tools/{tool}"))
        .map(|h| (h.hash, !h.dirty))
        .map_err(|e| e.text().to_string())
}

fn repo_root(cwd: &Path) -> Result<PathBuf, String> {
    use input_hash::Exec;
    Real.run("git", &["rev-parse", "--show-toplevel"], cwd, None)
        .map(|s| PathBuf::from(s.trim()))
        .map_err(|e| e.text().to_string())
}

fn rustc_vv(root: &Path) -> Result<String, String> {
    use input_hash::Exec;
    Real.run("rustc", &["-vV"], root, None).map_err(|e| e.text().to_string())
}

fn main_mode(
    a: &PublishArgs,
    wire: &dyn Wire,
    env: &dyn Fn(&str) -> Option<String>,
    cwd: &Path,
    out: &mut dyn Write,
    err: &mut dyn Write,
) -> i32 {
    let mut bad = |msg: String| {
        let _ = writeln!(err, "::error::dev-tool: {msg}");
        1
    };
    if !valid_tool(&a.tool) {
        return bad(format!(
            "{:?} is not a tool name (letters, digits and dashes). Next step: pass a folder name below tools/.",
            a.tool
        ));
    }
    let Some(token) = env("PUBLISH_TOKEN").filter(|t| !t.is_empty()) else {
        return bad(
            "no write token. Create the Gitea secret DEV_TOOL_PUBLISH_TOKEN (a token with write:package, ADR 0022 section 3.3);".into(),
        );
    };
    let base = env(PADDOCK_DEV_PACKAGES.name)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| MAIN_STORE.to_string());
    let root = match repo_root(cwd) {
        Ok(r) => r,
        Err(e) => return bad(format!("not in a git checkout: {e}")),
    };
    let (hash, clean) = match hash_of(&root, &a.tool, env) {
        Ok(h) => h,
        Err(e) => return bad(format!("no hash for {}: {e}", a.tool)),
    };
    if !clean {
        return bad("the tool's inputs have uncommitted changes in this checkout, so HEAD's hash does not describe them.".into());
    }
    let vv = match rustc_vv(&root) {
        Ok(v) => v,
        Err(e) => return bad(format!("rustc -vV failed: {e}")),
    };
    let (host, release) = host_of(&vv);
    let name = format!("{}-{host}{}", a.tool, exe_suffix());
    let _ = writeln!(out, "dev-tool: hash {hash}, target {host}, {release}");
    let work = match tempfile::tempdir() {
        Ok(w) => w,
        Err(e) => return bad(format!("no work folder: {e}")),
    };
    let entry = Entry {
        base: &base,
        tool: &a.tool,
        hash: &hash,
        name: &name,
        work: work.path(),
    };
    let code = wire.request(
        Verb::Get,
        &entry.url(&format!("{name}.sha256")),
        &token,
        None,
        &work.path().join("probe"),
        300,
    );
    match code {
        200 => {
            let _ = writeln!(out, "::notice::dev-tool: {name} is already published for {hash}; nothing to do.");
            summary(env, &format!("- {name} for `{hash}`: already published, skipped."));
            return 0;
        }
        404 => {}
        _ => {
            return bad(format!(
                "could not check {}/{}/{hash}/{name}.sha256 (HTTP {code}). A 401 or 403 means the read token lacks access; check DEV_TOOL_PUBLISH_TOKEN.",
                base.trim_end_matches('/'),
                a.tool
            ));
        }
    }
    let built = match build(&root, &a.tool, &hash, work.path()) {
        Ok(b) => b,
        Err(e) => return bad(e),
    };
    let sum = match stage(work.path(), &built, &name) {
        Ok(s) => s,
        Err(e) => return bad(e),
    };
    let _ = writeln!(out, "dev-tool: verified (sha256 {sum})");
    let mut notes = Vec::new();
    let result = upload(wire, &entry, &token, Mode::Main, &mut notes);
    for n in &notes {
        let _ = writeln!(out, "{n}");
    }
    match result {
        Outcome::Published => {
            let _ = writeln!(out, "::notice::dev-tool: published {name} for {hash}.");
            summary(env, &format!("- {name} for `{hash}`: built and published (sha256 `{sum}`)."));
            0
        }
        Outcome::Already(s) => {
            let _ = writeln!(out, "::notice::dev-tool: already published ({s}).");
            0
        }
        Outcome::Failed(_, msg) => bad(msg),
    }
}

/// Builds `tools/<tool>` release-mode in a fresh target folder (no compiler wrapper) and checks that it runs and, for `paddock-dev`,
/// reports the hash it was built for. Returns the binary.
fn build(root: &Path, tool: &str, hash: &str, work: &Path) -> Result<PathBuf, String> {
    let target = work.join("target");
    let mut cmd = paddock_proc::command("cargo");
    // A TOML literal string (single quotes): a Windows path needs no escapes. Never `CARGO_TARGET_DIR` (sccache hashes every `CARGO_*`).
    cmd.args([
        "build",
        "--release",
        "--locked",
        "--config",
        &format!("build.target-dir='{}'", target.display()),
    ])
    .current_dir(root.join("tools").join(tool))
    .env_remove("RUSTC_WRAPPER");
    if tool == "paddock-dev" {
        cmd.env(PADDOCK_DEV_HASH.name, hash);
    }
    let o = paddock_proc::run_bounded(cmd, Limits::new(Duration::from_secs(3600)))
        .map_err(|e| format!("cargo build --release --locked in tools/{tool} failed to run: {e}"))?;
    if !o.success() {
        let tail: Vec<String> = o.stderr_text().lines().rev().take(5).map(str::to_string).collect();
        return Err(format!(
            "cargo build --release --locked failed in tools/{tool} (hash {hash}): {}",
            tail.into_iter().rev().collect::<Vec<_>>().join(" | ")
        ));
    }
    let bin = target.join("release").join(format!("{tool}{}", exe_suffix()));
    if tool == "paddock-dev" && !reports_hash(&bin, hash) {
        return Err(format!(
            "the built tool does not report 'embedded {hash}'; the build ignored PADDOCK_DEV_HASH."
        ));
    }
    let ran = paddock_proc::run_bounded(
        {
            let mut c = paddock_proc::command(&bin);
            c.arg(if tool == "paddock-dev" { "--version" } else { "--help" });
            c
        },
        Limits::new(Duration::from_secs(60)),
    );
    if !ran.is_ok_and(|o| o.success()) {
        return Err("the built tool does not run.".into());
    }
    Ok(bin)
}

fn reports_hash(bin: &Path, hash: &str) -> bool {
    let mut c = paddock_proc::command(bin);
    c.args(["self", "hash"]);
    paddock_proc::run_bounded(c, Limits::new(Duration::from_secs(60)))
        .map(|o| o.stdout_text().lines().any(|l| l == format!("embedded {hash}")))
        .unwrap_or(false)
}

/// The CI tier's writer. Never fails: every refusal is a warning, one outcome line, exit 0.
fn ci_tier(a: &PublishArgs, wire: &dyn Wire, env: &dyn Fn(&str) -> Option<String>, cwd: &Path, out: &mut dyn Write) -> i32 {
    let verb = "dev-tool-prebuild";
    let t0 = std::time::Instant::now();
    let mut lines: Vec<String> = Vec::new();
    let state = ci_tier_state(a, wire, env, cwd, &mut lines);
    for l in &lines {
        let _ = writeln!(out, "{l}");
    }
    let _ = writeln!(out, "{verb}: the CI tier step took {} s", t0.elapsed().as_secs());
    let _ = writeln!(out, "{verb}: published {state}");
    summary(env, &format!("- {verb}: published {state}"));
    0
}

/// The CI tier's decisions: the outcome state, with the warnings and notices to print before it.
fn ci_tier_state(a: &PublishArgs, wire: &dyn Wire, env: &dyn Fn(&str) -> Option<String>, cwd: &Path, lines: &mut Vec<String>) -> String {
    let verb = "dev-tool-prebuild";
    let done = |state: &str| state.to_string();
    macro_rules! warn_with {
        ($state:expr, $($msg:tt)*) => {{
            lines.push(format!("::warning::{verb}: {}", format!($($msg)*)));
            return done(&$state);
        }};
    }
    let git_ref = env("GITHUB_REF").unwrap_or_default();
    if !git_ref.starts_with("refs/heads/train/") {
        return done(&format!(
            "skipped: the ref {} is not a train/* branch, and only train runs write the CI tier",
            if git_ref.is_empty() { "<none>" } else { &git_ref }
        ));
    }
    let ci_base = env(PADDOCK_DEV_CI_PACKAGES.name)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| CI_TIER.to_string());
    let main_base = env(PADDOCK_DEV_PACKAGES.name)
        .filter(|b| !b.is_empty())
        .unwrap_or_else(|| MAIN_STORE.to_string());
    if ci_base.contains("paddock-build-inputs") {
        warn_with!(
            "skipped: PADDOCK_DEV_CI_PACKAGES names paddock-build-inputs, the main store",
            "PADDOCK_DEV_CI_PACKAGES ({ci_base}) is the main store, which only main writes. Next step: set it to the paddock-build-ci package URL."
        );
    }
    if ci_base.trim_end_matches('/') == main_base.trim_end_matches('/') {
        warn_with!(
            "skipped: the CI tier and the main store are the same address",
            "PADDOCK_DEV_CI_PACKAGES equals PADDOCK_DEV_PACKAGES ({ci_base}). Next step: set the CI tier to the paddock-build-ci package URL."
        );
    }
    if !valid_tool(&a.tool) {
        warn_with!(
            "failed: bad tool name",
            "{:?} is not a tool name. Next step: pass a folder name below tools/.",
            a.tool
        );
    }
    let Some(token) = env("CI_PUBLISH_TOKEN").filter(|t| !t.is_empty()) else {
        warn_with!(
            "skipped: no write token",
            "no CI_PUBLISH_TOKEN (the secret DEV_TOOL_CI_PUBLISH_TOKEN is not set). Next step: create it (a token of the bot in paddock-build-ci with write:package); until then the legs build the tool themselves."
        );
    };
    let Some(file) = a.file.as_ref().filter(|f| f.is_file()) else {
        warn_with!(
            "failed: no tool file",
            "the tool file {} does not exist. Next step: pass the path ./dev --print-binary prints.",
            a.file.as_ref().map_or("<none>".into(), |f| f.display().to_string())
        );
    };
    let root = match repo_root(cwd) {
        Ok(r) => r,
        Err(e) => warn_with!("failed: no checkout", "not in a git checkout ({e})."),
    };
    let (hash, clean) = match hash_of(&root, &a.tool, env) {
        Ok(h) => h,
        Err(e) => warn_with!(
            "failed: no hash",
            "the hash of {} could not be computed ({e}). Next step: run ./dev in this checkout and read its error.",
            a.tool
        ),
    };
    if !clean {
        warn_with!(
            "skipped: the checkout is dirty",
            "the tool's inputs have uncommitted changes in this checkout, so the hash {hash} does not describe the file. Nothing is uploaded."
        );
    }
    if a.tool == "paddock-dev" && !reports_hash(file, &hash) {
        warn_with!(
            "skipped: the tool is not for this hash",
            "{} does not report 'embedded {hash}'. Nothing is uploaded.",
            file.display()
        );
    }
    let (host, _) = match rustc_vv(&root) {
        Ok(v) => host_of(&v),
        Err(e) => warn_with!("failed: no compiler", "rustc -vV failed ({e})."),
    };
    let name = format!("{}-{host}{}", a.tool, exe_suffix());
    let work = match tempfile::tempdir() {
        Ok(w) => w,
        Err(e) => warn_with!("failed: no work folder", "no work folder ({e})."),
    };
    // A hash the main store holds needs no copy (the reader finds it there first). A read token, not the write one.
    let read = env(PADDOCK_DEV_TOKEN.name).unwrap_or_default();
    let main_entry = Entry {
        base: &main_base,
        tool: &a.tool,
        hash: &hash,
        name: &name,
        work: work.path(),
    };
    if wire.request(
        Verb::Get,
        &main_entry.url(&format!("{name}.sha256")),
        &read,
        None,
        &work.path().join("main.out"),
        60,
    ) == 200
    {
        return done("already (main store)");
    }
    if let Err(e) = stage(work.path(), file, &name) {
        warn_with!("failed: staging", "{e}");
    }
    let entry = Entry {
        base: &ci_base,
        tool: &a.tool,
        hash: &hash,
        name: &name,
        work: work.path(),
    };
    match wire.request(
        Verb::Get,
        &entry.url(&format!("{name}.sha256")),
        &token,
        None,
        &work.path().join("probe"),
        300,
    ) {
        200 => return done("already (ci tier)"),
        404 => {}
        code => warn_with!(
            format!("failed: HTTP {code}"),
            "could not check {}/{}/{hash}/{name}.sha256 (HTTP {code}). 401 or 403: the token cannot read paddock-build-ci; 5xx: the server's own state. The legs build the tool themselves.",
            ci_base.trim_end_matches('/'),
            a.tool
        ),
    }
    let result = upload(wire, &entry, &token, Mode::CiTier, lines);
    match result {
        Outcome::Published => done("yes"),
        Outcome::Already(s) => done(&format!("already ({s})")),
        Outcome::Failed(state, msg) => warn_with!(state, "{msg}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    /// A store that behaves like Gitea's generic packages: 404 for what was not uploaded, 409 for a file that exists, else 201; a GET
    /// returns the stored bytes; a DELETE of a version removes its files. `refuse` makes the PUT of a file ending so answer a status.
    struct Fake {
        files: RefCell<BTreeMap<String, Vec<u8>>>,
        order: RefCell<Vec<String>>,
        deleted: RefCell<Vec<String>>,
        refuse: Option<(&'static str, u16)>,
        tokens: RefCell<Vec<String>>,
        hide_sha_once: RefCell<bool>,
    }

    impl Fake {
        fn new(seed: &[(&str, &[u8])]) -> Fake {
            Fake {
                files: RefCell::new(seed.iter().map(|(k, v)| (k.to_string(), v.to_vec())).collect()),
                order: RefCell::new(vec![]),
                deleted: RefCell::new(vec![]),
                refuse: None,
                tokens: RefCell::new(vec![]),
                hide_sha_once: RefCell::new(false),
            }
        }
        fn order(&self) -> Vec<String> {
            self.order
                .borrow()
                .iter()
                .map(|k| k.rsplit('/').next().unwrap().to_string())
                .collect()
        }
    }

    impl Wire for Fake {
        fn request(&self, verb: Verb, url: &str, token: &str, body: Option<&Path>, out: &Path, _max: u64) -> u16 {
            self.tokens.borrow_mut().push(token.to_string());
            let key = url.split("/generic/").nth(1).unwrap_or(url).to_string();
            match verb {
                Verb::Get => {
                    if key.ends_with(".sha256") && self.hide_sha_once.replace(false) {
                        return 404;
                    }
                    match self.files.borrow().get(&key) {
                        Some(b) => {
                            std::fs::write(out, b).unwrap();
                            200
                        }
                        None => 404,
                    }
                }
                Verb::Put => {
                    if let Some((end, code)) = self.refuse
                        && key.ends_with(end)
                    {
                        std::fs::write(out, "Service Unavailable").unwrap();
                        return code;
                    }
                    if self.files.borrow().contains_key(&key) {
                        return 409;
                    }
                    self.files.borrow_mut().insert(key.clone(), std::fs::read(body.unwrap()).unwrap());
                    self.order.borrow_mut().push(key);
                    201
                }
                Verb::Delete => {
                    self.deleted.borrow_mut().push(key.clone());
                    self.files.borrow_mut().retain(|k, _| !k.starts_with(&format!("{key}/")));
                    204
                }
            }
        }
    }

    const BASE: &str = "http://x/api/packages/o/generic";
    const NAME: &str = "paddock-dev-test-host";

    fn work(bin: &[u8]) -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        stage_bytes(d.path(), bin);
        d
    }

    fn stage_bytes(dir: &Path, bin: &[u8]) {
        std::fs::write(dir.join(NAME), bin).unwrap();
        std::fs::write(dir.join(format!("{NAME}.sha256")), format!("{}  {NAME}\n", sha256_hex(bin))).unwrap();
    }

    fn up(f: &Fake, w: &tempfile::TempDir, mode: Mode) -> (Outcome, Vec<String>) {
        let e = Entry {
            base: BASE,
            tool: "paddock-dev",
            hash: "h1",
            name: NAME,
            work: w.path(),
        };
        let mut notes = vec![];
        (upload(f, &e, "secret-token", mode, &mut notes), notes)
    }

    fn key(file: &str) -> String {
        format!("paddock-dev/h1/{file}")
    }

    #[test]
    fn the_binary_is_uploaded_first_then_its_checksum_under_the_hash() {
        let f = Fake::new(&[]);
        let w = work(b"tool");
        for mode in [Mode::Main, Mode::CiTier] {
            let f2 = Fake::new(&[]);
            assert_eq!(up(&f2, &w, mode).0, Outcome::Published);
            assert_eq!(
                f2.order(),
                [NAME.to_string(), format!("{NAME}.sha256")],
                "binary first, checksum last"
            );
            assert!(f2.order.borrow().iter().all(|k| k.starts_with("paddock-dev/h1/")));
        }
        drop(f);
    }

    #[test]
    fn a_server_error_on_the_binary_stops_the_job_and_no_checksum_is_uploaded() {
        let mut f = Fake::new(&[]);
        f.refuse = Some((NAME, 503));
        let w = work(b"tool");
        let Outcome::Failed(state, msg) = up(&f, &w, Mode::Main).0 else {
            panic!("expected a failure")
        };
        assert_eq!(state, "failed: HTTP 503");
        assert!(msg.contains("upload of paddock-dev-test-host failed (HTTP 503"), "{msg}");
        assert!(f.order().is_empty(), "nothing was stored, in particular no checksum");
    }

    #[test]
    fn a_stored_binary_is_checked_before_its_checksum_is_uploaded() {
        let w = work(b"tool");
        let f = Fake::new(&[(&key(NAME), b"tool")]);
        assert_eq!(up(&f, &w, Mode::Main).0, Outcome::Published);
        assert_eq!(f.order(), [format!("{NAME}.sha256")], "only the missing checksum is uploaded");

        let other = Fake::new(&[(&key(NAME), b"another build")]);
        let Outcome::Failed(_, msg) = up(&other, &w, Mode::Main).0 else {
            panic!("a different stored binary must be refused")
        };
        assert!(msg.contains("differs"), "{msg}");
        assert!(other.order().is_empty(), "no checksum for a binary that is not ours");
        assert!(other.deleted.borrow().is_empty(), "the main store never deletes");
    }

    #[test]
    fn a_half_entry_is_completed_when_identical_and_deleted_then_uploaded_again_when_not_ci_tier() {
        let w = work(b"tool");
        let same = Fake::new(&[(&key(NAME), b"tool")]);
        assert_eq!(up(&same, &w, Mode::CiTier).0, Outcome::Published);
        assert!(same.deleted.borrow().is_empty());
        assert_eq!(same.order(), [format!("{NAME}.sha256")]);

        let half = Fake::new(&[(&key(NAME), b"torn upload")]);
        assert_eq!(up(&half, &w, Mode::CiTier).0, Outcome::Published);
        assert_eq!(*half.deleted.borrow(), ["paddock-dev/h1"], "the half entry's version is deleted");
        assert_eq!(half.order(), [NAME.to_string(), format!("{NAME}.sha256")]);
        assert_eq!(half.files.borrow().get(&key(NAME)).unwrap(), b"tool");
    }

    #[test]
    fn a_complete_entry_with_other_bytes_is_never_replaced() {
        let w = work(b"tool");
        let f = Fake::new(&[(&key(NAME), b"other"), (&key(&format!("{NAME}.sha256")), b"x")]);
        let Outcome::Failed(state, _) = up(&f, &w, Mode::CiTier).0 else {
            panic!("expected a refusal")
        };
        assert_eq!(state, "failed: a complete entry differs");
        assert!(f.deleted.borrow().is_empty() && f.order().is_empty());
    }

    #[test]
    fn a_checksum_that_differs_is_not_replaced_in_either_mode() {
        let w = work(b"tool");
        for mode in [Mode::Main, Mode::CiTier] {
            let f = Fake::new(&[(&key(NAME), b"tool"), (&key(&format!("{NAME}.sha256")), b"someone else's")]);
            let Outcome::Failed(state, _) = up(&f, &w, mode).0 else {
                panic!("expected a refusal")
            };
            assert_eq!(state, "failed: the checksum differs");
        }
    }

    #[test]
    fn the_curl_config_carries_the_token_and_the_body_path_only_on_standard_input() {
        let c = Curl::config(
            Verb::Put,
            "http://h/p",
            "tok-123",
            Some(Path::new("w/bin")),
            Path::new("w/out"),
            300,
        );
        assert!(c.contains("header = \"Authorization: token tok-123\"") && c.contains("upload-file = \"w/bin\""));
        assert!(
            !c.contains("request"),
            "a PUT is `-T`, which Gitea accepts; a form-labelled body answers 500 (run 7769)"
        );
        let d = Curl::config(Verb::Delete, "http://h/p", "t", None, Path::new("w/out"), 300);
        assert!(d.contains("request = \"DELETE\""));
        // Without a token no Authorization header is written at all.
        assert!(!Curl::config(Verb::Get, "http://h/p", "", None, Path::new("o"), 5).contains("Authorization"));
    }

    fn env_of<'a>(pairs: &'a [(&'a str, &'a str)]) -> impl Fn(&str) -> Option<String> + 'a {
        move |k| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string())
    }

    fn ci(args: PublishArgs, fake: &Fake, env: &[(&str, &str)]) -> (i32, String) {
        let mut out = Vec::new();
        let code = ci_tier(&args, fake, &env_of(env), Path::new("."), &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    fn ci_args() -> PublishArgs {
        PublishArgs {
            tool: "paddock-dev".into(),
            mode: Mode::CiTier,
            file: None,
        }
    }

    #[test]
    fn a_ref_that_is_not_a_train_is_refused_before_anything_is_asked_of_the_store() {
        let f = Fake::new(&[]);
        for r in ["refs/heads/main", "refs/tags/v1", "refs/heads/feature/x", ""] {
            let (code, text) = ci(ci_args(), &f, &[("GITHUB_REF", r), ("CI_PUBLISH_TOKEN", "t")]);
            assert_eq!(code, 0, "the CI tier never fails the job");
            assert!(text.contains("dev-tool-prebuild: published skipped: the ref"), "{text}");
        }
        assert!(f.tokens.borrow().is_empty(), "nothing was asked of the store");
    }

    #[test]
    fn the_main_stores_address_is_refused_and_a_missing_token_uploads_nothing() {
        let f = Fake::new(&[]);
        let train = ("GITHUB_REF", "refs/heads/train/2026-12-13-a");
        let (code, text) = ci(
            ci_args(),
            &f,
            &[
                train,
                ("CI_PUBLISH_TOKEN", "t"),
                ("PADDOCK_DEV_CI_PACKAGES", "http://h/api/packages/paddock-build-inputs/generic"),
            ],
        );
        assert_eq!(code, 0);
        assert!(
            text.contains("::warning::dev-tool-prebuild:") && text.contains("skipped: PADDOCK_DEV_CI_PACKAGES names paddock-build-inputs"),
            "{text}"
        );
        let (_, text) = ci(
            ci_args(),
            &f,
            &[
                train,
                ("PADDOCK_DEV_CI_PACKAGES", "http://h/ci"),
                ("PADDOCK_DEV_PACKAGES", "http://h/ci/"),
            ],
        );
        assert!(text.contains("the CI tier and the main store are the same address"), "{text}");
        let (_, text) = ci(ci_args(), &f, &[train, ("PADDOCK_DEV_CI_PACKAGES", "http://h/ci")]);
        assert!(text.contains("skipped: no write token"), "{text}");
        assert!(f.tokens.borrow().is_empty() && f.order().is_empty());
    }

    #[test]
    fn the_reasons_read_by_the_prebuild_job_are_one_outcome_line_each() {
        let f = Fake::new(&[]);
        let (_, text) = ci(
            ci_args(),
            &f,
            &[
                ("GITHUB_REF", "refs/heads/train/x"),
                ("CI_PUBLISH_TOKEN", "t"),
                ("PADDOCK_DEV_CI_PACKAGES", "http://h/ci"),
            ],
        );
        assert_eq!(
            text.lines().filter(|l| l.starts_with("dev-tool-prebuild: published ")).count(),
            1,
            "{text}"
        );
        assert!(
            text.contains("failed: no tool file"),
            "a missing file is a warning, not a crash: {text}"
        );
    }

    #[test]
    fn a_tool_name_is_a_folder_name() {
        assert!(valid_tool("paddock-dev") && valid_tool("throttle") && valid_tool("devkit"));
        assert!(!valid_tool("") && !valid_tool("../x") && !valid_tool("a/b") && !valid_tool("a b"));
    }

    #[test]
    fn the_target_and_release_come_from_rustc() {
        assert_eq!(
            host_of("rustc 1.1\nrelease: 1.100.0\nhost: aarch64-apple-darwin\n"),
            ("aarch64-apple-darwin".into(), "1.100.0".into())
        );
    }
}
