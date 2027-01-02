//! `dev self hash`: the content address of the tool's binary (ADR 0022 §3.3).
//!
//! The hash is `git hash-object --stdin` over `git ls-tree HEAD -- <inputs>` followed by the `commit-hash:` and `release:`
//! lines of `<rustc> -vV` (in rustc's order) and [`flag_lines`] (the hashed environment variables and a digest of each cargo config
//! file), where `<inputs>` are the paths in `tools/paddock-dev/inputs.txt` and `<rustc>`
//! is the compiler cargo will use. The `./dev` wrapper computes the same value in shell (`./dev --wrapper-hash`); a test
//! runs both on one repository. When an input has uncommitted changes (`git status --porcelain --untracked-files=all`), the
//! hash cannot describe the files and the wrapper builds.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_ci_config::settings::PADDOCK_DEV_WRAPPER_HASH;
use paddock_cli::{CliError, Report};
use paddock_env::{There, there};
use paddock_proc::{Limits, command as proc_command, run_bounded};
use serde_json::json;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// The hash the binary was built from, when the wrapper passed it (`PADDOCK_DEV_HASH`).
pub const EMBEDDED: Option<&str> = embedded_from(include_str!(concat!(env!("OUT_DIR"), "/embedded_hash.txt")));

/// The hash in the file build.rs writes to OUT_DIR from `PADDOCK_DEV_HASH`: empty when the wrapper passed none (`option_env!` takes
/// only a literal, so the source names no variable, C175).
pub const fn embedded_from(file: &str) -> Option<&str> {
    if file.is_empty() { None } else { Some(file) }
}

/// The input paths of `inputs.txt`: one per line, `#` comments and blank lines skipped, no spaces, no absolute or `..` paths.
pub fn parse_inputs(text: &str) -> Result<Vec<String>, CliError> {
    let mut out = Vec::new();
    for line in text.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')) {
        let bad = line.contains(char::is_whitespace) || line.starts_with('/') || line.split('/').any(|p| p == "..") || line.contains('\\');
        if bad {
            return Err(
                CliError::failure(format!("inputs.txt: {line:?} is not a plain repository-relative path."))
                    .with_hint("Write one path per line, with / separators, no spaces and no `..`."),
            );
        }
        out.push(line.to_string());
    }
    Ok(out)
}

/// The `commit-hash:` and `release:` lines of `rustc -vV`, in the order rustc prints them, each ending in a newline.
pub fn compiler_lines(vv: &str) -> String {
    vv.lines()
        .map(|l| l.trim_end_matches('\r'))
        .filter(|l| l.starts_with("commit-hash:") || l.starts_with("release:"))
        .fold(String::new(), |mut acc, l| {
            acc.push_str(l);
            acc.push('\n');
            acc
        })
}

/// Whether an environment variable changes the compiled code and so is hashed: `RUSTFLAGS`, `CARGO_ENCODED_RUSTFLAGS`,
/// `CARGO_BUILD_*`, `CARGO_PROFILE_*` and `CARGO_TARGET_*`, except the build folder, the job count and the compiler (the `-vV` lines name that).
pub fn is_hashed_var(name: &str) -> bool {
    let listed = name == "RUSTFLAGS"
        || name == "CARGO_ENCODED_RUSTFLAGS"
        || name.starts_with("CARGO_BUILD_")
        || name.starts_with("CARGO_PROFILE_")
        || name.starts_with("CARGO_TARGET_");
    listed
        && !matches!(
            name,
            "CARGO_TARGET_DIR" | "CARGO_BUILD_JOBS" | "CARGO_BUILD_TARGET_DIR" | "CARGO_BUILD_RUSTC"
        )
}

/// What else changes the compiled code, as text: the hashed environment variables that are not empty as `NAME=value` lines
/// in byte order, then one `config-file <digest>` line per config (except those [`only_names_build_folder`] skips), the digest
/// being [`config_digest`]'s. The wrapper builds
/// the same text with `env | grep | sort` and `git hash-object`; trailing newlines are the caller's to trim. Configs are
/// reduced to digests because they can hold registry tokens, which must not travel in text a trace could print.
pub fn flag_lines(vars: &[(String, String)], config_digests: &[String]) -> String {
    let mut lines: Vec<String> = vars
        .iter()
        .filter(|(k, v)| is_hashed_var(k) && !v.is_empty())
        .map(|(k, v)| format!("{k}={v}"))
        .collect();
    lines.sort();
    let mut out: String = lines.iter().map(|l| format!("{l}\n")).collect();
    for d in config_digests {
        out.push_str(&format!("config-file {d}\n"));
    }
    out
}

/// Git's blob id of a config's text with carriage returns dropped.
fn config_digest(exec: &dyn Exec, root: &Path, text: &str) -> Result<String, CliError> {
    let out = exec.run("git", &["hash-object", "--stdin"], root, Some(text.replace('\r', "").as_bytes()))?;
    Ok(out.trim().to_string())
}

/// Whether a config sets nothing but the build folder or the compile wrapper (`target-dir` or `rustc-wrapper` in `[build]`, or the top-level dotted `build.` forms, and the
/// path remap of that folder that `ci_host::build_folder` writes next to it), besides blank lines and comments: such a file is not
/// hashed, because the build folder never changes the binary (as `CARGO_TARGET_DIR` does not; the remap only renames the folder in
/// the paths the binary embeds), and CI's build-folder action writes one next to the tool in the middle of a job. The remap is the one
/// line `rustflags = ['--remap-path-prefix=<folder>=/paddock-target']` under `[target.'cfg(all())']`; any other key there counts.
/// Read line by line exactly as the wrapper's awk does (`only_build_folder`), so any other table, key or an inline table counts.
pub fn only_names_build_folder(config: &str) -> bool {
    use crate::cargo_target::{REMAP_TABLE, REMAP_TARGET};
    let text = config.replace('\r', "");
    let mut section = String::new();
    let assigns = |line: &str, key: &str| {
        line.strip_prefix(key)
            .is_some_and(|rest| rest.trim_start_matches([' ', '\t']).starts_with('='))
    };
    let remap_line = |line: &str| {
        line.strip_prefix("rustflags = ['--remap-path-prefix=")
            .and_then(|rest| rest.strip_suffix(&format!("={REMAP_TARGET}']")))
            .is_some_and(|folder| !folder.contains('\''))
    };
    for line in text.lines().map(|l| l.trim_start_matches([' ', '\t'])) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if line.starts_with('[') {
            section = line.chars().filter(|c| !matches!(c, ' ' | '\t')).collect();
            if section != "[build]" && section != REMAP_TABLE {
                return false;
            }
            continue;
        }
        // `rustc-wrapper` (the local sccache's machine file names its shim there) changes which program compiles, never what it
        // compiles to: it does not count either. Mirrored in the `dev` wrapper's `only_build_folder`.
        let build_folder = (section == "[build]" && (assigns(line, "target-dir") || assigns(line, "rustc-wrapper")))
            || (section.is_empty() && (assigns(line, "build.target-dir") || assigns(line, "build.rustc-wrapper")))
            || (section == REMAP_TABLE && remap_line(line));
        if !build_folder {
            return false;
        }
    }
    true
}

