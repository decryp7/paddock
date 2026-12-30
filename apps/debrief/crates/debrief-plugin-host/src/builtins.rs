//! The built-in plugins: one binary, `debrief-plugins`, serves each of them in its own process
//! (`debrief-plugins --plugin <id>`). At start the host asks the binary for every built-in's manifest once
//! (`debrief-plugins --manifests`, a short run that loads no file); each plugin's process then starts on first use.

use crate::process::{PluginProcess, PluginSpec};
use crate::remote::RemotePlugin;
use debrief_core::Plugin;
use debrief_plugin_api::manifest::Manifest;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::time::Duration;

/// The flag that prints every built-in's manifest (a JSON array) and exits.
pub const MANIFESTS_FLAG: &str = "--manifests";
/// The flag that serves one built-in.
pub const PLUGIN_FLAG: &str = "--plugin";
/// Longest the manifest run may take.
const MANIFESTS_TIMEOUT: Duration = Duration::from_secs(30);
/// Largest manifest list read.
const MAX_MANIFESTS_BYTES: usize = 4 << 20;

/// File name of the plugins binary on this platform (as bundled: no target-triple suffix).
pub fn binary_name() -> &'static str {
    if cfg!(windows) {
        "debrief-plugins.exe"
    } else {
        "debrief-plugins"
    }
}

/// Where the bundled plugins binary lives: next to the application executable (the installer puts the
/// side programs there). `DEBRIEF_PLUGINS` overrides it in a debug build only: a release build ignores it (and logs its name
/// once), because the environment must not decide which program runs, possibly elevated. A test binary (in cargo's
/// `deps` folder, or `build/<package>/<hash>/out` since cargo 1.100) finds the one cargo built in the profile folder.
pub fn default_binary() -> PathBuf {
    default_binary_with(cfg!(debug_assertions), std::env::var_os(PLUGINS_VAR))
}

/// The variable that names another plugins binary (development builds only).
pub const PLUGINS_VAR: &str = "DEBRIEF_PLUGINS";

/// [`default_binary`] for a given build mode and value of [`PLUGINS_VAR`].
fn default_binary_with(debug: bool, env: Option<std::ffi::OsString>) -> PathBuf {
    if let Some(p) = paddock_env::dev_override::resolve(debug, PLUGINS_VAR, env) {
        return PathBuf::from(p);
    }
    let dir = std::env::current_exe()
        .ok()
        .and_then(|e| e.parent().map(PathBuf::from))
        .unwrap_or_default();
    binary_in(&dir, debug)
}

fn binary_in(dir: &Path, debug: bool) -> PathBuf {
    let here = dir.join(binary_name());
    // A release build never guesses a program path: the plugins are beside the executable. A development build run as a test
    // program is in cargo's `deps` folder, or in `build/<package>/<hash>/out` since cargo 1.100: the plugins cargo built are
    // in the profile folder above either.
    match paddock_env::cargo_layout::profile_dir_of_dir(dir) {
        Some(profile) if debug && !here.exists() => profile.join(binary_name()),
        _ => here,
    }
}

/// Runs `exe --manifests` and reads the manifests it prints; every manifest is checked.
pub fn load_manifests(exe: &Path) -> Result<Vec<Manifest>, String> {
    load_manifests_within(exe, MANIFESTS_TIMEOUT)
}

