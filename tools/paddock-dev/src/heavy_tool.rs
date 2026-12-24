//! The `throttle` binary for the push gate, built on demand like `./dev` builds `paddock-dev` (ADR 0022 §3.3): content-addressed by
//! [`input_hash::compute_for`] over `tools/throttle/inputs.txt`, cached under `<PADDOCK_DEV_HOME or ~/.paddock-dev>/bin/throttle-<hash>/`,
//! built with `cargo build --release --locked` and published by an atomic rename. The build folder is `./dev`'s own root
//! (`PADDOCK_DEV_TARGET_DIR`, else `tools/throttle/target` of the tree, never the internal disk's cache folder), one per build, and is
//! removed afterwards through `safe_remove` with the result printed. Inputs with uncommitted changes (a fix to heavy still in the
//! working tree) are published as `throttle-dirty`, replaced by each such build. Any failure is a message with the
//! cause and the next step; the caller turns it into "not measured" (ER-33).
//! The cache, its hold and its prune are the tool cache's one mechanism ([`crate::tool_cache`]): a run starts its own hold, never
//! the shared path.

use crate::ci_tool::{ToolCall, tail};
use crate::disk::record::{self, Kind, Record};
use crate::input_hash::{self, Real};
use crate::throttle;
pub use crate::tool_cache::Held;
use crate::tool_cache::{exe, home, touch};
use paddock_ci_config::settings::PADDOCK_DEV_TARGET_DIR;
use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// The most the build of `throttle` may take (it is a cold release build of tools/throttle: 58 s measured in the research note, section 2).
pub const BUILD_LIMIT: Duration = Duration::from_secs(1200);

/// Whether an `ensure` or `hold` error is one that may pass on its own (a build that timed out on a busy machine, a budget that was
/// spent): it is reported for the step but never remembered as the answer for the whole run.
pub fn is_transient(err: &str) -> bool {
    err.contains("(timed out after ") || err.contains("budget was spent")
}
const PASS: &[&str] = &[
    "PATH",
    "HOME",
    "CARGO_*",
    "RUSTUP_*",
    "RUSTC*",
    "RUSTFLAGS",
    "SCCACHE_*",
    "TMPDIR",
    "SDKROOT",
    "CC",
    "CXX",
];

/// Whether `bin` runs and answers `--version` (an empty or cut-short file is not a tool).
fn runs(bin: &Path, env: &HashMap<String, String>) -> bool {
    ToolCall::new(bin.display().to_string())
        .args(["--version"])
        .pass(PASS.iter().copied())
        .timeout(Duration::from_secs(30))
        .run(env, &mut std::io::sink())
        .is_ok_and(|r| r.success && !r.stdout.trim().is_empty())
}

/// The path of a runnable `throttle` for the tree at `root`: cached, else built. `Err` is the whole explanation.
pub fn ensure(root: &Path, env: &HashMap<String, String>, left: Duration) -> Result<PathBuf, String> {
    let home = home(env)?;
    let lookup = |k: &str| env.get(k).cloned();
    let vars: Vec<(String, String)> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
    let h = input_hash::compute_for(&Real, &lookup, &vars, root, "tools/throttle")
        .map_err(|e| format!("the heavy tool's input hash could not be computed: {e:?}. Next: run `./dev check --pre-push` inside the Paddock repository with git and rustc working"))?;
    let (key, cached) = if h.dirty {
        ("dirty".to_string(), home.join("bin").join("throttle-dirty").join(exe("throttle")))
    } else {
        (
            h.hash.clone(),
            home.join("bin").join(format!("throttle-{}", h.hash)).join(exe("throttle")),
        )
    };
    // A cached binary that fails its probe is not removed: a probe that timed out on a loaded machine is no proof the file is
    // broken, and another agent may be running it. The build below replaces it by an atomic rename, which leaves every running
    // copy and every hold intact.
    if !h.dirty && cached.is_file() {
        // Use first, then the probe: the probe may take its whole 30 s on a loaded machine, and an entry marked as used only after it
        // could be pruned meanwhile. `./dev`'s prune of `bin/` spares a folder used within a day (best effort; a miss costs a rebuild).
        touch(cached.parent().unwrap_or(&home));
        if runs(&cached, env) {
            return Ok(cached);
        }
    }
    if left.is_zero() {
        return Err(format!(
            "the push gate's budget was spent before heavy ({key}) could be built. Next: re-run `./dev check --pre-push`"
        ));
    }
    let base = match env.get(PADDOCK_DEV_TARGET_DIR.name).filter(|d| !d.is_empty()) {
        Some(d) => PathBuf::from(d),
        None => root.join("tools/throttle/target"),
    };
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    let target = base.join(format!("heavy-{}-{}-{nanos:x}", &key[..key.len().min(12)], std::process::id()));
    // The owner record is what lets `safe_remove` prove the folder is ours, so the removal below is allowed (and not silently refused).
    let recorded = std::fs::create_dir_all(&target)
        .map_err(|e| format!("cannot make the build folder {}: {e}", target.display()))
        .and_then(|()| record::write(&target, &Record::new(Kind::Build, "dev:pre-push-heavy")));
    let started = std::time::Instant::now();
    let result = recorded.and_then(|()| build(root, env, &target, &key, left.min(BUILD_LIMIT)));
    eprintln!(
        "pre-push: built heavy {}{} in {} s ({})",
        h.hash,
        if h.dirty { " (uncommitted inputs)" } else { "" },
        started.elapsed().as_secs(),
        if result.is_ok() { "ok" } else { "failed" }
    );
    let published = result.and_then(|built| publish(&built, &cached));
    // Never left behind, and never silent: what the removal did is printed (ER-27).
    match crate::safe_remove::remove_own(&target, std::slice::from_ref(&base)) {
        Ok(()) => eprintln!("pre-push: removed the heavy build folder {}", target.display()),
        Err(why) => eprintln!(
            "::warning::pre-push: the heavy build folder {} was not removed: {why}. Next: delete it by hand",
            target.display()
        ),
    }
    published.map(|()| cached)
}