/// The `rustc = "..."` of a `[build]` table (or a top-level dotted `build.rustc = `) in a cargo config, read line by line
/// exactly as the wrapper's awk does (so an inline table is not seen; the wrapper has the same limit).
pub fn build_rustc(config: &str) -> Option<String> {
    let mut section = String::new();
    for line in config.lines() {
        let trimmed = line.trim_start_matches([' ', '\t']);
        if trimmed.starts_with('[') {
            section = line.chars().filter(|c| !matches!(c, ' ' | '\t')).collect();
            continue;
        }
        let (key, wanted_section) = if section.is_empty() {
            ("build.rustc", "")
        } else {
            ("rustc", "[build]")
        };
        let Some(rest) = trimmed.strip_prefix(key) else { continue };
        let Some(value) = rest.trim_start_matches([' ', '\t']).strip_prefix('=') else {
            continue;
        };
        if section != wanted_section {
            continue;
        }
        let value = value.trim_start_matches([' ', '\t']);
        let value = value.strip_prefix('"').unwrap_or(value);
        let end = value
            .char_indices()
            .filter(|(_, c)| *c == '"')
            .map(|(i, _)| i)
            .find(|i| {
                let after = value[i + 1..].trim_start_matches([' ', '\t']);
                after.is_empty() || after.starts_with('#')
            })
            .unwrap_or(value.len());
        return Some(value[..end].to_string());
    }
    None
}

/// The `channel` of a `rust-toolchain.toml`'s text.
pub fn channel_of(text: &str) -> Option<String> {
    let t: toml::Table = text.parse().ok()?;
    t.get("toolchain")?.get("channel")?.as_str().map(str::to_string)
}

/// The compiler program cargo will use: `RUSTC`, `CARGO_BUILD_RUSTC`, then the first config (closest first) with a
/// `[build] rustc`, else `rustc`.
pub fn resolve_rustc(env: &dyn Fn(&str) -> Option<String>, configs: &[String]) -> String {
    let non_empty = |k: &str| env(k).filter(|v| !v.is_empty());
    non_empty("RUSTC")
        .or_else(|| non_empty("CARGO_BUILD_RUSTC"))
        .or_else(|| configs.iter().find_map(|c| build_rustc(c)))
        .unwrap_or_else(|| "rustc".to_string())
}

/// The config files cargo reads for the tool, closest first, as the wrapper lists them: `config.toml` and `config` in every
/// `.cargo` folder from the tool's own up to the filesystem root, the other `*.toml` files of the tool's `.cargo` (what
/// `include` pulls in), then `$CARGO_HOME`'s; only files that exist, without duplicates.
pub fn config_files(root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    configs_from(&root.join("tools/paddock-dev"), root, env)
}

/// [`config_files`] from the folder `start` upwards: from the folder above `root` they are the machine's alone, none of a commit's.
fn configs_from(start: &Path, root: &Path, env: &dyn Fn(&str) -> Option<String>) -> Vec<PathBuf> {
    let tool = root.join("tools/paddock-dev");
    let mut out: Vec<PathBuf> = Vec::new();
    let add = |out: &mut Vec<PathBuf>, p: PathBuf| {
        // One that cannot be looked at is an input all the same: reading it says why.
        let may_be = match there(p.metadata()) {
            There::Yes(m) => m.is_file(),
            There::No => false,
            There::NotKnown(_) => true,
        };
        if may_be && !out.contains(&p) {
            out.push(p);
        }
    };
    for dir in start.ancestors() {
        let cargo = dir.join(".cargo");
        add(&mut out, cargo.join("config.toml"));
        add(&mut out, cargo.join("config"));
        if dir == tool {
            let listed = match there(crate::look::listing(&cargo)) {
                There::Yes(entries) => entries,
                There::No => Vec::new(),
                // The folder stands for what is in it: reading it says why.
                There::NotKnown(_) => {
                    out.push(cargo.clone());
                    Vec::new()
                }
            };
            let mut others: Vec<_> = listed
                .iter()
                .map(|e| e.file_name())
                .filter(|n| n.to_string_lossy().ends_with(".toml") && n != "config.toml")
                .collect();
            others.sort();
            others.into_iter().for_each(|n| add(&mut out, cargo.join(n)));
        }
    }
    let cargo_home = env("CARGO_HOME")
        .map(PathBuf::from)
        .or_else(|| env("HOME").or_else(|| env("USERPROFILE")).map(|h| PathBuf::from(h).join(".cargo")));
    if let Some(home) = cargo_home {
        add(&mut out, home.join("config.toml"));
        add(&mut out, home.join("config"));
    }
    out
}

/// Runs programs for the hash: a port, so the computation is testable without a repository.
pub trait Exec {
    /// Runs `program args...` in `cwd` with `stdin` and returns standard output, or a message when it failed.
    fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError>;

    /// What `<program> -vV` says in `cwd`: the compiler that rustup finds from there, or that of the pin `toolchain`.
    fn compiler(&self, program: &str, toolchain: Option<&str>, cwd: &Path) -> Result<String, CliError> {
        match toolchain {
            None => self.run(program, &["-vV"], cwd, None),
            Some(t) => Err(CliError::failure(format!(
                "{program} of the toolchain {t} cannot be asked for here"
            ))),
        }
    }
}

/// The most one output pipe is read into: a reply past it ends the child's tree and is an error.
const MAX_REPLY: usize = 64 << 20;

/// Runs `cmd` with `bytes` on its standard input through paddock-proc's bounded runner (ADR 0108 G1: one runner that takes input,
/// its tree ended by identity, output read while it runs). A child that does not end within `limits`, or one that writes more
/// than [`MAX_REPLY`], is an error; the first names the last of its error output.
fn run_input(cmd: std::process::Command, bytes: &[u8], limits: Limits) -> std::io::Result<paddock_proc::Output> {
    run_input_noting(cmd, bytes, limits, &|_| {})
}

/// [`run_input`] that tells `on_start` the program's identity once it has started. The limit's clock starts after `on_start` returns,
/// so a test waits in it for the event its limit must come after (a helper process having reported) and never races the limit
/// against how fast the helper starts.
fn run_input_noting(
    cmd: std::process::Command,
    bytes: &[u8],
    limits: Limits,
    on_start: &dyn Fn(Option<paddock_proc::ProcessId>),
) -> std::io::Result<paddock_proc::Output> {
    let out = paddock_proc::run_bounded_with_input_noting(cmd, bytes.to_vec(), limits.max_output(MAX_REPLY).stop_on_cap(), on_start)
        .map_err(|e| std::io::Error::other(e.to_string()))?;
    ended(out)
}

/// A run that ended by itself, or why there is no answer.
fn ended(out: paddock_proc::Output) -> std::io::Result<paddock_proc::Output> {
    match out.outcome {
        paddock_proc::Outcome::Exited(_) => Ok(out),
        paddock_proc::Outcome::OutputCap => Err(std::io::Error::other(format!("it wrote more than {} MiB", MAX_REPLY >> 20))),
        paddock_proc::Outcome::TimedOut => {
            let why = not_finished(&out);
            Err(std::io::Error::new(std::io::ErrorKind::TimedOut, why))
        }
    }
}