/// [`load_manifests`] with another bound on the run (tests: a binary that never answers). The wait ends when the binary
/// exits (its output and exit are events, never polled: a poll's sleep was most of this short run, and under a throttled
/// process class a 20 ms sleep took about 93 ms); at the bound its whole tree is ended by identity and reaped (rule 53).
pub fn load_manifests_within(exe: &Path, bound: Duration) -> Result<Vec<Manifest>, String> {
    // The plugins binary is Debrief's own; it runs with a cleared environment and no stdin, without a console window.
    let mut cmd = paddock_proc::command(exe);
    cmd.arg(MANIFESTS_FLAG);
    paddock_proc::clean_env(&mut cmd, debrief_ipc::process::KEPT_ENV);
    // How it ended and how long it took is paddock_proc's `tool.run` line (a warning when it failed, with its error output).
    let limits = paddock_proc::Limits::new(bound).max_output(MAX_MANIFESTS_BYTES).stop_on_cap();
    let out = paddock_proc::run_bounded(cmd, limits).map_err(|e| match e {
        paddock_proc::RunError::NotFound(_) => format!("the plugins binary is missing ({}); reinstall Debrief", exe.display()),
        paddock_proc::RunError::Wait(..) => format!("the plugins could not be waited for ({}): {e}", exe.display()),
        _ => format!("cannot start the plugins ({}): {e}", exe.display()),
    })?;
    match out.outcome {
        paddock_proc::Outcome::Exited(status) if status.success() => {}
        paddock_proc::Outcome::Exited(status) => return Err(format!("the plugins could not describe themselves ({status})")),
        paddock_proc::Outcome::TimedOut => return Err("the plugins did not describe themselves in time".into()),
        paddock_proc::Outcome::OutputCap => {
            return Err(format!("the plugins wrote more than {} MiB", MAX_MANIFESTS_BYTES >> 20));
        }
    }
    let printed = out
        .stdout()
        .bytes()
        .map_err(|cut| format!("the plugins' manifests are not known: {cut}"))?;
    let manifests: Vec<Manifest> = serde_json::from_slice(printed).map_err(|e| format!("the plugins' manifests are not valid: {e}"))?;
    for m in &manifests {
        m.check()?;
    }
    Ok(manifests)
}

/// The built-in plugins of this Debrief: their processes (one per plugin, shared by every window).
pub struct Builtins {
    processes: Vec<Arc<PluginProcess>>,
    /// Why the plugins are unavailable, when they are.
    problem: Option<String>,
}

impl Builtins {
    /// The built-ins `exe` serves, each granted what it asks for (they are first-party).
    pub fn load(exe: &Path) -> Builtins {
        Builtins::load_with(exe, |_| {})
    }

    /// Like [`Builtins::load`], with each plugin's start adjusted by `adjust` (tests: a connect window of
    /// [`debrief_ipc::process::UNTIL_CONNECTED`]).
    pub fn load_with(exe: &Path, adjust: impl Fn(&mut PluginSpec)) -> Builtins {
        match load_manifests(exe) {
            Ok(manifests) => Builtins::from_manifests_with(exe, manifests, adjust),
            Err(e) => {
                log::error!("Plugins unavailable: {e}");
                Builtins {
                    processes: Vec::new(),
                    problem: Some(e),
                }
            }
        }
    }

    /// Processes for `manifests` served by `exe`.
    pub fn from_manifests(exe: &Path, manifests: Vec<Manifest>) -> Builtins {
        Builtins::from_manifests_with(exe, manifests, |_| {})
    }

    /// [`Builtins::from_manifests`], each spec adjusted by `adjust`.
    pub fn from_manifests_with(exe: &Path, manifests: Vec<Manifest>, adjust: impl Fn(&mut PluginSpec)) -> Builtins {
        let processes = manifests
            .into_iter()
            .map(|m| {
                let mut spec = PluginSpec::new(exe, &m.id);
                spec.granted = m.permissions.iter().map(|p| p.permission).collect();
                adjust(&mut spec);
                PluginProcess::new(m, spec)
            })
            .collect();
        Builtins { processes, problem: None }
    }

    /// Adds an installed third-party plugin's process (ADR 0027); a built-in with the same id wins.
    pub fn add_installed(&mut self, process: Arc<PluginProcess>) -> Result<(), String> {
        if self.processes.iter().any(|p| p.id() == process.id()) {
            return Err(format!("plugin \"{}\" is already part of Debrief", process.id()));
        }
        self.processes.push(process);
        Ok(())
    }

    /// Settings ▸ Performance's limits for every plugin process here (from each one's next start).
    pub fn set_limits(&self, limits: &crate::PluginLimits) {
        for p in &self.processes {
            p.set_limits(limits.clone());
        }
    }

    /// No plugins (safe mode).
    pub fn none() -> Builtins {
        Builtins {
            processes: Vec::new(),
            problem: None,
        }
    }

    /// Why no plugin is available, when the plugins binary could not be used.
    pub fn problem(&self) -> Option<&str> {
        self.problem.as_deref()
    }