/// The cargo call that builds heavy into `target`: the build folder as cargo configuration, never `CARGO_TARGET_DIR` (sccache hashes it:
/// crate::cargo_target), and no job number of ours (user decision 652): cargo's default applies, a caller's own `CARGO_BUILD_JOBS` passes.
fn build_call(root: &Path, target: &Path, limit: Duration) -> ToolCall {
    let args = crate::cargo_target::with_target_dir(
        &["build", "--release", "--locked", "--quiet"].map(String::from),
        &target.display().to_string(),
    );
    ToolCall::new("cargo")
        .args(args)
        .pass(PASS.iter().copied())
        .cwd(root.join("tools/throttle"))
        .without("CARGO_TARGET_DIR")
        .without("CARGO_BUILD_TARGET_DIR")
        .timeout(limit)
}

/// Builds heavy into `target` and returns the binary's path there.
fn build(root: &Path, env: &HashMap<String, String>, target: &Path, key: &str, limit: Duration) -> Result<PathBuf, String> {
    let built = target.join("release").join(exe("throttle"));
    let call = build_call(root, target, limit);
    let ran = call.run(env, &mut std::io::sink()).map_err(|e| {
        format!("throttle ({key}) could not be built: {e}. Next: run `cargo build --release --locked` in tools/throttle to see why")
    })?;
    if !ran.success {
        return Err(format!(
            "throttle ({key}) could not be built ({}): {}. Next: run `cargo build --release --locked` in tools/throttle; a stale tools/throttle/Cargo.lock is the usual cause",
            ran.how,
            tail(&ran.stderr, 6).trim()
        ));
    }
    if !runs(&built, env) {
        return Err(format!(
            "cargo left no runnable heavy at {} (a cargo config with build.target puts it elsewhere). Next: remove that setting for the push gate",
            built.display()
        ));
    }
    Ok(built)
}

/// Publishes `built` as `bin` by an atomic rename from a name of our own beside it.
fn publish(built: &Path, bin: &Path) -> Result<(), String> {
    let dir = bin.parent().map(Path::to_path_buf).unwrap_or_default();
    std::fs::create_dir_all(&dir).map_err(|e| format!("cannot write the cache folder {}: {e}", dir.display()))?;
    let mode = std::fs::metadata(built).map(|m| m.permissions());
    std::fs::read(built)
        .and_then(|bytes| {
            paddock_env::write_atomic_created(bin, &bytes, &mut |tmp| {
                let f = std::fs::OpenOptions::new().write(true).create_new(true).open(tmp)?;
                if let Ok(p) = &mode {
                    f.set_permissions(p.clone())?;
                }
                Ok(f)
            })
            .map_err(std::io::Error::from)
        })
        .map_err(|e| format!("cannot publish heavy into {}: {e}", dir.display()))
}

/// Holds the cached `throttle` at `bin` for this run: the tool cache's one hold ([`crate::tool_cache::hold`]).
pub fn hold(bin: &Path, env: &HashMap<String, String>) -> Result<Held, String> {
    crate::tool_cache::hold("throttle", bin, env)
}

