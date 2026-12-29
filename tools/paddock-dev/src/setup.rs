//! `./dev setup`: makes a new or moved development PC ready by configuration alone (ER-62; user decision, 2026-11-30).
//!
//! What it does, in this order, each as one checklist item that says `already set`, `set` or `MISSING` with the next step:
//!
//! 1. **Site settings** are read from the Gitea repository's variables through the API with the user's token (`GITEA_TOKEN`; the
//!    server and repository are [`crate::ci_server::REAL`] and [`crate::ci_server::REPO`] unless a flag names others). Only the
//!    variables the local tools read from the key file are copied ([`crate::local_sccache::FILE_SETTINGS`]). Secrets are not
//!    readable through the API and are never asked of it.
//! 2. **The key file** `~/.config/paddock/sccache-s3.env` ([`crate::local_sccache::env_file`]) is merged, never replaced: lines this
//!    tool does not model (comments, other keys) stay as they are, the modelled settings take the site's value, and the S3 access
//!    keys are asked for once (no echo, or two lines on stdin with `--keys-from-stdin`) only when the file holds none. It is written
//!    with mode 0600 through a private temporary file and a rename. A key is never in the repository, a log or this output.
//! 3. **The worktree root** (`git config --local paddock.worktreeRoot <dev-targets>/wt`): detected, or set from `--dev-targets` or a
//!    prompt, after the folder is checked to exist and to be writable (with one probe file, removed at once). It keeps no folder.
//! 4. **Git hooks**: `./dev hooks install`.
//! 5. **Verification**: the S3 probe (the one the local sccache uses), `./dev disk check` and `./dev load`.
//!
//! It is idempotent: a second run changes nothing. `--check` reads and verifies only and writes nothing, not even a folder.
//! Everything outside the process (the server, the key prompt, git, the hooks, the probes) is behind [`Machine`], so a test runs the
//! whole flow with a fake Gitea and a temporary HOME (ER-14, ER-45).
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::ci_server;
use crate::http::Http;
use crate::local_sccache::{FILE_SETTINGS, env_file};
use clap::Args;
use paddock_ci_config::settings::PADDOCK_SCCACHE_ENV_FILE;
use paddock_ci_config::settings::declared::{Scope, declaration};
use paddock_cli::{CliError, Exit, Report};
use paddock_env::{There, there};
use serde_json::json;
use std::collections::HashMap;
use std::fmt;
use std::path::{Path, PathBuf};

/// The access-key names in the key file.
const KEY_ID: &str = "AWS_ACCESS_KEY_ID";
const KEY_SECRET: &str = "AWS_SECRET_ACCESS_KEY";

/// The most pages of the variable list read (a page holds [`PAGE`] variables).
const MAX_PAGES: u32 = 20;
const PAGE: usize = 50;

/// Arguments of `setup`.
#[derive(Args, Debug)]
pub struct SetupArgs {
    /// Only verify: read the site settings and report each item; write and install nothing.
    #[arg(long)]
    pub check: bool,
    /// Read the S3 access key id and secret from standard input (two lines, in that order) instead of a no-echo prompt.
    #[arg(long)]
    pub keys_from_stdin: bool,
    /// The dev-targets folder (worktrees, build folders, scratch); the worktree root is `<folder>/wt`. Asked for when unset and
    /// `git config paddock.worktreeRoot` is unset too.
    #[arg(long)]
    pub dev_targets: Option<PathBuf>,
    /// The repository checkout (default: found from the current folder).
    #[arg(long)]
    pub root: Option<PathBuf>,
    /// The Gitea server.
    #[arg(long, default_value = ci_server::REAL)]
    pub server: String,
    /// The repository on that server.
    #[arg(long, default_value = ci_server::REPO)]
    pub repo: String,
}

/// What a run is asked to do.
pub struct Options {
    /// Verify only.
    pub check: bool,
    /// The dev-targets folder named by the caller.
    pub dev_targets: Option<PathBuf>,
}

/// The S3 access keys. Never printed: [`fmt::Debug`] hides both.
#[derive(Clone)]
pub struct Keys {
    /// The access key id.
    pub id: String,
    /// The secret access key.
    pub secret: String,
}

impl fmt::Debug for Keys {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Keys { .. }")
    }
}