/// Why there is no answer of a program that a limit ended; a silent one adds nothing.
fn not_finished(out: &paddock_proc::Output) -> String {
    let text = out.stderr().last_words();
    let keep: Vec<&str> = text.trim().lines().rev().take(5).collect();
    let said = keep.into_iter().rev().collect::<Vec<_>>().join(" | ");
    let said = if said.is_empty() {
        String::new()
    } else {
        format!("; its stderr so far: {said}")
    };
    format!("it {}{said}", out.unfinished().unwrap_or_default())
}

/// The real thing, through `paddock-proc` (stdin only for `git hash-object`, which reads it and ends).
pub struct Real;

impl Exec for Real {
    fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
        // What the program or the system said, and no cause of our own beside it: this place can't know one.
        let fail = |why: String| CliError::failure(format!("{program} {}: {why}", args.first().unwrap_or(&"")));
        let make = || {
            let mut cmd = crate::git_env::program(program);
            cmd.args(args).current_dir(cwd);
            cmd
        };
        let limits = Limits::hang_guarded();
        let out = match stdin {
            stdin if program == "git" => {
                let limits = limits.max_output(MAX_REPLY).stop_on_cap();
                let out = crate::git_env::run(make, stdin.map(<[u8]>::to_vec), limits, &|_| {}).map_err(|e| fail(e.to_string()))?;
                ended(out).map_err(|e| fail(e.to_string()))?
            }
            None => run_bounded(make(), limits).map_err(|e| fail(e.to_string()))?,
            Some(bytes) => run_input(make(), bytes, limits).map_err(|e| fail(e.to_string()))?,
        };
        if !out.success() {
            return Err(fail(out.stderr().shown().trim().to_string()));
        }
        if program == "no git"
            && let Some(words) = crate::git::left_out(args, &out.stderr().shown())
        {
            return Err(fail(words));
        }
        out.stdout().text().map_err(|cut| fail(cut.to_string()))
    }

    fn compiler(&self, program: &str, toolchain: Option<&str>, cwd: &Path) -> Result<String, CliError> {
        let Some(toolchain) = toolchain else {
            return self.run(program, &["-vV"], cwd, None);
        };
        let fail = |why: String| CliError::failure(format!("{program} of the toolchain {toolchain}: {why}"));
        let mut cmd = proc_command(program);
        // The variable outranks every pin file and override; a question installs nothing.
        cmd.arg("-vV")
            .current_dir(cwd)
            .env("RUSTUP_TOOLCHAIN", toolchain)
            .env("RUSTUP_AUTO_INSTALL", "0");
        let out = run_bounded(cmd, Limits::hang_guarded()).map_err(|e| fail(e.to_string()))?;
        if !out.success() {
            return Err(fail(out.stderr().shown().trim().to_string()));
        }
        out.stdout().text().map_err(|cut| fail(cut.to_string()))
    }
}

/// The computed input hash.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InputHash {
    /// The content address.
    pub hash: String,
    /// The compiler lines that went into it.
    pub compiler: String,
    /// An input has uncommitted changes: the wrapper builds instead of using the hash.
    pub dirty: bool,
    /// The paths hashed.
    pub inputs: Vec<String>,
}

/// The texts of cargo's config files. One that can't be read is an error: a hash without it would be that of other settings.
fn texts_of(files: &[PathBuf]) -> Result<Vec<String>, CliError> {
    let mut texts = Vec::new();
    for file in files {
        match there(std::fs::read_to_string(file)) {
            There::Yes(text) => texts.push(text),
            There::No => {}
            There::NotKnown(e) => {
                return Err(
                    CliError::failure(format!("cargo reads {}, and it cannot be read here: {e}.", file.display()))
                        .with_hint("Repair the file or give this user the right to read it, then run it again."),
                );
            }
        }
    }
    Ok(texts)
}

/// The toolchain half of every hash this module builds: the `commit-hash:` and `release:` lines of the `rustc` cargo will use, run in
/// `cwd`, and [`flag_lines`] (the hashed environment variables and a digest of each cargo config). The tool's own hash and the
/// repository model's node hashes (ADR 0117 §5) share it.
pub fn toolchain(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
    cwd: &Path,
) -> Result<(String, String), CliError> {
    let configs = texts_of(&config_files(root, env))?;
    toolchain_of(exec, env, vars, root, &configs, None, cwd)
}

/// [`toolchain`] with the texts of the cargo configs, and the pin when it is not the one that rustup finds from `cwd`.
fn toolchain_of(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
    configs: &[String],
    pin: Option<&str>,
    cwd: &Path,
) -> Result<(String, String), CliError> {
    let compiler = compiler_lines(&exec.compiler(&resolve_rustc(env, configs), pin, cwd)?);
    let digests = configs
        .iter()
        .filter(|c| !only_names_build_folder(c))
        .map(|c| config_digest(exec, root, c))
        .collect::<Result<Vec<_>, _>>()?;
    Ok((compiler, flag_lines(vars, &digests)))
}

/// The folder's name (`<version>-<host>`) when `RUSTUP_TOOLCHAIN` holds the path of a toolchain that `./dev` installed for itself, because
/// rustup's own was never finished (`use_own` in `dev`).
fn own_toolchain(named: &str) -> Option<&str> {
    let mut parts = named.rsplit(['/', '\\']);
    let name = parts.next().filter(|n| !n.is_empty())?;
    (parts.next() == Some("toolchains") && parts.next() == Some(".paddock-own")).then_some(name)
}