/// The command that puts a heavy step through the machine-wide slot: [`throttle::throttle_prefix`], else the `throttle` built from the tree at
/// `root` (once, kept in `built`; `build_limit` bounds that build), held under a name of this run's own for as long as `built` lives
/// ([`crate::tool_cache::Held`]), so another agent pruning or replacing the shared cache cannot fail a later step. The one
/// resolver of the push gate and of `./dev gen check`, so both queue for the same slot. `Err` is the whole explanation; `Ok(empty)` only for the test-only `PADDOCK_THROTTLE=off`.
pub fn throttle_command_for(
    root: &Path,
    env: &HashMap<String, String>,
    has_tool: &dyn Fn(&str) -> bool,
    built: &std::sync::OnceLock<Result<crate::tool_cache::Held, String>>,
    build_limit: Duration,
) -> Result<Vec<String>, String> {
    // Every heavy step goes through here: the first one of the process may start the self-scheduled disk clean (detached, never
    // waited for, never fails this step; skipped in CI and under tests).
    let _ = crate::disk::self_clean::on_heavy_step(root, env);
    // The same moment, the same skips: one environment check (disk, load, memory), warnings only; it never fails the step.
    let _ = crate::env_health::on_heavy_step(root, env);
    if throttle::throttle_override(env).map(|v| v.trim()) == Some("off") {
        // Only a test may run without the slot: anything else is an override that makes the gate not measured.
        return if env.contains_key(throttle::TEST_THROTTLE_OFF) {
            Ok(Vec::new())
        } else {
            Err("PADDOCK_THROTTLE=off is set without the test-only variable PADDOCK_TEST_THROTTLE_OFF, so this is an override of the machine-wide slot (OVERRIDE SET); unset it".into())
        };
    }
    let found = throttle::throttle_prefix(env, has_tool);
    if !found.is_empty() {
        return Ok(found);
    }
    // A build that failed for a reason that will not pass on its own is remembered for the run; one that timed out (or ran out of budget)
    // is not: the next step builds it again instead of every row of the run reading a stale timeout.
    if built.get().is_none() {
        let result = ensure(root, env, build_limit).and_then(|bin| hold(&bin, env));
        if let Err(e) = &result
            && is_transient(e)
        {
            return Err(e.clone());
        }
        let _ = built.set(result);
    }
    match built.get().ok_or_else(|| "the heavy build was not recorded".to_string())? {
        Ok(held) => Ok(vec![
            held.path().display().to_string(),
            "run".into(),
            "pre-push".into(),
            "--".into(),
        ]),
        Err(e) => Err(e.clone()),
    }
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;

    #[test]
    fn a_cache_hit_is_marked_as_used_before_its_probe_so_a_slow_or_failed_probe_cannot_let_the_prune_take_it() {
        let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        let home = tempfile::tempdir().unwrap();
        let mut env: HashMap<String, String> = crate::process_env::vars().collect();
        env.insert("PADDOCK_DEV_HOME".into(), home.path().display().to_string());
        let lookup = |k: &str| env.get(k).cloned();
        let vars: Vec<(String, String)> = env.iter().map(|(k, v)| (k.clone(), v.clone())).collect();
        let h = input_hash::compute_for(&Real, &lookup, &vars, &root, "tools/throttle").unwrap();
        if h.dirty {
            // An uncommitted tools/throttle has no cache entry to touch (it builds `throttle-dirty`): nothing to check on this tree.
            eprintln!("tools/throttle has uncommitted changes; the cache-hit path is not reachable here");
            return;
        }
        let entry = home.path().join("bin").join(format!("throttle-{}", h.hash));
        std::fs::create_dir_all(&entry).unwrap();
        // A probe that fails: `--version` prints nothing and the program exits 1.
        let bin = paddock_testkit::StandIn::new(&entry, "throttle")
            .exit(1)
            .install()
            .unwrap()
            .program()
            .to_path_buf();
        assert_eq!(bin, entry.join(exe("throttle")));
        let two_days = std::time::SystemTime::now() - Duration::from_secs(2 * 86_400);
        std::fs::File::open(&entry).unwrap().set_modified(two_days).unwrap();
        // No budget left: ensure stops after the probe and builds nothing.
        assert!(ensure(&root, &env, Duration::ZERO).is_err());
        let age = std::fs::metadata(&entry).unwrap().modified().unwrap().elapsed().unwrap();
        assert!(
            age < Duration::from_secs(3600),
            "the entry was marked as used before the probe (age {age:?})"
        );
        assert!(bin.is_file(), "and the binary that failed its probe is not removed");
    }
}

#[cfg(test)]
mod build_env_tests {
    use super::*;

    #[test]
    fn the_throttle_build_gets_no_job_number_of_ours_and_keeps_the_callers() {
        let call = build_call(Path::new("repo"), Path::new("target"), Duration::from_secs(1));
        let mut env: HashMap<String, String> = HashMap::from([("PATH".into(), "/usr/bin".into())]);
        let plain = call.child_env(&env);
        assert!(plain.iter().all(|(k, _)| k != "CARGO_BUILD_JOBS"), "{plain:?}");
        env.insert("CARGO_BUILD_JOBS".into(), "3".into());
        let own = build_call(Path::new("repo"), Path::new("target"), Duration::from_secs(1)).child_env(&env);
        assert!(own.contains(&("CARGO_BUILD_JOBS".into(), "3".into())), "{own:?}");
    }
}