/// The effects of a run that leave the process. Each failure is a message with its next step.
pub trait Machine {
    /// The repository's variables as `(name, value)`.
    fn variables(&mut self) -> Result<Vec<(String, String)>, String>;
    /// The S3 keys, asked for once; `None` when they cannot be (no terminal, nothing on stdin).
    fn keys(&mut self) -> Result<Option<Keys>, String>;
    /// `git config paddock.worktreeRoot`, when set.
    fn worktree_root(&self) -> Result<Option<PathBuf>, String>;
    /// Sets `git config --local paddock.worktreeRoot`.
    fn set_worktree_root(&mut self, root: &Path) -> Result<(), String>;
    /// Asks for the dev-targets folder; `None` when it cannot be asked.
    fn ask_dev_targets(&mut self) -> Option<PathBuf>;
    /// Whether the git hooks of `./dev hooks install` are in place and current.
    fn hooks_installed(&self) -> bool;
    /// `./dev hooks install`.
    fn install_hooks(&mut self) -> Result<(), String>;
    /// The sccache S3 probe, under `env` (whose key file is the one just written): what it found, or why not.
    fn probe_s3(&mut self, env: &HashMap<String, String>) -> Result<String, String>;
    /// `./dev disk check` for the disk of `dir`.
    fn disk_check(&mut self, dir: &Path) -> Result<String, String>;
    /// `./dev load`.
    fn load(&mut self) -> Result<String, String>;
}

/// How one item ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    /// Was set (or passed) before this run.
    Already,
    /// This run set it.
    Done,
    /// Not set; the next step.
    Missing(String),
}

/// One line of the checklist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    /// What it is.
    pub name: &'static str,
    /// How it ended.
    pub state: State,
    /// One short fact (never a key).
    pub detail: String,
}

/// The result of a run.
#[derive(Debug)]
pub struct Outcome {
    /// The checklist, one line per item (a `next step:` line under each missing one).
    pub text: String,
    /// The items.
    pub items: Vec<Item>,
    /// No item is missing.
    pub ok: bool,
}

/// The repository's variables, every page: `GET <server>/api/v1/repos/<repo>/actions/variables`. The token travels in a header only.
pub fn fetch_variables(http: &mut dyn Http, server: &str, repo: &str, token: &str) -> Result<Vec<(String, String)>, String> {
    let mut all = Vec::new();
    // per-item: one request per page of the variable list (a page holds 50; a repository has a handful)
    for page in 1..=MAX_PAGES {
        let url = format!("{server}/api/v1/repos/{repo}/actions/variables?page={page}&limit={PAGE}");
        let answer = http.get_json(&url, token)?;
        let list = answer.as_array().ok_or("the server's answer is not a list of variables")?;
        for v in list {
            if let (Some(name), Some(data)) = (v["name"].as_str(), v["data"].as_str()) {
                all.push((name.to_string(), data.to_string()));
            }
        }
        if list.len() < PAGE {
            break;
        }
    }
    Ok(all)
}

/// How `merge` treated one modelled key.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Change {
    /// The file already had the value.
    Same,
    /// The file had the key with another value.
    Updated,
    /// The file did not have the key.
    Added,
}

/// The `(key, value)` of a `NAME=value` line (an optional `export `, quotes dropped), `None` for a comment or a blank line.
fn parse_line(line: &str) -> Option<(&str, &str)> {
    let l = line.trim();
    let l = l.strip_prefix("export ").unwrap_or(l);
    let (k, v) = l.split_once('=')?;
    let k = k.trim();
    (!k.is_empty() && !k.starts_with('#')).then(|| (k, v.trim().trim_matches(['"', '\''])))
}

/// `existing` with each of `set` applied: a line of the same key takes the new value (its `export ` kept), a key not there is
/// appended, every other line (comments, blank lines, other keys) stays byte for byte. Pure.
pub fn merge(existing: &str, set: &[(String, String)]) -> (String, Vec<(String, Change)>) {
    let mut lines: Vec<String> = existing.lines().map(str::to_string).collect();
    let mut changes = Vec::new();
    for (key, value) in set {
        let mut found = false;
        let mut same = true;
        for line in lines.iter_mut() {
            if let Some((k, v)) = parse_line(line)
                && k == key
            {
                found = true;
                if v != value {
                    same = false;
                    let export = if line.trim_start().starts_with("export ") { "export " } else { "" };
                    *line = format!("{export}{key}={value}");
                }
            }
        }
        if !found {
            lines.push(format!("{key}={value}"));
        }
        changes.push((
            key.clone(),
            if !found {
                Change::Added
            } else if same {
                Change::Same
            } else {
                Change::Updated
            },
        ));
    }
    let mut text = lines.join("\n");
    if !text.is_empty() {
        text.push('\n');
    }
    (text, changes)
}