    /// One plugin per process, to install into a window's registry.
    pub fn plugins(&self) -> Vec<Arc<dyn Plugin>> {
        self.processes
            .iter()
            .map(|p| Arc::new(RemotePlugin::new(p.clone())) as Arc<dyn Plugin>)
            .collect()
    }

    pub fn process(&self, id: &str) -> Option<&Arc<PluginProcess>> {
        self.processes.iter().find(|p| p.id() == id)
    }

    pub fn processes(&self) -> &[Arc<PluginProcess>] {
        &self.processes
    }

    /// Starts every plugin's process in the background, so the first import does not wait for one.
    pub fn warm_up(&self) {
        for p in &self.processes {
            let p = p.clone();
            let _ = std::thread::Builder::new()
                .name("debrief-plugin-start".into())
                .spawn(move || p.warm_up());
        }
    }

    /// Stops every plugin process (on exit; they would also exit when Debrief does).
    pub fn shutdown(&self) {
        // Together: each stop may wait for its process (a hung one is killed after its grace), and one after the other two
        // hung plugins overran the worker's whole stop budget.
        std::thread::scope(|scope| {
            for p in &self.processes {
                scope.spawn(move || p.shutdown());
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_test_binary_in_deps_finds_the_one_cargo_built_beside_it() {
        let t = tempfile::tempdir().unwrap();
        // conformance: layout-guess — the old layout's `deps` folder is the input under test; `binary_in` reads both layouts
        let deps = t.path().join("deps");
        std::fs::create_dir(&deps).unwrap();
        assert_eq!(binary_in(&deps, true), t.path().join(binary_name()));
        std::fs::write(deps.join(binary_name()), b"").unwrap();
        assert_eq!(binary_in(&deps, true), deps.join(binary_name()));
        assert_eq!(binary_in(t.path(), true), t.path().join(binary_name()));
    }

    #[test]
    fn a_test_binary_in_cargo_1_100_s_build_folder_finds_the_one_cargo_built_beside_the_profile() {
        let t = tempfile::tempdir().unwrap();
        let out = t.path().join("build").join("debrief-app").join("2cb3f58e32e5ee48").join("out");
        std::fs::create_dir_all(&out).unwrap();
        // Not built: the profile folder's name for it, never a file inside `out`.
        assert_eq!(binary_in(&out, true), t.path().join(binary_name()));
        std::fs::write(out.join(binary_name()), b"").unwrap();
        assert_eq!(binary_in(&out, true), out.join(binary_name()));
    }

    #[test]
    fn a_release_build_never_looks_in_the_profile_folder_above_its_own() {
        let t = tempfile::tempdir().unwrap();
        // conformance: layout-guess — the old layout's `deps` folder is the input under test; `binary_in` reads both layouts
        for dir in [t.path().join("deps"), t.path().join("build").join("p").join("0123abcd").join("out")] {
            std::fs::create_dir_all(&dir).unwrap();
            assert_eq!(binary_in(&dir, false), dir.join(binary_name()));
        }
    }

    #[test]
    fn the_binary_is_next_to_the_executable_unless_overridden_in_a_debug_build() {
        let custom = Some(std::ffi::OsString::from("/custom/plugins"));
        assert_eq!(
            default_binary_with(true, None).file_name().unwrap().to_str().unwrap(),
            binary_name()
        );
        assert_eq!(default_binary_with(true, custom.clone()), PathBuf::from("/custom/plugins"));
        // A release build ignores the variable: the plugins come from the install location only.
        let release = default_binary_with(false, custom);
        assert_ne!(release, PathBuf::from("/custom/plugins"));
        assert_eq!(release.file_name().unwrap().to_str().unwrap(), binary_name());
    }

    #[test]
    fn a_missing_binary_means_no_plugins_with_a_reason() {
        let b = Builtins::load(Path::new("/definitely/not/debrief-plugins"));
        assert!(b.plugins().is_empty());
        assert_eq!(
            b.problem().unwrap(),
            "the plugins binary is missing (/definitely/not/debrief-plugins); reinstall Debrief"
        );
        assert!(Builtins::none().problem().is_none());
    }
}