/// [`toolchain`] as a clean checkout of the commit `rev` has it: its cargo configs and its compiler pin come from the commit, the configs
/// above the repository and in `CARGO_HOME` from the machine. The compiler is asked outside the checkout, so nothing that the checkout
/// names is started.
fn toolchain_at(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
    tool_dir: &str,
    rev: &str,
) -> Result<(String, String), CliError> {
    const PINS: [&str; 2] = ["rust-toolchain.toml", "rust-toolchain"];
    // What stands above the checkout is found by its folders: `.` has none, and `..` would name one that isn't above.
    let root = &paddock_env::winpath::real(root)
        .map_err(|e| CliError::failure(format!("the folder {} could not be resolved: {e}", root.display())))?;
    // The folders of the commit, closest first, each as the start of a path.
    let dirs: Vec<String> = std::iter::successors(Some(tool_dir), |d| d.rsplit_once('/').map(|(up, _)| up))
        .map(|d| format!("{d}/"))
        .chain([String::new()])
        .collect();
    let asked: Vec<String> = dirs
        .iter()
        .flat_map(|d| [".cargo"].iter().chain(&PINS).map(move |n| format!("{d}{n}")))
        .collect();
    let mut args = vec!["ls-tree", "-r", "-z", "--name-only", rev, "--"];
    args.extend(asked.iter().map(String::as_str));
    let listed = exec.run("git", &args, root, None)?;
    let held: Vec<&str> = listed.split('\0').filter(|n| !n.is_empty()).collect();
    // per-item: a handful of small files, once per question.
    let read = |path: &str| exec.run("git", &["show", &format!("{rev}:{path}")], root, None);

    let mut configs = Vec::new();
    for (i, dir) in dirs.iter().enumerate() {
        let cargo = format!("{dir}.cargo/");
        let mut names = vec!["config.toml", "config"];
        if i == 0 {
            // git lists them in byte order.
            let others = held.iter().filter_map(|h| h.strip_prefix(cargo.as_str()));
            names.extend(others.filter(|n| n.ends_with(".toml") && *n != "config.toml" && !n.contains('/')));
        }
        for path in names.iter().map(|n| format!("{cargo}{n}")) {
            if held.contains(&path.as_str()) {
                configs.push(read(&path)?);
            }
        }
    }
    if let Some(above) = root.parent() {
        let machine = configs_from(above, root, env);
        configs.extend(texts_of(&machine)?);
    }

    // The variable outranks the file, in the commit's own checkout too. Only `./dev`'s own toolchain counts for the version that it is.
    let named = env("RUSTUP_TOOLCHAIN").filter(|t| !t.is_empty());
    let own = named.as_deref().and_then(own_toolchain);
    let chosen = named.is_some() && own.is_none();
    let pin = dirs
        .iter()
        .flat_map(|d| PINS.iter().map(move |n| format!("{d}{n}")))
        .find(|p| !chosen && held.contains(&p.as_str()));
    let pin = match pin {
        None => None,
        Some(path) => Some(
            channel_of(&read(&path)?)
                .ok_or_else(|| CliError::failure(format!("{path} of {rev} names no channel, so its compiler is not known")))?,
        ),
    };
    let is_own = |pin: &String| {
        own.and_then(|o| o.strip_prefix(pin.as_str()))
            .is_some_and(|host| host.starts_with('-'))
    };
    let pin = if pin.as_ref().is_some_and(is_own) { named.clone() } else { pin };
    let outside = root.ancestors().last().unwrap_or(root.as_path());
    toolchain_of(exec, env, vars, root, &configs, pin.as_deref(), outside)
}

/// Computes the hash for the repository at `root`.
pub fn compute(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
) -> Result<InputHash, CliError> {
    compute_for(exec, env, vars, root, "tools/paddock-dev")
}

/// [`compute`] for another tool of the repository: the same hash over the `inputs.txt` in its folder `tool_dir`
/// (relative to `root`), so a tool built on demand is cached under its own content address.
pub fn compute_for(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
    tool_dir: &str,
) -> Result<InputHash, CliError> {
    compute_at(exec, env, vars, root, tool_dir, "HEAD")
}

/// [`compute_for`] for the commit `rev`: the hash that a clean checkout of it computes, whatever the checkout at `root` holds
/// ([`toolchain_at`]). For example that of `origin/main`'s tool, which `./dev land` runs the push check with (user decision 758). The
/// `dirty` flag still describes the checkout's own files, so it is only meaningful for `HEAD`.
pub fn compute_at(
    exec: &dyn Exec,
    env: &dyn Fn(&str) -> Option<String>,
    vars: &[(String, String)],
    root: &Path,
    tool_dir: &str,
    rev: &str,
) -> Result<InputHash, CliError> {
    let tool = root.join(tool_dir);
    // The input list is the commit's own: another commit may hash other paths.
    let list = if rev == "HEAD" {
        std::fs::read_to_string(tool.join("inputs.txt")).map_err(|e| {
            CliError::failure(format!("{tool_dir}/inputs.txt could not be read: {e}."))
                .with_hint("Run ./dev inside the Paddock repository.")
        })?
    } else {
        exec.run("git", &["show", &format!("{rev}:{tool_dir}/inputs.txt")], root, None)?
    };
    let inputs = parse_inputs(&list)?;
    let (compiler, flags) = if rev == "HEAD" {
        toolchain(exec, env, vars, root, &tool)?
    } else {
        toolchain_at(exec, env, vars, root, tool_dir, rev)?
    };
    let mut git_args: Vec<&str> = vec!["ls-tree", rev, "--"];
    git_args.extend(inputs.iter().map(String::as_str));
    let tree = exec.run("git", &git_args, root, None)?;
    let hash = exec
        .run(
            "git",
            &["hash-object", "--stdin"],
            root,
            Some(format!("{tree}{compiler}{}\n", flags.trim_end_matches('\n')).as_bytes()),
        )?
        .trim()
        .to_string();
    let mut status_args: Vec<&str> = vec!["status", "--porcelain", "--untracked-files=all", "--"];
    status_args.extend(inputs.iter().map(String::as_str));
    let dirty = !exec.run("git", &status_args, root, None)?.trim().is_empty();
    Ok(InputHash {
        hash,
        compiler,
        dirty,
        inputs,
    })
}

/// `dev self hash`.
pub fn command() -> Result<Report, CliError> {
    let cwd = crate::repo_root::here()?;
    let env = crate::process_env::env_text;
    let root = Real
        .run("git", &["rev-parse", "--show-toplevel"], &cwd, None)
        .map_err(|e| e.with_hint("Run ./dev inside the Paddock repository."))?;
    let vars = crate::process_env::env_pairs();
    let h = compute(&Real, &env, &vars, Path::new(root.trim()))?;
    let wrapper = env(PADDOCK_DEV_WRAPPER_HASH.name);
    let text = format!(
        "hash     {}\nwrapper  {}\nembedded {}\ndirty    {}",
        h.hash,
        wrapper.as_deref().unwrap_or("-"),
        EMBEDDED.unwrap_or("-"),
        h.dirty
    );
    Ok(Report::new(
        json!({"hash": h.hash, "wrapper": wrapper, "embedded": EMBEDDED, "dirty": h.dirty, "compiler": h.compiler.lines().collect::<Vec<_>>(), "inputs": h.inputs}),
        text,
    ))
}

/// SHA-256 over length-prefixed fields, as lower-case hex: two field lists differ in the key whenever they differ in any field or in
/// where the fields split.
pub fn digest(fields: &[String]) -> String {
    let mut h = Sha256::new();
    for f in fields {
        h.update((f.len() as u64).to_le_bytes());
        h.update(f.as_bytes());
    }
    hex(&h.finalize())
}