/// Whether `text` holds `key` with a value.
fn has_value(text: &str, key: &str) -> bool {
    text.lines().filter_map(parse_line).any(|(k, v)| k == key && !v.is_empty())
}

/// Writes `text` to `file` atomically and owner-only (0600 on Unix): the shared writer, so a reader never sees half a file and the keys
/// are never readable by others, not even for a moment.
fn write_private(file: &Path, text: &str) -> Result<(), String> {
    paddock_env::write_atomic(file, text.as_bytes(), true).map_err(|e| format!("{} could not be written: {e}", file.display()))
}

/// Sets mode 0600 on `file`.
#[cfg(unix)]
fn make_private(file: &Path) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(file, std::fs::Permissions::from_mode(0o600))
        .map_err(|e| format!("{} could not be made private: {e}", file.display()))
}

/// No file modes on this OS.
#[cfg(not(unix))]
fn make_private(_file: &Path) -> Result<(), String> {
    Ok(())
}

/// Whether others can read `file` (Unix mode bits); always false elsewhere.
#[cfg(unix)]
fn others_can_read(file: &Path) -> std::io::Result<bool> {
    use std::os::unix::fs::PermissionsExt;
    Ok(std::fs::metadata(file)?.permissions().mode() & 0o077 != 0)
}

#[cfg(not(unix))]
fn others_can_read(_file: &Path) -> std::io::Result<bool> {
    Ok(false)
}

/// Why the key file `file` counts as open to others; `None`: only its owner can read it.
fn open_to(file: &Path) -> Option<String> {
    match others_can_read(file) {
        Ok(false) => None,
        Ok(true) => Some("others can read the key file".to_string()),
        Err(e) => Some(format!("whether others can read the key file is not known: {e}")),
    }
}

/// Why `dir` cannot be the dev-targets folder (it must exist, be a folder and be writable), or `Ok`. `probe` writes and removes one
/// file to prove it; a `--check` run passes `false` and reads the permission bits only (it writes nothing).
fn validate_dev_targets(dir: &Path, probe: bool) -> Result<(), String> {
    let meta = std::fs::metadata(dir).map_err(|e| format!("{} cannot be read ({e})", dir.display()))?;
    if !meta.is_dir() {
        return Err(format!("{} is not a folder", dir.display()));
    }
    if probe {
        let file = dir.join(format!(".paddock-setup-probe-{}", std::process::id()));
        std::fs::write(&file, b"").map_err(|e| format!("{} is not writable ({e})", dir.display()))?;
        crate::look::done_with(&file);
    } else if meta.permissions().readonly() {
        return Err(format!("{} is not writable", dir.display()));
    }
    Ok(())
}

fn item(name: &'static str, state: State, detail: impl Into<String>) -> Item {
    Item {
        name,
        state,
        detail: detail.into(),
    }
}

fn missing(name: &'static str, next: impl Into<String>, detail: impl Into<String>) -> Item {
    item(name, State::Missing(next.into()), detail)
}

