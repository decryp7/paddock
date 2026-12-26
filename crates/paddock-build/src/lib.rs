//! The Tauri build step of the Paddock apps (plan X34), the three jobs every app's `build.rs` did on its own:
//!
//! 1. **The Windows application manifest in every binary.** Tauri embeds its manifest into the app binary only; test
//!    binaries then fail to load on Windows (`STATUS_ENTRYPOINT_NOT_FOUND`, Common Controls v6 missing). [`MANIFEST`] is the
//!    one manifest (it used to be a copy in every app); [`Build`] writes it to `OUT_DIR`, links it into every binary of the
//!    crate (`rustc-link-arg` covers tests) and tells tauri-build not to add its own.
//! 2. **Empty placeholders for the sidecars.** tauri-build requires every `bundle.externalBin` file to exist, even for
//!    `cargo check` and tests. Bundles build the real ones first (`paddock-sidecar`, in `@decryp7/paddock-conformance`);
//!    elsewhere an empty file stands in, which the app reports as missing when asked to start it. A real file is never
//!    overwritten.
//!    While any sidecar is still a placeholder, tauri-build is told there is no `externalBin` (`sidecars`): it would copy
//!    the empty file over the real program cargo linked into `target/<profile>`. Empty copies from older builds are removed.
//! 3. **Rerun triggers** (`TAURI_UPDATER_PUBKEY` by default: the updater key is compiled in).
//!
//! ```text
//! // build.rs
//! fn main() {
//!     paddock_build::Build::new().sidecars(["pitcrew-service"]).run();
//! }
//! ```
//!
//! Everything but [`Build::run`] is a pure function of an injected environment and is tested on every OS; `run` (feature
//! `tauri-build`) is the thin call into tauri-build.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use paddock_env::{There, there};
use std::collections::BTreeMap;
use std::fmt;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};

#[cfg(feature = "tauri-build")]
mod native;
pub mod sidecars;

/// The Windows application manifest: Common Controls v6.
pub const MANIFEST: &str = include_str!("windows-app-manifest.xml");

/// The file name [`MANIFEST`] is written under in `OUT_DIR`.
pub const MANIFEST_FILE: &str = "paddock-app.manifest";

/// The longest sidecar name accepted (a name is a file name: letters, digits, `-`, `_`).
pub const MAX_NAME: usize = 64;

/// Why a [`Build`] cannot be planned or applied.
#[derive(Debug)]
pub enum BuildError {
    /// A sidecar name that is not a plain file name.
    BadSidecarName(String),
    /// A folder or file could not be written.
    Io {
        /// What was being written.
        path: PathBuf,
        /// The failure.
        source: io::Error,
    },
}

impl fmt::Display for BuildError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            BuildError::BadSidecarName(n) => write!(
                f,
                "{n:?} is not a sidecar name (letters, digits, `-` and `_`, at most {MAX_NAME} characters)"
            ),
            BuildError::Io { path, source } => write!(f, "{}: {source}", path.display()),
        }
    }
}

impl std::error::Error for BuildError {}

/// The environment a build script runs in (Cargo's variables), injected so every case is testable.
#[derive(Debug, Clone, Default)]
pub struct Env(BTreeMap<String, String>);

impl Env {
    /// The process environment.
    pub fn process() -> Env {
        Env(paddock_env::vars().collect())
    }

    /// An environment of the given variables.
    pub fn of<'a>(vars: impl IntoIterator<Item = (&'a str, &'a str)>) -> Env {
        Env(vars
            .into_iter()
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect())
    }

    fn get(&self, key: &str) -> Option<&str> {
        self.0.get(key).map(String::as_str)
    }
}

/// Whether a name is usable as a sidecar's file name stem.
pub fn valid_sidecar_name(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_NAME
        && name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
}

/// The file Tauri expects for a sidecar: `binaries/<name>-<target triple>[.exe]`.
pub fn sidecar_file(name: &str, target: &str) -> String {
    let ext = if target.contains("windows") {
        ".exe"
    } else {
        ""
    };
    format!("{name}-{target}{ext}")
}