/// Lower-case hex of `bytes`.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::cell::RefCell;

    /// The binary embeds the `PADDOCK_DEV_HASH` the build ran with (cargo gives rustc the same environment, and build.rs keeps
    /// `rerun-if-env-changed` for it), and nothing when none was passed.
    #[test]
    fn the_embedded_hash_is_the_build_time_hash_variable() {
        let built = option_env!("PADDOCK_DEV_HASH").filter(|h| !h.is_empty());
        assert_eq!(EMBEDDED, built);
    }

    /// Case: the wrapper passed no hash, the file is empty, nothing is embedded.
    #[test]
    fn an_empty_hash_file_embeds_nothing() {
        assert_eq!(embedded_from(""), None);
    }

    /// Case: the wrapper passed `PADDOCK_DEV_HASH=abc123`, the file holds it, and it is the embedded hash.
    #[test]
    fn a_hash_in_the_file_is_the_embedded_hash() {
        assert_eq!(embedded_from("abc123"), Some("abc123"));
    }

    /// The child echoes more than a pipe holds: its output must be read while it runs, or it blocks until the limit.
    #[cfg(unix)]
    #[test]
    fn the_digest_depends_on_where_fields_split() {
        assert_ne!(digest(&["ab".into(), "c".into()]), digest(&["a".into(), "bc".into()]));
        assert_eq!(digest(&["a".into()]), digest(&["a".into()]));
    }

    #[test]
    fn a_run_with_input_reads_a_large_reply_while_the_child_runs() {
        let bytes = vec![b'x'; 1 << 20];
        let out = run_input(proc_command("cat"), &bytes, Limits::hang_guarded()).expect("finishes");
        assert_eq!(out.stdout().bytes().unwrap().len(), bytes.len());
    }

    #[test]
    fn a_program_that_met_its_limit_is_told_with_its_own_words_and_a_silent_one_with_none() {
        use paddock_proc::{Outcome, Output};
        let told = |words| {
            let out = Output::fake(Outcome::TimedOut, "", words).stopped();
            not_finished(&out)
        };
        assert_eq!(told(""), "it was ended, because it did not get on within its limits");
        assert_eq!(
            told("a\nb\n"),
            "it was ended, because it did not get on within its limits; its stderr so far: a | b"
        );
    }

    #[test]
    fn inputs_skip_comments_and_refuse_odd_paths() {
        assert_eq!(parse_inputs("# c\n\n a/b \ncrates/x\n").unwrap(), ["a/b", "crates/x"]);
        for bad in ["/abs", "a/../b", "a b", "a\\b"] {
            assert!(parse_inputs(bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn only_release_and_commit_hash_count_and_host_does_not() {
        let a = "rustc 1.99.0 (abc 2026-01-01)\nbinary: rustc\ncommit-hash: abc\ncommit-date: x\nhost: aarch64-apple-darwin\nrelease: 1.99.0\nLLVM version: 22\n";
        assert_eq!(compiler_lines(a), "commit-hash: abc\nrelease: 1.99.0\n");
        let other_host = a.replace("aarch64-apple-darwin", "x86_64-pc-windows-msvc").replace('\n', "\r\n");
        assert_eq!(compiler_lines(&other_host), compiler_lines(a));
        assert_ne!(compiler_lines(&a.replace("1.99.0", "1.99.1")), compiler_lines(a));
        assert_ne!(compiler_lines(&a.replace("abc", "abd")), compiler_lines(a));
    }

    #[test]
    fn a_config_that_only_names_the_compile_wrapper_or_the_build_folder_is_not_hashed_and_anything_else_is() {
        let wrapper = |p: &str| format!("# Written by a tool\n[build]\nrustc-wrapper = \"{p}\"\n");
        assert!(only_names_build_folder(&wrapper("/a/0.20.1/shim/sccache")));
        assert!(only_names_build_folder(&wrapper("/b/0.22.0/shim/sccache")));
        assert!(only_names_build_folder("build.rustc-wrapper = \"/w\"\nbuild.target-dir = \"t\"\n"));
        // Another target, a flag, a job count or any other table still counts.
        assert!(!only_names_build_folder(&format!(
            "{}target = \"wasm32-unknown-unknown\"\n",
            wrapper("/w")
        )));
        assert!(!only_names_build_folder(&format!("{}rustflags = [\"-Cx\"]\n", wrapper("/w"))));
        assert!(!only_names_build_folder(&format!("{}[target.x]\nlinker = \"l\"\n", wrapper("/w"))));
        assert!(!only_names_build_folder("[build]\nrustc-wrapperx = \"w\"\n"));
    }

    #[test]
    fn build_rustc_reads_only_the_build_table() {
        assert_eq!(build_rustc("[build]\nrustc = \"/x/rustc\"\n").as_deref(), Some("/x/rustc"));
        assert_eq!(
            build_rustc("[target.x]\nrustc = \"no\"\n[ build ]\n  rustc=\"/y\"  # why\n").as_deref(),
            Some("/y")
        );
        assert_eq!(build_rustc("[build]\nrustc = \"a\\\"b\"\n").as_deref(), Some("a\\\"b"));
        assert_eq!(build_rustc("[build]\nrustc = \"/z\" \n").as_deref(), Some("/z"));
        assert_eq!(build_rustc("[build]\nrustc-wrapper = \"w\"\njobs = 2\n"), None);
        assert_eq!(build_rustc("rustc = \"top\"\n"), None);
        assert_eq!(build_rustc("build.rustc = \"/dotted\"\n[x]\n").as_deref(), Some("/dotted"));
        assert_eq!(build_rustc("[x]\nbuild.rustc = \"no\"\n"), None);
        assert_eq!(build_rustc("[build]\nrustc = bare\n").as_deref(), Some("bare"));
    }

    #[test]
    fn hashed_variables_and_whole_configs_change_the_hashed_text() {
        let var = |k: &str, v: &str| (k.to_string(), v.to_string());
        assert_eq!(flag_lines(&[], &[]), "");
        let vars = [
            var("RUSTFLAGS", "-C target-cpu=native"),
            var("CARGO_PROFILE_RELEASE_LTO", "fat"),
            var("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", "-Cx"),
            var("CARGO_BUILD_TARGET", "wasm32-unknown-unknown"),
            var("CARGO_ENCODED_RUSTFLAGS", ""),
            var("CARGO_TARGET_DIR", "/ignored"),
            var("CARGO_BUILD_JOBS", "2"),
            var("PATH", "/bin"),
        ];
        assert_eq!(
            flag_lines(&vars, &[]),
            "CARGO_BUILD_TARGET=wasm32-unknown-unknown\nCARGO_PROFILE_RELEASE_LTO=fat\nCARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS=-Cx\nRUSTFLAGS=-C target-cpu=native\n"
        );
        let digests = vec!["d1".to_string(), "d2".to_string()];
        assert_eq!(flag_lines(&[], &digests), "config-file d1\nconfig-file d2\n");
    }

    #[test]
    fn rustc_resolution_order_is_env_then_config_then_path() {
        let env =
            |pairs: &'static [(&'static str, &'static str)]| move |k: &str| pairs.iter().find(|(n, _)| *n == k).map(|(_, v)| v.to_string());
        let cfg = vec![
            "[build]\nrustc = \"from-config\"\n".to_string(),
            "[build]\nrustc = \"farther\"\n".to_string(),
        ];
        assert_eq!(resolve_rustc(&env(&[("RUSTC", "r"), ("CARGO_BUILD_RUSTC", "c")]), &cfg), "r");
        assert_eq!(resolve_rustc(&env(&[("RUSTC", ""), ("CARGO_BUILD_RUSTC", "c")]), &cfg), "c");
        assert_eq!(resolve_rustc(&env(&[]), &cfg), "from-config");
        assert_eq!(
            resolve_rustc(&env(&[]), &["[build]\njobs = 1\n".to_string(), cfg[1].clone()]),
            "farther"
        );
        assert_eq!(resolve_rustc(&env(&[]), &[]), "rustc");
    }

    #[test]
    fn config_files_go_closest_first_include_the_tools_toml_files_and_end_with_cargo_home() {
        let d = tempfile::tempdir().unwrap();
        let (root, home) = (d.path().join("repo"), d.path().join("ch"));
        let w = |p: &Path, text: &str| {
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        w(&root.join("tools/paddock-dev/.cargo/config.toml"), "a");
        w(&root.join("tools/paddock-dev/.cargo/ci.toml"), "b");
        w(&root.join("tools/paddock-dev/.cargo/note.txt"), "c");
        w(&root.join(".cargo/config"), "d");
        w(&d.path().join(".cargo/config.toml"), "above the repository");
        w(&home.join("config.toml"), "e");
        let env = |k: &str| (k == "CARGO_HOME").then(|| home.display().to_string());
        let names: Vec<String> = config_files(&root, &env)
            .iter()
            .map(|p| paddock_testkit::path::text(p.strip_prefix(d.path()).unwrap()))
            .collect();
        assert_eq!(
            names,
            [
                "repo/tools/paddock-dev/.cargo/config.toml",
                "repo/tools/paddock-dev/.cargo/ci.toml",
                "repo/.cargo/config",
                ".cargo/config.toml",
                "ch/config.toml"
            ]
        );
        // CARGO_HOME that is also an ancestor's `.cargo` is listed once; HOME is the fallback.
        let same = |k: &str| (k == "CARGO_HOME").then(|| d.path().join(".cargo").display().to_string());
        assert_eq!(
            config_files(&root, &same)
                .iter()
                .filter(|p| p.ends_with(".cargo/config.toml"))
                .count(),
            2
        );
        let via_home = |k: &str| (k == "HOME").then(|| d.path().display().to_string());
        assert_eq!(config_files(&root, &via_home).len(), 4);
    }

    /// Cargo reads the file or the folder, so a hash without it would be that of other settings.
    #[test]
    fn a_config_of_cargo_that_cannot_be_read_is_an_error_and_one_that_is_not_there_is_none() {
        let d = tempfile::tempdir().unwrap();
        let file = d.path().join("tools/paddock-dev/.cargo/config.toml");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, b"\xff").unwrap();
        let none = |_: &str| None;
        let why = texts_of(&config_files(d.path(), &none)).unwrap_err();
        assert!(
            why.message.contains("config.toml") && why.message.contains("cannot be read"),
            "{why}"
        );
        std::fs::write(&file, "a").unwrap();
        assert_eq!(texts_of(&[file, d.path().join("none")]).unwrap(), ["a"]);
        #[cfg(unix)]
        {
            if !paddock_testkit::file_rights_hold() {
                paddock_testkit::not_measured!("this user may pass over the rights of a folder", "run it as another user");
            }
            let folder = d.path().join("tools/paddock-dev/.cargo");
            let _rights = paddock_testkit::shut_folder(&folder, 0o300);
            let why = texts_of(&config_files(d.path(), &none)).unwrap_err();
            assert!(why.message.contains("tools/paddock-dev/.cargo, and it cannot be read"), "{why}");
        }
    }

    /// Scripted programs: answers by program and first argument, and records the stdin of `hash-object`.
    struct Fake {
        rustc: String,
        tree: String,
        status: String,
        stdin_seen: RefCell<Vec<String>>,
    }

    impl Exec for Fake {
        fn run(&self, program: &str, args: &[&str], _cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
            match (program, args.first().copied()) {
                ("git", Some("ls-tree")) => Ok(self.tree.clone()),
                ("git", Some("status")) => Ok(self.status.clone()),
                ("git", Some("hash-object")) => {
                    let text = String::from_utf8_lossy(stdin.unwrap_or_default()).into_owned();
                    self.stdin_seen.borrow_mut().push(text.clone());
                    Ok(format!("hash-of-{}\n", text.len()))
                }
                (p, Some("-vV")) if p == self.rustc => Ok("commit-hash: c1\nhost: h\nrelease: 1.0\n".to_string()),
                _ => Err(CliError::failure("unexpected program")),
            }
        }
    }

    fn repo() -> tempfile::TempDir {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(d.path().join("tools/paddock-dev")).unwrap();
        std::fs::write(d.path().join("tools/paddock-dev/inputs.txt"), "# x\ntools/paddock-dev\ncrates/a\n").unwrap();
        d
    }

    #[test]
    fn compute_hashes_the_tree_and_the_compiler_lines_and_reports_dirt() {
        let d = repo();
        let fake = Fake {
            rustc: "rustc".into(),
            tree: "T\n".into(),
            status: " M tools/paddock-dev/src/x.rs\n".into(),
            stdin_seen: RefCell::default(),
        };
        let h = compute(&fake, &|_: &str| None, &[], d.path()).unwrap();
        assert_eq!(fake.stdin_seen.borrow()[0], "T\ncommit-hash: c1\nrelease: 1.0\n\n");
        assert!(h.dirty && h.inputs == ["tools/paddock-dev", "crates/a"] && h.hash.starts_with("hash-of-"));
        let clean = Fake {
            status: "\n".into(),
            ..fake
        };
        assert!(!compute(&clean, &|_: &str| None, &[], d.path()).unwrap().dirty);
    }

    /// `./dev land` runs the push check with main's tool (user decision 758): the hash of another commit is the hash its own checkout
    /// gives, read from that commit's tree and input list, never from the files checked out.
    #[test]
    fn the_hash_at_another_commit_is_the_hash_that_commit_gives_as_head() {
        struct GitAndRustc;
        impl Exec for GitAndRustc {
            fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
                if program == "rustc" {
                    return Ok("commit-hash: c1\nrelease: 1.0\n".into());
                }
                Real.run(program, args, cwd, stdin)
            }
        }
        let d = repo();
        let root = d.path();
        let git = |args: &[&str]| {
            let out = crate::git_env::git()
                .args([
                    "-c",
                    "user.name=t",
                    "-c",
                    "user.email=t@example.invalid",
                    "-c",
                    "commit.gpgsign=false",
                ])
                .args(args)
                .current_dir(root)
                .output()
                .unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
            String::from_utf8_lossy(&out.stdout).trim().to_string()
        };
        git(&["init", "-q"]);
        std::fs::write(root.join("tools/paddock-dev/a.rs"), "one\n").unwrap();
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "one"]);
        let first = git(&["rev-parse", "HEAD"]);
        let at_first = compute(&GitAndRustc, &|_: &str| None, &[], root).unwrap().hash;
        std::fs::write(root.join("tools/paddock-dev/a.rs"), "two\n").unwrap();
        // The newer commit hashes one more input: the older commit's own list is the one read.
        std::fs::write(root.join("tools/paddock-dev/inputs.txt"), "tools/paddock-dev\ncrates/a\ncrates/b\n").unwrap();
        git(&["commit", "-qam", "two"]);
        let head = compute(&GitAndRustc, &|_: &str| None, &[], root).unwrap();
        let back = compute_at(&GitAndRustc, &|_: &str| None, &[], root, "tools/paddock-dev", &first).unwrap();
        assert_eq!(back.hash, at_first, "the older commit's hash, read at it");
        assert_ne!(head.hash, at_first, "positive control: the commits' tools differ");
        assert_eq!(back.inputs, ["tools/paddock-dev", "crates/a"], "its own input list");
    }

    /// A red proof is pushed from a worktree whose compiler pin and cargo configuration differ from main's (roadmap 1810): the hash of
    /// main's tool is the one main's own checkout computes, and nothing that the worktree names is asked.
    #[test]
    fn the_hash_at_another_commit_takes_its_compiler_and_cargo_configuration_too() {
        /// `rustc` as rustup starts it: the pin of the closest file above the working folder, or the one it was given.
        struct GitAndRustup;
        impl Exec for GitAndRustup {
            fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
                if program == "git" {
                    return Real.run(program, args, cwd, stdin);
                }
                let pin = cwd
                    .ancestors()
                    .find_map(|d| std::fs::read_to_string(d.join("rust-toolchain.toml")).ok());
                Ok(format!(
                    "release: {program} {}\n",
                    pin.and_then(|t| channel_of(&t)).unwrap_or_default()
                ))
            }
            fn compiler(&self, program: &str, toolchain: Option<&str>, cwd: &Path) -> Result<String, CliError> {
                match toolchain {
                    Some(t) => Ok(format!("release: {program} {t}\n")),
                    None => self.run(program, &["-vV"], cwd, None),
                }
            }
        }
        let d = repo();
        let root = d.path();
        let git = |args: &[&str]| {
            let who = [
                "-c",
                "user.name=t",
                "-c",
                "user.email=t@example.invalid",
                "-c",
                "commit.gpgsign=false",
            ];
            let args: Vec<&str> = who.iter().chain(args).copied().collect();
            Real.run("git", &args, root, None).unwrap()
        };
        let write = |path: &str, text: &str| {
            let p = root.join(path);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, text).unwrap();
        };
        let pin = |channel: &str| write("rust-toolchain.toml", &format!("[toolchain]\nchannel = \"{channel}\"\n"));
        let hash = |rev: &str| {
            compute_at(&GitAndRustup, &|_: &str| None, &[], root, "tools/paddock-dev", rev)
                .map(|h| h.hash)
                .map_err(|e| e.text())
        };
        git(&["init", "-q"]);
        pin("1.0.0");
        write(".cargo/config.toml", "[target.x]\nlinker = \"one\"\n");
        write("tools/paddock-dev/.cargo/more.toml", "[net]\noffline = true\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "main"]);
        git(&["branch", "main-copy"]);
        let own = hash("HEAD").unwrap();
        assert_eq!(hash("main-copy").unwrap(), own, "the same files give one hash");
        // The worktree goes on, one thing at a time: main's hash stays, its own moves.
        let differs: [(&str, &dyn Fn()); 4] = [
            ("the compiler", &|| pin("2.0.0")),
            ("the configuration", &|| {
                write(".cargo/config.toml", "[target.x]\nlinker = \"two\"\n")
            }),
            ("the compiler program", &|| {
                write(".cargo/config.toml", "[build]\nrustc = \"./other\"\n")
            }),
            ("a file that main does not have", &|| {
                write("tools/.cargo/config.toml", "[net]\nretry = 9\n")
            }),
        ];
        let mut last = own.clone();
        for (what, change) in differs {
            change();
            let now = hash("HEAD").unwrap();
            assert_ne!(now, last, "positive control: {what} counts");
            last = now;
            assert_eq!(hash("main-copy").unwrap(), own, "{what} of the worktree is not main's");
        }
        // What the variable names outranks the pin. A toolchain of `./dev`'s own is one version: for a commit with another pin it is as if
        // nobody had named one.
        let named = |toolchain: &str| {
            let env = |name: &str| (name == "RUSTUP_TOOLCHAIN").then(|| toolchain.to_string());
            compute_at(&GitAndRustup, &env, &[], root, "tools/paddock-dev", "main-copy")
                .unwrap()
                .hash
        };
        assert_eq!(named("/h/.paddock-own/toolchains/2.0.0-h"), own);
        assert_eq!(named("C:\\h\\.paddock-own\\toolchains\\1.0.01-h"), own, "1.0.0 is not 1.0.01");
        for path in [
            "/h/.paddock-own/toolchains/1.0.0-h",
            "C:\\h\\.paddock-own\\toolchains\\1.0.0-h",
            "nightly",
            "/h/toolchains/2.0.0-h",
        ] {
            assert_ne!(named(path), own, "{path} is asked itself");
        }
        // A pin without a channel (a `path` names a folder of programs) is not known, never the default compiler.
        write("rust-toolchain.toml", "[toolchain]\npath = \"x\"\n");
        git(&["add", "-A"]);
        git(&["commit", "-q", "-m", "path"]);
        git(&["branch", "path"]);
        let why = hash("path").unwrap_err();
        assert!(why.contains("rust-toolchain.toml of path names no channel"), "{why}");
    }

    /// However the checkout is spelled (`--root .`, a path with `..`), the configs above it and the folder that the compiler is asked in
    /// are the same.
    #[test]
    fn the_hash_at_another_commit_does_not_depend_on_how_the_root_is_spelled() {
        /// A commit without configs or pin. Keeps what is hashed and where the compiler is asked.
        #[derive(Default)]
        struct Seen(RefCell<Vec<String>>);
        impl Exec for Seen {
            fn run(&self, program: &str, args: &[&str], cwd: &Path, stdin: Option<&[u8]>) -> Result<String, CliError> {
                match (program, args[0]) {
                    ("git", "show") => Ok("tools/paddock-dev\n".into()),
                    ("git", "ls-tree" | "status") => Ok(String::new()),
                    ("git", "hash-object") => {
                        let text = String::from_utf8_lossy(stdin.unwrap_or_default()).into_owned();
                        self.0.borrow_mut().push(text.clone());
                        Ok(format!("hash-of-{}\n", text.len()))
                    }
                    ("rustc", "-vV") => {
                        self.0.borrow_mut().push(format!("asked in {}", cwd.display()));
                        Ok("release: 1.0\n".into())
                    }
                    _ => Err(CliError::failure("unexpected program")),
                }
            }
        }
        let seen = |root: &Path| {
            let seen = Seen::default();
            compute_at(&seen, &|_: &str| None, &[], root, "tools/paddock-dev", "rev").unwrap();
            seen.0.into_inner()
        };
        // The working folder of a test is the crate's, which has a config of its own: it is the checkout's here, not one above it.
        let here = std::env::current_dir().unwrap();
        assert!(here.join(".cargo/config.toml").try_exists().unwrap());
        assert_eq!(seen(Path::new(".")), seen(&here));

        let d = tempfile::tempdir().unwrap();
        let root = d.path().join("repo");
        for (folder, text) in [(d.path(), "[net]\nretry = 1\n"), (&root, "[net]\nretry = 2\n")] {
            std::fs::create_dir_all(folder.join(".cargo")).unwrap();
            std::fs::write(folder.join(".cargo/config.toml"), text).unwrap();
        }
        std::fs::create_dir(root.join("sub")).unwrap();
        let plain = seen(&root);
        assert!(plain.iter().any(|s| s.contains("retry = 1")), "{plain:?}");
        assert_eq!(seen(&root.join("sub").join("..")), plain);
    }

    /// The pin goes to rustup, which installs nothing for a question.
    #[cfg(unix)]
    #[test]
    fn the_real_compiler_gets_the_pin_and_installs_nothing() {
        let d = tempfile::tempdir().unwrap();
        let rustc = d.path().join("rustc");
        paddock_testkit::exe::write_program(&rustc, "#!/bin/sh\necho \"$1 $RUSTUP_TOOLCHAIN $RUSTUP_AUTO_INSTALL\"\n").unwrap();
        let said = Real.compiler(rustc.to_str().unwrap(), Some("1.2.3"), d.path()).unwrap();
        assert_eq!(said, "-vV 1.2.3 0\n");
    }

    #[test]
    fn compute_asks_the_compiler_named_by_the_environment() {
        let d = repo();
        let fake = Fake {
            rustc: "my-rustc".into(),
            tree: String::new(),
            status: String::new(),
            stdin_seen: RefCell::default(),
        };
        let env = |k: &str| (k == "RUSTC").then(|| "my-rustc".to_string());
        assert!(compute(&fake, &env, &[], d.path()).is_ok());
        assert!(compute(&fake, &|_: &str| None, &[], d.path()).is_err());
    }

    /// A list of files that git left something out of would give a hash that is wrong and looks right.
    #[test]
    fn no_bad_end_of_git_is_an_answer() {
        use crate::git_played::{Bad, Plan, watch};
        let d = tempfile::tempdir().unwrap();
        let git = |args: &[&str]| crate::base_ref::fixture::git(d.path(), args);
        git(&["init", "-q"]);
        std::fs::write(d.path().join("f"), "text\n").unwrap();
        git(&["add", "f"]);
        git(&["commit", "-q", "-m", "chore: one"]);
        let ask = || Real.run("git", &["ls-tree", "-r", "HEAD"], d.path(), None);
        let (whole, seen) = watch(None, ask);
        assert!(!whole.unwrap().is_empty() && seen.len() == 1);
        for how in Bad::ALL {
            let plan = Plan {
                at: 0,
                and_all_after: false,
                how,
            };
            let (said, _) = watch(Some(plan), ask);
            assert!(said.is_err(), "{how:?}: {said:?}");
        }
    }

    #[test]
    fn the_real_runner_reports_missing_programs_and_failures() {
        // A folder of its own: the checkout may be a worktree whose .git file names a path this machine (a container) lacks.
        let dir = tempfile::tempdir().unwrap();
        let here = dir.path();
        assert!(
            Real.run("paddock-no-such-program", &["x"], here, None)
                .unwrap_err()
                .text()
                .contains("not available")
        );
        assert!(Real.run("paddock-no-such-program", &["x"], here, Some(b"in")).is_err());
        assert!(Real.run("git", &["definitely-not-a-git-command"], here, None).is_err());
        assert!(Real.run("git", &["hash-object", "--no-such-flag"], here, Some(b"in")).is_err());
        let blob = Real.run("git", &["hash-object", "--stdin"], here, Some(b"hello\n")).unwrap();
        assert_eq!(
            blob.trim(),
            "ce013625030ba8dba906f756967f9e9ca394464a",
            "git's blob id of \"hello\\n\""
        );
    }

    #[cfg(unix)]
    #[test]
    fn a_program_that_reads_its_input_but_never_ends_is_killed_at_the_limit_with_its_tree() {
        let dir = tempfile::tempdir().unwrap();
        let report = dir.path().join("grandchild.identity");
        let script = format!(
            "echo stuck-here >&2; {} & cat >/dev/null; wait",
            crate::test_sleeper::shell_command()
        );
        let mut cmd = proc_command("sh");
        cmd.args(["-c", &script]).env(crate::test_sleeper::FILE_VAR, &report);
        // The limit's clock starts after this hook returns: the run waits here for the grandchild (this test binary, run again)
        // to report, so the 500 ms limit is never spent on how fast the binary loads, which is what failed on a loaded runner
        // (run 9767). The wait is on the report, with a hang guard; it ends the test with its own message when none comes.
        let reported_in_time = std::cell::Cell::new(false);
        let wait_for_grandchild = |_: Option<paddock_proc::ProcessId>| {
            reported_in_time.set(paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
                crate::test_sleeper::reported(&report).is_some()
            }));
        };
        let err = run_input_noting(cmd, b"x", Limits::new(std::time::Duration::from_millis(500)), &wait_for_grandchild).unwrap_err();
        assert!(
            reported_in_time.get(),
            "the grandchild never reported its identity, so the limit was not tested"
        );
        assert_eq!(err.kind(), std::io::ErrorKind::TimedOut);
        assert!(err.to_string().contains("stuck-here"), "the stderr tail is in the error: {err}");
        // The grandchild holds the pipes open for its whole life: the call returning at all is the proof that the limit ended it (a
        // call that waited for the pipes would hang; the runner's hang detector ends that), and the grandchild is checked below.
        // No wall-time assertion: a busy machine never fails a test (ER-12).
        // It reported its own identity (pid and start time) when it ran: once it is gone a bare pid reads the same as a failed
        // look, and the wait below would pass on nothing (rule 53).
        let grandchild = crate::test_sleeper::reported(&report).expect("the grandchild reported its identity before the limit");
        let gone = paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || grandchild.has_ended());
        assert!(gone, "the grandchild (pid {}) is still running after the limit", grandchild.pid());
    }

    #[test]
    fn every_step_that_fails_stops_the_hash_with_that_error() {
        let d = repo();
        let ok = Fake {
            rustc: "rustc".into(),
            tree: "T\n".into(),
            status: String::new(),
            stdin_seen: RefCell::default(),
        };
        assert!(compute(&ok, &|_: &str| None, &[], d.path()).is_ok());
        // Each program fails in turn.
        struct FailOn(&'static str);
        impl Exec for FailOn {
            fn run(&self, program: &str, args: &[&str], _: &Path, _: Option<&[u8]>) -> Result<String, CliError> {
                let step = if args.first() == Some(&"-vV") {
                    "rustc"
                } else {
                    args.first().copied().unwrap_or(program)
                };
                if step == self.0 {
                    Err(CliError::failure(format!("{step} failed")))
                } else {
                    Ok("x\n".to_string())
                }
            }
        }
        for step in ["rustc", "ls-tree", "hash-object", "status"] {
            let err = compute(&FailOn(step), &|_: &str| None, &[], d.path()).unwrap_err();
            assert_eq!(err.message, format!("{step} failed"));
        }
        std::fs::write(d.path().join("tools/paddock-dev/inputs.txt"), "has space\n").unwrap();
        assert!(
            compute(&ok, &|_: &str| None, &[], d.path())
                .unwrap_err()
                .text()
                .contains("not a plain repository-relative path")
        );
    }

    #[test]
    fn a_missing_input_list_names_the_next_step() {
        let d = tempfile::tempdir().unwrap();
        let fake = Fake {
            rustc: "rustc".into(),
            tree: String::new(),
            status: String::new(),
            stdin_seen: RefCell::default(),
        };
        let err = compute(&fake, &|_: &str| None, &[], d.path()).unwrap_err();
        assert!(err.text().contains("inputs.txt") && err.text().contains("Paddock repository"));
    }
}