/// Runs the checklist. `Err` only when the site's settings cannot be read at all (nothing is written then).
pub fn run(o: &Options, env: &HashMap<String, String>, m: &mut dyn Machine) -> Result<Outcome, CliError> {
    let mut items: Vec<Item> = Vec::new();
    let apply = !o.check;
    let file =
        env_file(env).map_err(|e| CliError::usage(e).with_hint("Set HOME (or PADDOCK_SCCACHE_ENV_FILE), then run ./dev setup again."))?;

    // 1. The site settings, from Gitea. An unreadable API stops here: nothing is guessed and nothing written.
    let vars = m.variables().map_err(|e| {
        CliError::failure(format!("the site settings (the repository's Gitea variables) cannot be read: {e}")).with_hint(
            "Next step: check that GITEA_TOKEN is set (run `source ~/.zshenv`) and is valid for the repository, and that the server is reachable, then run ./dev setup again.",
        )
    })?;
    let site: Vec<(String, String)> = FILE_SETTINGS
        .iter()
        .filter_map(|n| {
            // The declaration decides what may be copied: a Gitea repository variable that is no secret (ER-42).
            declaration(n).filter(|d| d.scope == Scope::Repository && !d.kind.is_secret())?;
            vars.iter()
                .find(|(k, v)| k == n && !v.trim().is_empty())
                .map(|(k, v)| (k.clone(), v.trim().to_string()))
        })
        .collect();
    let endpoint_name = FILE_SETTINGS[0];
    let have_endpoint = site.iter().any(|(k, _)| k == endpoint_name);

    // 2. The key file: settings, keys, mode, in one merge and one write.
    // The file may hold more than our keys, and it is written whole: one that cannot be read stops here.
    let (existing, file_exists) = match there(std::fs::read_to_string(&file)) {
        There::Yes(text) => (text, true),
        There::No => (String::new(), false),
        There::NotKnown(e) => {
            return Err(
                CliError::failure(format!("the key file {} cannot be read ({e}); nothing is written.", file.display())).with_hint(
                    "Give this user the right to read it (`chmod 600`), or move it away when it is no text file, then run ./dev setup again.",
                ),
            );
        }
    };
    let (mut text, changes) = merge(&existing, &site);
    let settings_changed = changes.iter().any(|(_, c)| *c != Change::Same);
    let keys_there = has_value(&existing, KEY_ID) && has_value(&existing, KEY_SECRET);
    let mut new_keys = false;
    let mut keys_item = None;
    if !keys_there {
        let got = if apply {
            m.keys()
                .map_err(|e| CliError::failure(format!("the S3 keys could not be read: {e}")))?
        } else {
            None
        };
        match got {
            Some(k) if !k.id.trim().is_empty() && !k.secret.trim().is_empty() && !k.id.contains('\n') && !k.secret.contains('\n') => {
                let set = [
                    (KEY_ID.to_string(), k.id.trim().to_string()),
                    (KEY_SECRET.to_string(), k.secret.trim().to_string()),
                ];
                text = merge(&text, &set).0;
                new_keys = true;
            }
            _ => {
                keys_item = Some(missing(
                    "S3 keys",
                    "./dev setup (asks for them without echo) or ./dev setup --keys-from-stdin (key id, then secret, one per line)",
                    format!("{} holds no {KEY_ID} and {KEY_SECRET}", file.display()),
                ));
            }
        }
    }
    // One whose rights are not known counts as open: they are set again.
    let open_to = if !file_exists { None } else { open_to(&file) };
    // A key file is written when something in it changes; one that holds nothing yet is not created for nothing.
    let will_write = apply && (settings_changed || new_keys);
    let mut write_error = None;
    if will_write {
        write_error = write_private(&file, &text).err();
    } else if apply && open_to.is_some() {
        write_error = make_private(&file).err();
    }
    let written = will_write && write_error.is_none();

    items.push(if !have_endpoint {
        missing(
            "site settings",
            format!(
                "set the repository variable {endpoint_name} in Gitea (the repository's Settings, Actions, Variables), then run ./dev setup"
            ),
            "the server has no value for the S3 endpoint",
        )
    } else if let Some(e) = &write_error {
        missing(
            "site settings",
            format!("fix the folder or file, then run ./dev setup again ({e})"),
            e.clone(),
        )
    } else if !settings_changed {
        item(
            "site settings",
            State::Already,
            format!("{} in {}", FILE_SETTINGS.join(", "), file.display()),
        )
    } else if written {
        item(
            "site settings",
            State::Done,
            format!("{} in {}", FILE_SETTINGS.join(", "), file.display()),
        )
    } else {
        missing(
            "site settings",
            "./dev setup",
            format!("{} differ from the site's", FILE_SETTINGS.join(", ")),
        )
    });
    items.push(match keys_item {
        Some(i) => i,
        None if new_keys && written => item("S3 keys", State::Done, format!("written to {}", file.display())),
        None if new_keys => missing("S3 keys", "./dev setup", "not written"),
        None => item("S3 keys", State::Already, format!("in {}", file.display())),
    });
    items.push(if !file_exists && !written {
        missing("key file mode", "./dev setup", "there is no key file yet")
    } else if let Some(why) = open_to.as_ref().filter(|_| !apply || write_error.is_some()) {
        missing("key file mode", format!("chmod 600 {}", file.display()), why.clone())
    } else if open_to.is_some() || !file_exists {
        item("key file mode", State::Done, "0600")
    } else {
        item("key file mode", State::Already, "0600")
    });

    // 3. The worktree root.
    let (root_before, unread) = match m.worktree_root() {
        Ok(root) => (root, None),
        Err(why) => (None, Some(why)),
    };
    let mut dev_targets_dir: Option<PathBuf> = root_before.as_deref().and_then(Path::parent).map(Path::to_path_buf);
    let wanted = o.dev_targets.clone().or_else(|| {
        if apply && root_before.is_none() && unread.is_none() {
            m.ask_dev_targets()
        } else {
            None
        }
    });
    match (&root_before, wanted) {
        // Not known is not "not set": nothing is written over it.
        _ if unread.is_some() => items.push(missing(
            "worktree root",
            "run `git config --local --get paddock.worktreeRoot`, repair what it names, then run ./dev setup again",
            unread.unwrap_or_default(),
        )),
        (Some(r), _) => match validate_dev_targets(r.parent().unwrap_or(r), apply) {
            Ok(()) => items.push(item("worktree root", State::Already, r.display().to_string())),
            Err(e) => items.push(missing(
                "worktree root",
                "fix the folder, or `git config --local paddock.worktreeRoot <dev-targets>/wt`",
                e,
            )),
        },
        (None, Some(dir)) => {
            let root = dir.join("wt");
            dev_targets_dir = Some(dir.clone());
            match validate_dev_targets(&dir, apply) {
                Err(e) => items.push(missing(
                    "worktree root",
                    "name an existing writable folder: ./dev setup --dev-targets <folder>",
                    e,
                )),
                Ok(()) if !apply => items.push(missing(
                    "worktree root",
                    format!("./dev setup --dev-targets {}", dir.display()),
                    "not set",
                )),
                Ok(()) => match m.set_worktree_root(&root) {
                    Ok(()) => items.push(item("worktree root", State::Done, root.display().to_string())),
                    Err(e) => items.push(missing("worktree root", "run ./dev setup inside the repository's checkout", e)),
                },
            }
        }
        (None, None) => items.push(missing(
            "worktree root",
            "./dev setup --dev-targets <folder on the data disk>  (sets `git config --local paddock.worktreeRoot <folder>/wt`)",
            "no worktree root is set",
        )),
    }

    // 4. The git hooks.
    if m.hooks_installed() {
        items.push(item("git hooks", State::Already, "pre-push gate and Claude hook installed"));
    } else if !apply {
        items.push(missing("git hooks", "./dev setup (or ./dev hooks install)", "not installed"));
    } else {
        match m.install_hooks() {
            Ok(()) => items.push(item("git hooks", State::Done, "pre-push gate and Claude hook installed")),
            Err(e) => items.push(missing(
                "git hooks",
                "./dev hooks install, from a checkout built from origin/main (or --local)",
                e,
            )),
        }
    }

    // 5. Verification: what the local tools will do on this machine.
    let mut probe_env = env.clone();
    probe_env.insert(PADDOCK_SCCACHE_ENV_FILE.name.to_string(), file.display().to_string());
    let verdict = |name: &'static str, r: Result<String, String>, next: &str| match r {
        Ok(d) => item(name, State::Already, d),
        Err(e) => missing(name, next, e),
    };
    items.push(verdict(
        "S3 probe",
        m.probe_s3(&probe_env),
        "fix the item above it names (endpoint, keys, network), then ./dev setup --check",
    ));
    match dev_targets_dir {
        Some(dir) => items.push(verdict(
            "disk check",
            m.disk_check(&dir),
            "./dev disk report, then ./dev disk clean --dry-run",
        )),
        None => items.push(missing("disk check", "set the worktree root first", "no dev-targets folder")),
    }
    items.push(verdict("load", m.load(), "./dev load"));

    let ok = items.iter().all(|i| !matches!(i.state, State::Missing(_)));
    let mut text = String::new();
    for i in &items {
        let (label, next) = match &i.state {
            State::Already => ("already set", None),
            State::Done => ("set", None),
            State::Missing(next) => ("MISSING", Some(next)),
        };
        text.push_str(&format!("{label:<12} {}: {}\n", i.name, i.detail));
        if let Some(next) = next {
            text.push_str(&format!("{:<12} next step: {next}\n", ""));
        }
    }
    Ok(Outcome { text, items, ok })
}