/// What a build script is to do, as data.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// `cargo:` lines to print.
    pub directives: Vec<String>,
    /// Whether tauri-build must not add its own Windows manifest (ours is linked instead).
    pub own_manifest: bool,
    /// The sidecar files (`binaries/<name>-<target>`), placeholders when empty.
    pub placeholders: Vec<PathBuf>,
    /// Where tauri-build copies the sidecars (`target/<profile>/<name>`); empty without `OUT_DIR` and `TARGET`.
    pub copies: Vec<PathBuf>,
}

/// What [`Build::apply`] did.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Applied {
    /// The plan that was applied.
    pub plan: Plan,
    /// The new `TAURI_CONFIG`, set while a sidecar is a placeholder so tauri-build copies none of them; `None` otherwise.
    pub tauri_config: Option<String>,
    /// The empty copies of older builds that were removed.
    pub removed: Vec<PathBuf>,
}

/// The build step's configuration.
#[derive(Debug, Clone)]
pub struct Build {
    sidecars: Vec<String>,
    manifest: bool,
    rerun_env: Vec<String>,
    binaries_dir: PathBuf,
}

impl Default for Build {
    fn default() -> Self {
        Build::new()
    }
}

impl Build {
    /// The defaults: the manifest on, `TAURI_UPDATER_PUBKEY` as a rerun trigger, sidecars in `binaries/`.
    pub fn new() -> Build {
        Build {
            sidecars: Vec::new(),
            manifest: true,
            rerun_env: vec!["TAURI_UPDATER_PUBKEY".to_string()],
            binaries_dir: PathBuf::from("binaries"),
        }
    }

    /// The sidecars of `bundle.externalBin` (their file name stems, without the target triple).
    #[must_use]
    pub fn sidecars<I, S>(mut self, names: I) -> Build
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        self.sidecars.extend(names.into_iter().map(Into::into));
        self
    }

    /// Leaves the Windows manifest to tauri-build (for an app that does not run tests on Windows).
    #[must_use]
    pub fn without_windows_manifest(mut self) -> Build {
        self.manifest = false;
        self
    }

    /// Reruns the build script when this variable changes.
    #[must_use]
    pub fn rerun_if_env_changed(mut self, var: impl Into<String>) -> Build {
        self.rerun_env.push(var.into());
        self
    }

    /// The plan for an environment: the directives to print and the placeholders to create. `out_dir` is where the manifest
    /// file lives (Cargo's `OUT_DIR`).
    pub fn plan(&self, env: &Env) -> Result<Plan, BuildError> {
        if let Some(bad) = self.sidecars.iter().find(|n| !valid_sidecar_name(n)) {
            return Err(BuildError::BadSidecarName(bad.clone()));
        }
        let mut directives = Vec::new();
        let msvc = env.get("CARGO_CFG_TARGET_OS") == Some("windows")
            && env.get("CARGO_CFG_TARGET_ENV") == Some("msvc");
        let own_manifest = self.manifest && msvc;
        if own_manifest {
            let out = Path::new(env.get("OUT_DIR").unwrap_or_default()).join(MANIFEST_FILE);
            directives.push("cargo:rustc-link-arg=/MANIFEST:EMBED".to_string());
            directives.push(format!(
                "cargo:rustc-link-arg=/MANIFESTINPUT:{}",
                out.display()
            ));
        }
        for var in &self.rerun_env {
            directives.push(format!("cargo:rerun-if-env-changed={var}"));
        }
        let manifest_dir = Path::new(env.get("CARGO_MANIFEST_DIR").unwrap_or_default());
        let (placeholders, copies) = match env.get("TARGET") {
            Some(target) => {
                let files: Vec<PathBuf> = self
                    .sidecars
                    .iter()
                    .map(|n| {
                        manifest_dir
                            .join(&self.binaries_dir)
                            .join(sidecar_file(n, target))
                    })
                    .collect();
                // A sidecar that becomes real (or empty) changes what tauri-build must do.
                directives.extend(
                    files
                        .iter()
                        .map(|f| format!("cargo:rerun-if-changed={}", f.display())),
                );
                let ext = if target.contains("windows") {
                    ".exe"
                } else {
                    ""
                };
                let copies = match env
                    .get("OUT_DIR")
                    .map(Path::new)
                    .and_then(sidecars::profile_dir)
                {
                    Some(profile) => sidecars::copy_paths(&profile, &self.sidecars, ext),
                    None => Vec::new(),
                };
                (files, copies)
            }
            None => (Vec::new(), Vec::new()),
        };
        Ok(Plan {
            directives,
            own_manifest,
            placeholders,
            copies,
        })
    }

    /// Does what [`plan`](Build::plan) says: writes the manifest (when it is linked) and the missing placeholders, removes the
    /// empty sidecar copies of older builds and prints the directives through `print`. While a sidecar is a placeholder the
    /// result carries the `TAURI_CONFIG` to set before tauri-build runs.
    pub fn apply(&self, env: &Env, print: &mut dyn FnMut(&str)) -> Result<Applied, BuildError> {
        let plan = self.plan(env)?;
        if plan.own_manifest {
            write_manifest(Path::new(env.get("OUT_DIR").unwrap_or_default()))?;
        }
        let (_, notes) = create_placeholders_noted(&plan.placeholders, &oldest_mtime)?;
        for note in &notes {
            print(note);
        }
        let (tauri_config, removed) = if sidecars::any_placeholder(&plan.placeholders)? {
            let removed = sidecars::remove_files(&sidecars::stale_copies(&plan.copies)?)?;
            (
                Some(sidecars::hide_external_bin(env.get("TAURI_CONFIG"))),
                removed,
            )
        } else {
            (None, Vec::new())
        };
        for line in &plan.directives {
            print(line);
        }
        Ok(Applied {
            plan,
            tauri_config,
            removed,
        })
    }
}

