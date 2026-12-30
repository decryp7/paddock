//! The file and process half of `./dev packages publish`: the listings and the uploads. Every program starts through
//! [`Procs`], so a test can see the arguments and the environment of each without running cargo, and every output that could carry a credential passes through [`mask`].

use super::rules::{CrateInfo, REGISTRY_NAME, mask};
use paddock_secrets::Secret;
use std::path::Path;

/// What a started program leaves.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Done {
    /// Its exit code (`-1` when a signal ended it).
    pub code: i32,
    /// Standard output and standard error, in that order.
    pub text: String,
}

/// How the publisher starts programs.
pub trait Procs {
    /// Runs and captures the output; a non-zero exit is an `Err` carrying the program's text.
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String>;
    /// Runs with `env` added, and returns the exit code and the text whatever the code is.
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String>;
}

/// The real programs, started through `paddock_proc`.
pub struct RealProcs;

impl Procs for RealProcs {
    fn capture(&mut self, program: &str, args: &[&str], cwd: &Path) -> Result<String, String> {
        crate::test_cost::charge_argv("packages::RealProcs", program, args)?;
        let out = crate::git_env::program(program)
            .args(args)
            .current_dir(cwd)
            .output()
            .map_err(|e| format!("cannot start {program}: {e}"))?;
        if out.status.success() {
            Ok(String::from_utf8_lossy(&out.stdout).into_owned())
        } else {
            Err(format!(
                "{program} {} failed ({}): {}",
                args.join(" "),
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            ))
        }
    }
    fn run_env(&mut self, program: &str, args: &[&str], cwd: &Path, env: &[(&str, &str)]) -> Result<Done, String> {
        let mut cmd = crate::git_env::program(program);
        cmd.args(args).current_dir(cwd);
        for (k, v) in env {
            cmd.env(k, v);
        }
        let out = cmd.output().map_err(|e| format!("cannot start {program}: {e}"))?;
        let text = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
        Ok(Done {
            code: out.status.code().unwrap_or(-1),
            text,
        })
    }
}

/// Prints what a crate's package would hold.
pub fn list_crate(procs: &mut dyn Procs, c: &CrateInfo, crates_dir: &Path, out: &mut dyn FnMut(&str)) -> Result<(), String> {
    let text = procs.capture(
        "cargo",
        &["package", "-p", &c.name, "--list", "--allow-dirty", "--registry", REGISTRY_NAME],
        crates_dir,
    )?;
    let files: Vec<&str> = text.lines().filter(|l| !l.is_empty()).collect();
    let after = if c.deps.is_empty() {
        String::new()
    } else {
        format!("; after {}", c.deps.join(", "))
    };
    out(&format!("\ncrate {} {} ({} files{after})", c.name, c.version, files.len()));
    for f in files {
        out(&format!("  {f}"));
    }
    Ok(())
}

/// Publishes one crate with `cargo hakari publish` (which drops the dependency on the workspace-hack crate for the upload and puts it
/// back; that edits a manifest, so `--locked` cannot be passed: the run checks the lock file before anything is published). `--no-verify`: cargo's
/// verify build would run the build scripts of every dependency with the credential in their environment; publish.yml's gates job verifies.
pub fn publish_crate(
    procs: &mut dyn Procs,
    c: &CrateInfo,
    token: &Secret,
    crates_dir: &Path,
    out: &mut dyn FnMut(&str),
) -> Result<(), String> {
    let done = procs.run_env(
        "cargo",
        &["hakari", "publish", "-p", &c.name, "--", "--no-verify", "--registry", REGISTRY_NAME],
        crates_dir,
        &[("CARGO_REGISTRIES_DECRYP7_TOKEN", token.expose())],
    )?;
    out(&mask(&done.text, &[token]));
    if done.code != 0 {
        return Err(format!("cargo publish {} failed (exit {})", c.name, done.code));
    }
    out(&format!("published crate {} {}", c.name, c.version));
    Ok(())
}

/// The crates `rows` skips although their files changed since the tag that published their number ([`rules::unbumped`]); `None` when the
/// checkout has no `v*` tag to compare with.
pub fn unbumped_crates(
    procs: &mut dyn Procs,
    root: &Path,
    rows: &[super::rules::Row],
) -> Result<Option<Vec<(super::rules::Row, String)>>, String> {
    use super::rules::{crate_trees, unbumped};
    let list = procs.capture("git", &["tag", "--list", "v[0-9]*", "--sort=version:refname"], root)?;
    let tags: Vec<&str> = list.lines().collect();
    if tags.is_empty() {
        return Ok(None);
    }
    let mut at = |commit: &str| -> Result<_, String> {
        let trees = procs.capture("git", &["ls-tree", commit, "crates/"], root)?;
        // git grep ends with an error when nothing matches, and v0.1.0 had a workspace without a crate: its own manifest always matches.
        let versions = procs.capture(
            "git",
            &[
                "grep",
                "-e",
                "^version = ",
                "-e",
                "^\\[workspace",
                commit,
                "--",
                "crates/Cargo.toml",
                "crates/*/Cargo.toml",
            ],
            root,
        )?;
        crate_trees(&trees, &versions)
    };
    let head = at("HEAD")?;
    // per-item: two calls for each v* tag, of which there is one a release
    let before = tags
        .iter()
        .map(|t| Ok((t.to_string(), at(t)?)))
        .collect::<Result<Vec<_>, String>>()?;
    Ok(Some(
        unbumped(rows, &head, &before).into_iter().map(|(r, t)| (r.clone(), t)).collect(),
    ))
}