/// The real machine: Gitea through curl, git, `./dev hooks install`, the sccache probe, the disk and the load.
struct RealMachine {
    root: PathBuf,
    server: String,
    repo: String,
    keys_from_stdin: bool,
    env: HashMap<String, String>,
}

impl RealMachine {
    fn git(&self, args: &[&str]) -> Result<String, String> {
        use crate::input_hash::Exec;
        crate::input_hash::Real.run("git", args, &self.root, None).map_err(|e| e.message)
    }
}

impl Machine for RealMachine {
    fn variables(&mut self) -> Result<Vec<(String, String)>, String> {
        let token = self
            .env
            .get("GITEA_TOKEN")
            .filter(|t| !t.is_empty())
            .ok_or("GITEA_TOKEN is not set")?
            .clone();
        let mut http = crate::wait::CurlHttp;
        fetch_variables(&mut http, &self.server, &self.repo, &token)
    }

    fn keys(&mut self) -> Result<Option<Keys>, String> {
        use std::io::{BufRead, IsTerminal};
        let stdin = std::io::stdin();
        if self.keys_from_stdin {
            let mut lines = stdin.lock().lines();
            let mut next = |what: &str| {
                lines
                    .next()
                    .ok_or(format!("standard input ended before the {what}"))?
                    .map_err(|e| e.to_string())
            };
            return Ok(Some(Keys {
                id: next("S3 access key id")?,
                secret: next("S3 secret access key")?,
            }));
        }
        if !stdin.is_terminal() {
            return Ok(None);
        }
        let id = prompt_secret("S3 access key id (not shown): ")?;
        let secret = prompt_secret("S3 secret access key (not shown): ")?;
        Ok(Some(Keys { id, secret }))
    }