/// Writes [`MANIFEST`] to `dir/`[`MANIFEST_FILE`] and returns the path.
pub fn write_manifest(dir: &Path) -> Result<PathBuf, BuildError> {
    let path = dir.join(MANIFEST_FILE);
    let io = |source| BuildError::Io {
        path: path.clone(),
        source,
    };
    fs::create_dir_all(dir).map_err(io)?;
    fs::write(&path, MANIFEST).map_err(io)?;
    Ok(path)
}

/// Creates each missing file as an empty one with the oldest modification time, with its folder; a file that exists (the real sidecar)
/// is never touched. Returns the files created.
///
/// The old time keeps the placeholder from looking newer than the build script run that made it (it is in `cargo:rerun-if-changed`).
/// Setting it is best effort ([`create_placeholders_noted`] reports a failure). A tool that copies a real sidecar over a placeholder
/// with its old time (`cp -p`, `tar` x) gives the file an old time too, so cargo does not rerun the build script: touch the file or
/// build with a fresh `OUT_DIR` after such a copy.
pub fn create_placeholders(files: &[PathBuf]) -> Result<Vec<PathBuf>, BuildError> {
    create_placeholders_noted(files, &oldest_mtime).map(|(created, _)| created)
}

/// Sets the oldest modification time on `file`.
fn oldest_mtime(file: &Path) -> std::io::Result<()> {
    fs::File::options()
        .write(true)
        .open(file)
        .and_then(|f| f.set_modified(std::time::UNIX_EPOCH))
}

/// [`create_placeholders`] with the stamp as a parameter and a note for each file whose time could not be set: the placeholder exists
/// then (an empty file is what matters), and the note is a `cargo:warning` line for the build output.
pub fn create_placeholders_noted(
    files: &[PathBuf],
    stamp: &dyn Fn(&Path) -> std::io::Result<()>,
) -> Result<(Vec<PathBuf>, Vec<String>), BuildError> {
    let mut created = Vec::new();
    let mut notes = Vec::new();
    for file in files {
        let io = |source| BuildError::Io {
            path: file.clone(),
            source,
        };
        match there(file.metadata()) {
            There::Yes(_) => continue,
            There::No => {}
            There::NotKnown(why) => return Err(io(why)),
        }
        fs::create_dir_all(file.parent().unwrap_or(Path::new(""))).map_err(io)?;
        fs::write(file, b"").map_err(io)?;
        if let Err(e) = stamp(file) {
            notes.push(format!(
                "cargo:warning=paddock-build: the placeholder {} could not get the oldest modification time ({e}); the next cargo call may rebuild this crate once",
                file.display()
            ));
        }
        created.push(file.clone());
    }
    Ok((created, notes))
}