    fn worktree_root(&self) -> Result<Option<PathBuf>, String> {
        let set = crate::git::Git::new(&self.root).setting(&["--local"], "paddock.worktreeRoot")?;
        Ok(set.filter(|v| !v.is_empty()).map(PathBuf::from))
    }

    fn set_worktree_root(&mut self, root: &Path) -> Result<(), String> {
        self.git(&["config", "--local", "paddock.worktreeRoot", &root.display().to_string()])
            .map(|_| ())
    }

    fn ask_dev_targets(&mut self) -> Option<PathBuf> {
        use std::io::{BufRead, IsTerminal};
        if self.keys_from_stdin || !std::io::stdin().is_terminal() {
            return None;
        }
        eprint!("dev-targets folder (worktrees and build folders, on a disk with room): ");
        let mut line = String::new();
        crate::log_text::or_warn(std::io::stdin().lock().read_line(&mut line), "what was typed is not known")?;
        let line = line.trim();
        (!line.is_empty()).then(|| PathBuf::from(line))
    }

    fn hooks_installed(&self) -> bool {
        crate::hook::install::is_installed(&crate::input_hash::Real, &self.root)
    }

    fn install_hooks(&mut self) -> Result<(), String> {
        crate::hook::install::command(&crate::hook::install::InstallArgs::at(&self.root))
            .map(|_| ())
            .map_err(|e| format!("{} {}", e.message, e.hint))
    }

    fn probe_s3(&mut self, env: &HashMap<String, String>) -> Result<String, String> {
        let (backend, fallback) = crate::local_sccache::choose(env, &|s3| crate::local_sccache::s3_alive(s3, env))?;
        match fallback {
            None => Ok(format!("the shared store answers ({})", backend.describe())),
            Some(f) => Err(f.why),
        }
    }

    fn disk_check(&mut self, dir: &Path) -> Result<String, String> {
        use crate::disk::check::{CheckArgs, run};
        let args = CheckArgs {
            paths: vec![dir.to_path_buf()],
            common: Default::default(),
        };
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let env = |k: &str| self.env.get(k).cloned();
        let code = run(&args, &env, &mut out, &mut err);
        let text = String::from_utf8_lossy(&out).trim().to_string();
        let note = String::from_utf8_lossy(&err)
            .lines()
            .find(|l| l.starts_with("::"))
            .unwrap_or("")
            .to_string();
        if code == 0 {
            Ok(if note.is_empty() { text } else { format!("{text} ({note})") })
        } else {
            Err(note)
        }
    }

    fn load(&mut self) -> Result<String, String> {
        use clap::Parser;
        #[derive(Parser)]
        struct W {
            #[command(flatten)]
            a: crate::load::LoadArgs,
        }
        let w = W::try_parse_from(["load", "--no-ci"]).map_err(|e| e.to_string())?;
        crate::load::command(&w.a)
            .map(|r| r.text.trim().to_string())
            .map_err(|e| format!("{} {}", e.message, e.hint))
    }
}

/// Reads one line from the terminal without echoing it (Unix: the terminal's echo flag is cleared and always restored).
#[cfg(unix)]
#[allow(unsafe_code)] // termios on descriptor 0: one get, one set, one restore
fn prompt_secret(prompt: &str) -> Result<String, String> {
    use std::io::BufRead;
    eprint!("{prompt}");
    let mut saved = std::mem::MaybeUninit::<libc::termios>::zeroed();
    // SAFETY: tcgetattr fills the struct for descriptor 0, a terminal (the caller checked); a failure leaves it unused.
    if unsafe { libc::tcgetattr(0, saved.as_mut_ptr()) } != 0 {
        return Err("the terminal's echo cannot be switched off; use --keys-from-stdin".into());
    }
    // SAFETY: tcgetattr succeeded, so the struct is filled.
    let saved = unsafe { saved.assume_init() };
    let mut quiet = saved;
    quiet.c_lflag &= !libc::ECHO;
    // SAFETY: sets the attributes just read, with ECHO cleared.
    if unsafe { libc::tcsetattr(0, libc::TCSANOW, &quiet) } != 0 {
        return Err("the terminal's echo cannot be switched off; use --keys-from-stdin".into());
    }
    let mut line = String::new();
    let read = std::io::stdin().lock().read_line(&mut line);
    // SAFETY: restores the attributes read above.
    unsafe { libc::tcsetattr(0, libc::TCSANOW, &saved) };
    eprintln!();
    read.map_err(|e| e.to_string())?;
    Ok(line.trim().to_string())
}

#[cfg(not(unix))]
fn prompt_secret(_prompt: &str) -> Result<String, String> {
    Err("a no-echo prompt is not available on this OS; use --keys-from-stdin".into())
}

/// `./dev setup`, against the real machine.
pub fn command(a: &SetupArgs) -> Result<Report, CliError> {
    let env: HashMap<String, String> = crate::process_env::vars().collect();
    let root = crate::repo_root::repo_root(a.root.as_deref())?;
    let mut machine = RealMachine {
        root,
        server: a.server.clone(),
        repo: a.repo.clone(),
        keys_from_stdin: a.keys_from_stdin,
        env: env.clone(),
    };
    let out = run(
        &Options {
            check: a.check,
            dev_targets: a.dev_targets.clone(),
        },
        &env,
        &mut machine,
    )?;
    let data = json!({
        "ok": out.ok,
        "items": out.items.iter().map(|i| json!({
            "name": i.name,
            "state": match &i.state { State::Already => "already set", State::Done => "set", State::Missing(_) => "missing" },
            "next": match &i.state { State::Missing(n) => Some(n.clone()), _ => None },
            "detail": i.detail,
        })).collect::<Vec<_>>(),
    });
    let report = Report::new(data, out.text.trim_end());
    Ok(if out.ok { report } else { report.with_exit(Exit::Failure) })
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    /// A key file whose rights nobody can tell counts as open, so they are set again.
    #[test]
    fn a_key_file_whose_rights_are_not_known_counts_as_open() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("keys");
        write_private(&file, "").unwrap();
        assert_eq!(open_to(&file), None, "the control");
        assert!(open_to(&d.path().join("gone")).is_some_and(|why| why.contains("is not known")));
    }
}
