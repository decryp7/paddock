//! The `./dev` wrapper and `dev self hash` compute one value, in shell and in Rust, from the same inputs.
//!
//! Every child these tests start has CARGO_TARGET_DIR and CARGO_BUILD_TARGET_DIR removed (ER-47, a named clearing): the wrapper warns about
//! them and the toolchain checks fail on that warning, so a test's result would depend on the build folder the agent running it exports.
#![allow(clippy::unwrap_used, clippy::expect_used)]
use paddock_dev::input_hash::{Real, compute, is_hashed_var};
use paddock_testkit::TestCommand;
#[cfg(unix)]
use paddock_testkit::{Actions, Case, StandIn};
use std::path::{Path, PathBuf};
use std::process::Command;

fn repo_root() -> PathBuf {
    crate::full_tree(Path::new(env!("CARGO_MANIFEST_DIR")).ancestors().nth(2).unwrap())
}

pub(crate) fn git(dir: &Path, args: &[&str]) {
    #[expect(clippy::disallowed_methods, reason = "git on a repository of the test; the test waits for it")]
    let st = Command::new("git")
        .arg("-C")
        .arg(dir)
        .args([
            "-c",
            "user.name=t",
            "-c",
            "user.email=t@example.invalid",
            "-c",
            "commit.gpgsign=false",
            "-c",
            "core.autocrlf=false",
        ])
        .args(args)
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?}");
}

/// A repository with the real wrapper and input list, and a placeholder for every listed path.
pub(crate) struct Fixture {
    dir: tempfile::TempDir,
    repo: PathBuf,
    pub(crate) cargo_home: tempfile::TempDir,
}

impl Fixture {
    pub(crate) fn new() -> Fixture {
        // The repository sits one folder below the scratch folder, so a test can put a config "above the repository".
        let dir = tempfile::tempdir().unwrap();
        let repo = dir.path().join("repo");
        let root = repo.as_path();
        std::fs::create_dir_all(root.join("tools/paddock-dev/src")).unwrap();
        std::fs::copy(repo_root().join("dev"), root.join("dev")).unwrap();
        let inputs = std::fs::read_to_string(repo_root().join("tools/paddock-dev/inputs.txt")).unwrap();
        std::fs::write(root.join("tools/paddock-dev/inputs.txt"), &inputs).unwrap();
        std::fs::write(root.join("tools/paddock-dev/src/main.rs"), "fn main() {}\n").unwrap();
        for p in paddock_dev::input_hash::parse_inputs(&inputs).unwrap() {
            if p.ends_with(".toml") {
                let f = root.join(&p);
                std::fs::create_dir_all(f.parent().unwrap()).unwrap();
                std::fs::write(f, "# placeholder\n").unwrap();
            } else {
                std::fs::create_dir_all(root.join(&p)).unwrap();
                std::fs::write(root.join(&p).join("keep"), "x\n").unwrap();
            }
        }
        std::fs::write(root.join(".gitignore"), "/tools/paddock-dev/target/\n").unwrap();
        git(root, &["init", "-q", "-b", "main"]);
        git(root, &["add", "."]);
        git(root, &["commit", "-q", "-m", "chore: fixture"]);
        Fixture {
            dir,
            repo: repo.clone(),
            cargo_home: tempfile::tempdir().unwrap(),
        }
    }

    pub(crate) fn root(&self) -> &Path {
        &self.repo
    }

    /// The environment both implementations see (no user config: an empty CARGO_HOME).
    fn env(&self, extra: &[(&str, String)]) -> Vec<(String, String)> {
        let mut v = vec![("CARGO_HOME".to_string(), self.cargo_home.path().display().to_string())];
        v.extend(extra.iter().map(|(k, val)| (k.to_string(), val.clone())));
        v
    }

    fn shell(&self, env: &[(String, String)]) -> (String, bool) {
        let mut cmd = TestCommand::new("sh");
        cmd.arg(self.root().join("dev"))
            .arg("--wrapper-hash")
            .current_dir(self.root().join("tools/paddock-dev/src"))
            .env_remove("RUSTC")
            .env_remove("CARGO_BUILD_RUSTC")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR");
        // The hash reads the environment: start from none of the variables it uses, as `rust` does.
        paddock_dev::process_env::vars()
            .filter(|(k, _)| is_hashed_var(k))
            .for_each(|(k, _)| {
                cmd.env_remove(k);
            });
        cmd.envs(env.iter().cloned());
        // Tests never touch the user's cache: the wrapper's home is a scratch folder too.
        cmd.env("PADDOCK_DEV_HOME", self.cargo_home.path().join("dev-home"));
        let out = cmd.output().unwrap();
        assert!(
            !self.cargo_home.path().join("dev-home").try_exists().unwrap(),
            "--wrapper-hash must not create the cache"
        );
        assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        let mut lines = text.lines();
        (lines.next().unwrap().to_string(), lines.next() == Some("dirty"))
    }

    fn rust(&self, env: &[(String, String)]) -> (String, bool) {
        let get = |k: &str| env.iter().find(|(n, _)| n == k).map(|(_, v)| v.clone());
        let h = compute(&Real, &get, env, self.root()).unwrap();
        (h.hash, h.dirty)
    }

    pub(crate) fn both(&self, extra: &[(&str, String)]) -> (String, bool) {
        let env = self.env(extra);
        let (s, r) = (self.shell(&env), self.rust(&env));
        assert_eq!(s, r, "the wrapper and the tool must agree");
        s
    }
}

/// A "compiler" that prints a chosen `-vV`: one self-contained file, so a test may copy it.
#[cfg(unix)]
pub(crate) fn fake_rustc(dir: &Path, name: &str, release: &str, commit: &str, host: &str) -> String {
    let p = dir.join(name);
    StandIn::new(dir, name)
        .stdout(&format!("rustc {release}"))
        .stdout("binary: rustc")
        .stdout(&format!("commit-hash: {commit}"))
        .stdout("commit-date: d")
        .stdout(&format!("host: {host}"))
        .stdout(&format!("release: {release}"))
        .stdout("LLVM version: 1")
        .write_single_file(&p)
        .unwrap();
    p.display().to_string()
}

#[test]
fn shell_and_rust_agree_and_the_hash_is_stable_between_runs() {
    let f = Fixture::new();
    let (a, dirty) = f.both(&[]);
    assert!(!dirty && a.len() >= 40);
    assert_eq!(f.both(&[]).0, a);
}

#[test]
fn a_changed_input_in_a_commit_changes_the_hash() {
    let f = Fixture::new();
    let before = f.both(&[]).0;
    std::fs::write(f.root().join("tools/paddock-dev/src/main.rs"), "fn main() { }\n").unwrap();
    git(f.root(), &["commit", "-qam", "fix: change"]);
    let after = f.both(&[]);
    assert!(!after.1 && after.0 != before);
}

#[cfg(unix)]
#[test]
fn the_compiler_release_and_commit_hash_count_and_the_host_does_not() {
    let f = Fixture::new();
    let d = tempfile::tempdir().unwrap();
    let a = fake_rustc(d.path(), "a", "1.90.0", "aaaa", "aarch64-apple-darwin");
    let same_other_host = fake_rustc(d.path(), "b", "1.90.0", "aaaa", "x86_64-pc-windows-msvc");
    let newer = fake_rustc(d.path(), "c", "1.91.0", "aaaa", "aarch64-apple-darwin");
    let other_commit = fake_rustc(d.path(), "d", "1.90.0", "bbbb", "aarch64-apple-darwin");
    let h = |p: &str| f.both(&[("RUSTC", p.to_string())]).0;
    assert_eq!(h(&a), h(&same_other_host), "the host line is not part of the hash");
    assert_ne!(h(&a), h(&newer));
    assert_ne!(h(&a), h(&other_commit));
}

#[cfg(unix)]
#[test]
fn the_compiler_is_resolved_like_cargo_does() {
    let f = Fixture::new();
    let d = tempfile::tempdir().unwrap();
    let via_env = fake_rustc(d.path(), "env", "1.80.0", "e", "h");
    let via_build_env = fake_rustc(d.path(), "benv", "1.81.0", "f", "h");
    let via_config = fake_rustc(d.path(), "cfg", "1.82.0", "g", "h");
    let default = f.both(&[]).0;
    // CARGO_BUILD_RUSTC alone.
    let by_build_env = f.both(&[("CARGO_BUILD_RUSTC", via_build_env.clone())]).0;
    assert_ne!(by_build_env, default);
    // RUSTC wins over CARGO_BUILD_RUSTC.
    let by_env = f
        .both(&[("RUSTC", via_env.clone()), ("CARGO_BUILD_RUSTC", via_build_env.clone())])
        .0;
    assert_eq!(by_env, f.both(&[("RUSTC", via_env)]).0);
    assert_ne!(by_env, by_build_env);
    // `build.rustc` from the repository's .cargo/config.toml.
    std::fs::write(f.root().join(".cargo/config.toml"), format!("[build]\nrustc = \"{via_config}\"\n")).unwrap();
    git(f.root(), &["commit", "-qam", "chore: pin a compiler in config"]);
    let by_config = f.both(&[]).0;
    assert_ne!(by_config, default);
    // The environment still wins over the config.
    assert_eq!(f.both(&[("CARGO_BUILD_RUSTC", via_build_env)]).0.len(), by_config.len());
    assert_ne!(
        f.both(&[("CARGO_BUILD_RUSTC", fake_rustc(d.path(), "again", "1.99.9", "z", "h"))])
            .0,
        by_config
    );
}

#[test]
fn a_new_untracked_file_under_an_input_path_makes_the_wrapper_build() {
    let f = Fixture::new();
    assert!(!f.both(&[]).1);
    std::fs::write(f.root().join("tools/paddock-dev/src/new_module.rs"), "// new\n").unwrap();
    assert!(f.both(&[]).1, "an untracked, non-ignored file is not in HEAD's tree");
    std::fs::remove_file(f.root().join("tools/paddock-dev/src/new_module.rs")).unwrap();
    // The local build folder is ignored and never counts as a change.
    std::fs::create_dir_all(f.root().join("tools/paddock-dev/target/release")).unwrap();
    std::fs::write(f.root().join("tools/paddock-dev/target/release/paddock-dev"), "bin").unwrap();
    assert!(!f.both(&[]).1);
    // A modified tracked file is dirty too.
    std::fs::write(f.root().join("tools/paddock-dev/src/main.rs"), "fn main() { 1; }\n").unwrap();
    assert!(f.both(&[]).1);
}

#[test]
fn the_wrapper_finds_the_root_from_a_subfolder_and_refuses_to_run_outside_a_repository() {
    let f = Fixture::new();
    let (hash, _) = f.shell(&f.env(&[]));
    assert!(!hash.is_empty(), "run from tools/paddock-dev/src");
    let outside = tempfile::tempdir().unwrap();
    let out = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .arg("--wrapper-hash")
        .current_dir(outside.path())
        .env("GIT_CEILING_DIRECTORIES", outside.path().parent().unwrap())
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(2));
    assert!(String::from_utf8_lossy(&out.stderr).contains("inside the Paddock repository"));
}

// The flag checks are three tests, not one: each `both` runs the shell wrapper (about 35 programs, slow to start under Git bash)
// and the Rust side, about 4 s on the Windows runner, so twelve in one test took 50 s of its 60 s and timed out in runs 7725,
// 7812 and 7819; split, nextest runs them side by side.

#[test]
fn compiler_flags_are_part_of_the_hash_in_both_implementations() {
    let f = Fixture::new();
    let plain = f.both(&[]).0;
    let rustflags = f.both(&[("RUSTFLAGS", "-C target-cpu=native".to_string())]).0;
    let encoded = f.both(&[("CARGO_ENCODED_RUSTFLAGS", "-Ca\u{1f}-Cb".to_string())]).0;
    assert!(plain != rustflags && plain != encoded && rustflags != encoded);
}

#[test]
fn build_profile_and_target_variables_count_and_the_job_count_does_not() {
    let f = Fixture::new();
    let plain = f.both(&[]).0;
    for (k, v) in [
        ("CARGO_BUILD_RUSTFLAGS", "-Ca"),
        ("CARGO_PROFILE_RELEASE_OPT_LEVEL", "1"),
        ("CARGO_TARGET_X86_64_UNKNOWN_LINUX_GNU_RUSTFLAGS", "-Cb"),
        ("CARGO_BUILD_TARGET", "wasm32-unknown-unknown"),
    ] {
        assert_ne!(f.both(&[(k, v.to_string())]).0, plain, "{k}");
    }
    assert_eq!(
        f.both(&[("CARGO_BUILD_JOBS", "3".to_string())]).0,
        plain,
        "the job count does not change the binary"
    );
}

#[test]
fn every_cargo_config_the_tool_reads_is_part_of_the_hash_in_both_implementations() {
    let f = Fixture::new();
    let plain = f.both(&[]).0;
    // A `rustflags` line in a committed config (a target table) and in $CARGO_HOME's config.
    std::fs::write(
        f.root().join(".cargo/config.toml"),
        "[target.x86_64-pc-windows-msvc]\nrustflags = [\"-C\", \"target-feature=+crt-static\"]\n",
    )
    .unwrap();
    git(f.root(), &["commit", "-qam", "chore: static crt"]);
    let committed = f.both(&[]).0;
    assert_ne!(committed, plain);
    std::fs::write(
        f.cargo_home.path().join("config.toml"),
        "[build]\nrustflags = [\"-D\", \"warnings\"]\n",
    )
    .unwrap();
    let with_home = f.both(&[]).0;
    assert_ne!(with_home, committed);
    // Any change to a config counts, whatever the table: a profile or a linker in $CARGO_HOME's config.
    std::fs::write(
        f.cargo_home.path().join("config.toml"),
        "[profile.release]\nlto = true\n[target.x86_64-unknown-linux-gnu]\nlinker = \"clang\"\n",
    )
    .unwrap();
    let profile = f.both(&[]).0;
    assert_ne!(profile, committed);
    assert_ne!(profile, with_home);
    // The git-ignored include next to the tool counts too.
    std::fs::remove_file(f.cargo_home.path().join("config.toml")).unwrap();
    std::fs::create_dir_all(f.root().join("tools/paddock-dev/.cargo")).unwrap();
    std::fs::write(
        f.root().join("tools/paddock-dev/.cargo/ci.toml"),
        "[build]\nrustflags = [\"-Dx\"]\n",
    )
    .unwrap();
    let included = f.both(&[]).0;
    assert_ne!(included, committed);
    // A config above the repository counts as well (cargo reads every ancestor's `.cargo`).
    let above = f.dir.path().join(".cargo");
    std::fs::create_dir_all(&above).unwrap();
    std::fs::write(above.join("config.toml"), "[build]\nrustflags = [\"-Dy\"]\n").unwrap();
    let with_above = f.both(&[]).0;
    std::fs::remove_dir_all(&above).unwrap();
    assert_ne!(with_above, included);
}

/// CI's build-folder action writes `tools/paddock-dev/.cargo/ci.toml` (only `build.target-dir`, the job slot's folder) after
/// job-isolation took the slot with `./dev`; the release step's `./dev` then saw another hash and rebuilt the tool after the
/// job's temp folder was gone (runs 7774, 7810 and 7819, macOS). The build folder never changes the binary, as
/// `CARGO_TARGET_DIR` does not: a config that names nothing else is not hashed, whatever folder it names.
#[test]
fn a_config_that_only_names_the_build_folder_does_not_change_the_hash() {
    let f = Fixture::new();
    let ci = f.root().join("tools/paddock-dev/.cargo/ci.toml");
    std::fs::create_dir_all(ci.parent().unwrap()).unwrap();
    std::fs::write(
        f.root().join(".gitignore"),
        "/tools/paddock-dev/target/\n/tools/paddock-dev/.cargo/ci.toml\n",
    )
    .unwrap();
    git(f.root(), &["commit", "-qam", "chore: ignore ci.toml"]);
    let plain = f.both(&[]);
    assert!(!plain.1);
    for slot in ["s1", "s2"] {
        std::fs::write(
            &ci,
            format!(
                "# Written by `dev ci build-folder` for this CI job (git-ignored).\n[build]\r\ntarget-dir = 'C:/ci/target-paddock-{slot}'\n"
            ),
        )
        .unwrap();
        assert_eq!(f.both(&[]), plain, "a build folder ({slot}) is not part of the hash");
        // The same file with the remap of that folder (user decision 142), and a container's remap alone: the folder is still the
        // only thing it names, so a slot's own folder in the flag never changes the hash (both implementations, as the wrapper's awk).
        std::fs::write(
            &ci,
            format!(
                "# Written by `./dev ci build-folder` for this CI job (git-ignored).\n[build]\ntarget-dir = 'C:/ci/target-paddock-{slot}'\n\
                 [target.'cfg(all())']\nrustflags = ['--remap-path-prefix=C:/ci/target-paddock-{slot}=/paddock-target']\n"
            ),
        )
        .unwrap();
        assert_eq!(f.both(&[]), plain, "the remap of the build folder ({slot}) is not part of the hash");
        std::fs::write(
            &ci,
            format!("[target.'cfg(all())']\r\nrustflags = ['--remap-path-prefix=/work/ws-{slot}/target=/paddock-target']\r\n"),
        )
        .unwrap();
        assert_eq!(f.both(&[]), plain, "nor a container's remap alone ({slot})");
    }
    std::fs::write(f.cargo_home.path().join("config.toml"), "build.target-dir = \"/elsewhere\"\n").unwrap();
    assert_eq!(f.both(&[]), plain, "nor as a dotted key in $CARGO_HOME's config");
    std::fs::remove_file(f.cargo_home.path().join("config.toml")).unwrap();
    // Anything else next to the build folder counts, and so does a `target-dir` outside `[build]` (not cargo's key).
    for other in [
        "[build]\ntarget-dir = 'x'\nrustflags = [\"-Dx\"]\n",
        "[build]\ntarget-dir = 'x'\n[profile.release]\nlto = true\n",
        "[profile.release]\ntarget-dir = 'x'\n",
        "build = { target-dir = 'x' }\n",
        // Only the remap of the build folder to the one fixed name is skipped: another flag, another target or another table counts.
        "[target.'cfg(all())']\nrustflags = ['-Dwarnings']\n",
        "[target.'cfg(all())']\nrustflags = ['--remap-path-prefix=x=/elsewhere']\n",
        "[target.'cfg(all())']\nrustflags = ['--remap-path-prefix=x=/paddock-target', '-Dwarnings']\n",
        "[target.'cfg(unix)']\nrustflags = ['--remap-path-prefix=x=/paddock-target']\n",
        "[target.'cfg(all())']\nlinker = 'x'\n",
    ] {
        std::fs::write(&ci, other).unwrap();
        assert_ne!(f.both(&[]).0, plain.0, "{other:?} is hashed");
    }
}

/// A stand-in program at `path` (its folder is made); install it when its answers are set.
#[cfg(unix)]
pub(crate) fn stand_in_at(path: &Path) -> StandIn {
    let dir = path.parent().unwrap();
    std::fs::create_dir_all(dir).unwrap();
    StandIn::new(dir, path.file_name().unwrap().to_str().unwrap())
}

/// Writes `tool` as one self-contained file at `path` (its folder is made), the way a built or downloaded tool is a single file.
#[cfg(unix)]
pub(crate) fn write_tool(path: &Path, tool: &StandIn) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    tool.write_single_file(path).unwrap();
}

/// A tool that does nothing and succeeds (a cached or old entry the wrapper only lists, prunes or probes).
#[cfg(unix)]
pub(crate) fn idle_tool() -> StandIn {
    StandIn::new(Path::new(""), "idle")
}

/// A stand-in `cargo` in `shims`, answering as `build` says. With `folder_rule` it takes its build folder from
/// `--config build.target-dir='...'` and fails when `CARGO_TARGET_DIR` reaches it: sccache hashes every `CARGO_*` variable, so the
/// variable defeats the compile cache across worktrees (lessons.md). `conformance/ci/dev-tool-publish.sh` builds one folder per
/// tool, so its test turns the rule off.
#[cfg(unix)]
pub(crate) fn install_cargo(shims: &Path, folder_rule: bool, build: impl FnOnce(StandIn) -> StandIn) {
    std::fs::create_dir_all(shims).unwrap();
    let mut cargo = build(StandIn::new(shims, "cargo"));
    if folder_rule {
        cargo = cargo.when(
            &Case::new().env_is_set("CARGO_TARGET_DIR"),
            Actions::new()
                .stderr("CARGO_TARGET_DIR reached cargo: pass --config build.target-dir")
                .exit(97),
        );
    }
    cargo.install().unwrap();
}

/// The build folder a stand-in `cargo` was given: `--config build.target-dir='...'`, without the quotes.
#[cfg(unix)]
pub(crate) const BUILD_FOLDER: &str = "{flag:build.target-dir='|'}";

/// The tool a stand-in `cargo` "builds": answers `--version`, `self` (the hash it was built for, as the real tool shows) and
/// otherwise prints `says` (a template the tool fills when it runs: write `{{env:NAME}}` for a variable).
#[cfg(unix)]
pub(crate) fn built_tool(says: &str, hash: &str) -> StandIn {
    StandIn::new(Path::new(""), "paddock-dev")
        .answers(Actions::new().stdout_with(says))
        .when_args(&["--version"], Actions::new().stdout("0"))
        .when_args(&["self"], Actions::new().stdout(&format!("embedded {hash}")))
}

/// A call of `cargo build` that is given its build folder with `--config build.target-dir='...'` (a probe such as `cargo --version`
/// builds nothing).
#[cfg(unix)]
pub(crate) fn build_call() -> Case {
    Case::new().args_text_contains("build.target-dir=")
}

/// `cargo` answers a call that is given a build folder with `builds`, the two questions whether it runs at all, and any other call as it was
/// set to: when nothing was set, such a call is refused.
#[cfg(unix)]
pub(crate) fn building(cargo: StandIn, builds: Actions) -> StandIn {
    cargo
        .when_args(&["--version"], Actions::new().stdout("cargo 1.90.0"))
        .when_args(&["clippy", "--version"], Actions::new().stdout("clippy 0.1.90"))
        .when(&build_call(), builds)
}

/// The build folder of a stand-in `cargo` that has no folder rule (`conformance/ci/dev-tool-publish.sh` passes `CARGO_TARGET_DIR`).
#[cfg(unix)]
pub(crate) const BUILD_FOLDER_ENV: &str = "{env:CARGO_TARGET_DIR}";

/// The steps of a stand-in `cargo` that "builds" `tool` into the build folder `folder` (a template) after running `pre`.
#[cfg(unix)]
pub(crate) fn cargo_builds(folder: &str, pre: Actions, tool: &StandIn) -> Actions {
    pre.makes_dir(&format!("{folder}/release"))
        .installs(&format!("{folder}/release/paddock-dev"), tool)
}

/// A stand-in `cargo` that "builds" a tool answering `--version`, `self hash` (the hash it was built for, as the real tool shows)
/// and a marker.
#[cfg(unix)]
pub(crate) fn shim_cargo() -> Actions {
    cargo_builds(BUILD_FOLDER, Actions::new(), &built_tool("built-by-shim", "{env:PADDOCK_DEV_HASH}"))
}

/// An `extra_env` value that removes the variable instead of setting it.
#[cfg(unix)]
const UNSET: &str = "<unset>";

/// Runs the whole wrapper (not just `--wrapper-hash`) with a scratch cache and a stand-in `cargo` that "builds" a script.
#[cfg(unix)]
fn run_wrapper(f: &Fixture, home: &Path, extra_env: &[(&str, String)]) -> (i32, String, String) {
    run_wrapper_with_cargo(f, home, extra_env, |c| building(c, shim_cargo()))
}

/// [`run_wrapper`] with a `cargo` of the test's own.
#[cfg(unix)]
pub(crate) fn run_wrapper_with_cargo(
    f: &Fixture,
    home: &Path,
    extra_env: &[(&str, String)],
    cargo: impl FnOnce(StandIn) -> StandIn,
) -> (i32, String, String) {
    run_wrapper_args(f, home, &["hello"], extra_env, cargo)
}

/// Where `dev` looks for the kept compile cache in these tests: a folder that no machine has. Without the variable, and with an empty one too,
/// it takes the machine's own `/sccache`, with a lock that real builds hold (ER-14).
#[cfg(unix)]
pub(crate) const NO_KEPT_CACHE: (&str, &str) = ("PADDOCK_SCCACHE_MOUNT", "/nonexistent/volume");

/// [`run_wrapper_with_cargo`] with arguments of the test's own.
#[cfg(unix)]
fn run_wrapper_args(
    f: &Fixture,
    home: &Path,
    args: &[&str],
    extra_env: &[(&str, String)],
    cargo: impl FnOnce(StandIn) -> StandIn,
) -> (i32, String, String) {
    let shims = f.cargo_home.path().join("shims");
    install_cargo(&shims, true, cargo);
    let shims_dir = shims.to_path_buf();
    let mut cmd = TestCommand::new("sh");
    cmd.arg(f.root().join("dev"))
        .args(args)
        .current_dir(f.root())
        .path_first(&shims_dir)
        .env("PADDOCK_DEV_HOME", home)
        .env("PADDOCK_DEV_TARGET_DIR", f.cargo_home.path().join("target"))
        .env("CARGO_HOME", f.cargo_home.path())
        // The toolchain install lock lives in RUSTUP_HOME: never the user's.
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
        .env_remove("RUSTC")
        .env_remove("CARGO_BUILD_RUSTC")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        // `dev` changes its messages and defaults on a CI runner; a test opts in through `extra_env`.
        .env_remove("GITHUB_ACTIONS")
        .env_remove("PADDOCK_DEV")
        // What decides whether a cold build goes through the compile cache (a developer's shim, a tag run's ref).
        .env_remove("RUSTC_WRAPPER")
        .env_remove("GITHUB_REF")
        .env_remove("PADDOCK_TAG_REHEARSAL")
        .env_remove("PADDOCK_DEV_SELFBUILD_CACHE");
    // The value `UNSET` removes the variable (a test of a variable the harness itself sets).
    for (k, v) in extra_env {
        assert!(
            *k != NO_KEPT_CACHE.0 || !(v.is_empty() || v == UNSET),
            "{k} without a value is the machine's own /sccache: use NO_KEPT_CACHE"
        );
        if v == UNSET {
            cmd.env_remove(k);
        } else {
            cmd.env(k, v);
        }
    }
    let out = cmd.output().unwrap();
    (
        out.status.code().unwrap(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// Without a place for the lock nothing is built: a build beside another one is what the lock is there to stop.
#[cfg(unix)]
#[test]
fn without_a_folder_for_the_build_lock_nothing_is_built() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let home = scratch.path().join("home");
    std::fs::create_dir(&home).unwrap();
    std::fs::write(home.join("locks"), "a file in its place").unwrap();
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 1, "{err}");
    assert!(
        err.contains("::error::./dev cannot make the folder") && err.contains("Next step:"),
        "{err}"
    );
    assert!(!home.join("bin").try_exists().unwrap(), "nothing was built: {err}");
}

#[cfg(unix)]
#[test]
fn a_cached_binary_that_does_not_run_is_replaced_and_a_good_one_is_used_as_it_is() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let env = [("RUSTC", rustc.clone())];
    let (hash, _) = f.both(&env);
    let home = scratch.path().join("home");
    let cached = home.join("bin").join(&hash).join("paddock-dev-test-host");
    // A damaged cache entry: an empty file that is executable.
    std::fs::create_dir_all(cached.parent().unwrap()).unwrap();
    paddock_testkit::exe::write_program(&cached, "").unwrap();
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("does not run or is not for hash"), "{err}");
    // The rebuilt copy is cached and answers --version, so the next run uses it without building.
    std::fs::remove_dir_all(f.cargo_home.path().join("target")).unwrap();
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim(), err.as_str()), (0, "built-by-shim", ""));
    assert!(!f.cargo_home.path().join("target").try_exists().unwrap(), "no second build");
}

/// Git Bash on Windows: the build folder reaches cargo inside `--config build.target-dir='...'`, where MSYS does not turn a
/// `/c/Users/...` path into `C:/Users/...`, so cargo built into `C:\\c\\Users\\...` and the wrapper found an old binary in the
/// folder it named (run 8208: "built a paddock-dev that is not for hash ... three times in a row", five Windows jobs). Where
/// `cygpath` exists the folder is passed in its mixed form (`cygpath -m`). A stand-in `cygpath` records the call; it answers the
/// same path, so the build still lands where the wrapper looks.
#[cfg(unix)]
#[test]
fn where_cygpath_exists_the_build_folder_reaches_cargo_in_its_windows_form() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let calls = scratch.path().join("cygpath-calls");
    let log = || Actions::new().appends_with(&calls.display().to_string(), "{args}\n");
    stand_in_at(&f.cargo_home.path().join("shims").join("cygpath"))
        .answers(log().stdout_with("{arg:1}"))
        .when_args(&["-m"], log().stdout_with("{arg:2}"))
        .install()
        .unwrap();
    let home = scratch.path().join("home");
    let (code, out, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    let seen = std::fs::read_to_string(&calls).unwrap_or_default();
    let target = f.cargo_home.path().join("target");
    assert!(
        seen.lines().any(|l| l.starts_with("-m ") && l.contains(&*target.to_string_lossy())),
        "the build folder went to cargo without cygpath -m: {seen:?}"
    );
}

/// A cached tool that answers `--version` and otherwise says it ran (what an old cached binary would do).
#[cfg(unix)]
fn cached_tool(path: &Path) {
    cached_tool_for(path, "some-hash");
}

/// The same, built for `hash` (`self hash` says so, as the real tool does): the wrapper runs it only under that hash.
#[cfg(unix)]
fn cached_tool_for(path: &Path, hash: &str) {
    write_tool(
        path,
        &StandIn::new(Path::new(""), "cached")
            .answers(Actions::new().stdout_with("cached ran {args}"))
            .when_args(&["--version"], Actions::new().stdout("0"))
            .when_args(&["self"], Actions::new().stdout(&format!("embedded {hash}"))),
    );
}

/// A CI job pins its tool once (job-isolation). The launcher of a step starts that one: finding it anew took 2.5 to 6 s for each command on
/// Windows (CI run 11805). Everything else, and a job without a pin, is as before.
#[cfg(unix)]
#[test]
fn the_launcher_of_a_ci_step_is_the_tool_the_job_pinned() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    let home = scratch.path().join("home");
    cached_tool_for(&home.join("bin").join(&hash).join("paddock-dev-test-host"), &hash);
    let pinned = scratch.path().join("pinned");
    write_tool(
        &pinned,
        &StandIn::new(Path::new(""), "pinned").answers(Actions::new().stdout_with("pinned ran {args}")),
    );
    let ci = ("GITHUB_ACTIONS", "true".to_string());
    let pin = |p: &Path| ("PADDOCK_DEV", p.display().to_string());
    let run = |args: &[&str], env: &[(&str, String)]| {
        let mut env = env.to_vec();
        env.push(("RUSTC", rustc.clone()));
        let (code, out, err) = run_wrapper_args(&f, &home, args, &env, |c| building(c, shim_cargo()));
        assert_eq!(code, 0, "{err}");
        out.trim().to_string()
    };
    for args in [["ci", "step"], ["ci", "run"]] {
        assert_eq!(run(&args, &[ci.clone(), pin(&pinned)]), format!("pinned ran {}", args.join(" ")));
        assert_eq!(
            run(&args, &[pin(&pinned)]),
            format!("cached ran {}", args.join(" ")),
            "not a CI job"
        );
        assert_eq!(
            run(&args, std::slice::from_ref(&ci)),
            format!("cached ran {}", args.join(" ")),
            "nothing pinned"
        );
        assert_eq!(
            run(&args, &[ci.clone(), pin(&scratch.path().join("gone"))]),
            format!("cached ran {}", args.join(" ")),
            "the pinned one is gone"
        );
    }
    assert_eq!(run(&["ci", "plan"], &[ci, pin(&pinned)]), "cached ran ci plan", "only the launcher");
}

/// The front of a tool judges an agent's command, not what `./dev` starts for it (`gen check` runs `cargo test`). What `./dev run` starts is the
/// agent's own.
#[cfg(unix)]
#[test]
fn what_the_tool_starts_counts_as_judged_and_the_command_of_run_does_not() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    let home = scratch.path().join("home");
    write_tool(
        &home.join("bin").join(&hash).join("paddock-dev-test-host"),
        &StandIn::new(Path::new(""), "cached")
            .answers(Actions::new().stdout_with("judged:{env:DEVKIT_RULES_JUDGED}"))
            .when_args(&["--version"], Actions::new().stdout("0"))
            .when_args(&["self"], Actions::new().stdout(&format!("embedded {hash}"))),
    );
    for (args, said) in [
        (["gen", "check"], "judged:1"),
        (["run", "--"], "judged:"),
        (["throttle", "--"], "judged:"),
    ] {
        let env = [("RUSTC", rustc.clone())];
        let (code, out, err) = run_wrapper_args(&f, &home, &args, &env, |c| building(c, shim_cargo()));
        assert_eq!((code, out.trim()), (0, said), "{err}");
    }
}

/// A git hook runs its commands with `GIT_DIR` set (and a worktree's hooks may set `GIT_WORK_TREE`): the wrapper finds the repository
/// from where it is, never from what it inherited, or it hashes another repository's inputs (or none) and builds the wrong tool.
#[cfg(unix)]
#[test]
fn an_inherited_git_dir_or_work_tree_does_not_move_the_wrapper_to_another_repository() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let env = [("RUSTC", rustc.clone())];
    let (hash, _) = f.both(&env);
    let home = scratch.path().join("home");
    cached_tool_for(&home.join("bin").join(&hash).join("paddock-dev-test-host"), &hash);
    // Another repository, named by the variables a hook would have set.
    let other = scratch.path().join("other");
    std::fs::create_dir_all(&other).unwrap();
    assert!(
        TestCommand::new("git")
            .args(["init", "-q"])
            .current_dir(&other)
            .status()
            .unwrap()
            .success()
    );
    let mut hooked = env.to_vec();
    hooked.push(("GIT_DIR", other.join(".git").display().to_string()));
    hooked.push(("GIT_WORK_TREE", other.display().to_string()));
    let (code, out, err) = run_wrapper(&f, &home, &hooked);
    assert_eq!((code, out.trim()), (0, "cached ran hello"), "{err}");
}

#[cfg(unix)]
#[test]
fn without_a_compiler_no_cached_binary_is_run_and_the_error_names_the_next_step() {
    // Run 8034: an old cached tool without `ci build-jobs` ran in place of the one for this commit and exited 2. Fail closed (ER-33).
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let missing = [("RUSTC", scratch.path().join("no-such-rustc").display().to_string())];
    let (code, _, err) = run_wrapper(&f, &home, &missing);
    assert_eq!(code, 2);
    assert!(err.contains("rustup") && err.contains("rustc was not found"), "{err}");
    for root in ["bin", "bin-source"] {
        cached_tool(&home.join(root).join("some-hash/paddock-dev-test-host"));
    }
    for extra in [
        vec![],
        vec![("GITHUB_ACTIONS", "true".to_string())],
        vec![("PADDOCK_DEV_DOWNLOAD", "0".to_string())],
    ] {
        let env: Vec<_> = missing.iter().cloned().chain(extra).collect();
        let (code, out, err) = run_wrapper(&f, &home, &env);
        assert_eq!(code, 2, "{out}{err}");
        assert!(!out.contains("cached ran"), "{out}");
        assert!(
            err.contains("::error::./dev: no Rust compiler runs here") && err.contains("rustup toolchain install"),
            "{err}"
        );
    }
}

/// What the stand-in for rustup does with `toolchain install`. Everything else it answers as the real one.
#[cfg(unix)]
#[derive(Clone, Copy)]
enum Rustup {
    Works,
    /// It ends with 1 and leaves nothing.
    Fails,
    /// It is killed in the middle: a compiler that runs, without the last file.
    Killed,
    /// It ends with 0, and the last file is not there.
    Short,
    /// It works, and meanwhile somebody else's install of the same version, without our lock, comes this far in the real home.
    Beside(Theirs),
}

#[cfg(unix)]
#[derive(Clone, Copy, PartialEq)]
enum Theirs {
    Finished,
    Unfinished,
    /// A folder with nothing in it, as in the moment when an install begins to write.
    Empty,
}

/// What `rustc -vV` prints for the pinned toolchain.
#[cfg(unix)]
fn rustc_version_lines(a: Actions) -> Actions {
    a.stdout("rustc 1.90.0")
        .stdout("binary: rustc")
        .stdout("commit-hash: aaaa")
        .stdout("commit-date: d")
        .stdout("host: test-host")
        .stdout("release: 1.90.0")
        .stdout("LLVM version: 1")
}

/// The stand-in for rustc runs only where a toolchain has one, as the real one does.
#[cfg(unix)]
fn no_compiler() -> Case {
    Case::new().file_missing_with("{env:RUSTUP_HOME}/toolchains/1.90.0-test-host/bin/rustc")
}

/// The stand-in for rustc that also knows a toolchain by its path, as the real one does: then only that folder counts.
#[cfg(unix)]
const RUSTC: &str = r#"#!/bin/sh
case ${RUSTUP_TOOLCHAIN-} in /*) at=$RUSTUP_TOOLCHAIN ;; *) at=$RUSTUP_HOME/toolchains/1.90.0-test-host ;; esac
[ -e "$at/bin/rustc" ] || { echo "error: toolchain '$at' is not installed" >&2; exit 1; }
printf '%s\n' 'rustc 1.90.0' 'binary: rustc' 'commit-hash: aaaa' 'commit-date: d' 'host: test-host' 'release: 1.90.0' 'LLVM version: 1'
"#;

/// A Windows-shaped runner: rustup is there, its `rustc` shim cannot run until the pinned toolchain is installed, no RUSTC is set.
/// Returns the folder of the shims and the log of the fake rustup.
#[cfg(unix)]
fn rustup_without_toolchain(f: &Fixture, how: Rustup) -> (PathBuf, PathBuf) {
    std::fs::write(
        f.root().join("rust-toolchain.toml"),
        "[toolchain]\nchannel = \"1.90.0\"\nprofile = \"minimal\"\ncomponents = [\"clippy\"]\n",
    )
    .unwrap();
    let shims = f.cargo_home.path().join("shims");
    std::fs::create_dir_all(&shims).unwrap();
    let log = f.cargo_home.path().join("rustup.log");
    paddock_testkit::exe::write_program(shims.join("rustc"), RUSTC).unwrap();
    let real = f.cargo_home.path().join("rustup");
    let made = |what: &str, last: bool| {
        let folder = format!("{}/toolchains/$name-test-host", real.display());
        let last = if last { format!(": >\"{folder}/{LAST_FILE}\"") } else { ":".into() };
        format!("mkdir -p \"{folder}{what}\"; {last}")
    };
    let middle = match how {
        Rustup::Works => String::new(),
        Rustup::Fails => "gone".into(),
        Rustup::Killed => "kill -9 $$".into(),
        Rustup::Short => "exit 0".into(),
        Rustup::Beside(Theirs::Finished) => made("/lib/rustlib", true),
        Rustup::Beside(Theirs::Unfinished) => made("/lib/rustlib", false),
        Rustup::Beside(Theirs::Empty) => made("", false),
    };
    // As the real one behaves (measured on 29 December 2026): an install onto a folder without the last file fails, and works after an
    // uninstall; the first toolchain that is installed by its name is the default one. An install that fails removes the whole folder when
    // there was none at its begin (rustup 1.29.3, `install_into` in src/dist/mod.rs).
    let script = format!(
        r#"#!/bin/sh
: "${{RUSTUP_HOME:?}}"
echo "$PWD: $* [auto=${{RUSTUP_AUTO_INSTALL-}} home=$RUSTUP_HOME]" >>'{log}'
name=1.90.0
case "$1 $2" in
  "show home") echo "$RUSTUP_HOME"; exit ;;
  "show ") echo "Default host: test-host"; echo "rustup home:  $RUSTUP_HOME"; exit ;;
  "--version ") echo "rustup 9.9.9 (test)"; exit ;;
  "default ") grep -q default_toolchain "$RUSTUP_HOME/settings.toml" 2>/dev/null; exit ;;
  "default "*) echo "default_toolchain = \"$2-test-host\"" >>"$RUSTUP_HOME/settings.toml"; exit ;;
  "toolchain uninstall") rm -rf "$RUSTUP_HOME/toolchains/${{3:?}}"; exit ;;
  "toolchain install") [ -z "$3" ] || name=$3 ;;
  *) exit 1 ;;
esac
here=$RUSTUP_HOME/toolchains/$name-test-host
fresh=
[ -d "$here" ] || fresh=yes
gone() {{ [ -z "$fresh" ] || rm -rf "$here"; echo "error: could not rename" >&2; exit 1; }}
[ -n "$fresh" ] || [ -e "$here/{LAST_FILE}" ] || gone
mkdir -p "$here/lib/rustlib" "$here/bin"
: >"$here/bin/rustc"
printf '%s-test-host\n' rustc clippy-preview >"$here/lib/rustlib/components"
[ ! -e "$RUSTUP_HOME/settings.toml" ] || cp "$RUSTUP_HOME/settings.toml" "$here/settings that count"
{middle}
: >"$here/{LAST_FILE}"
[ -z "$3" ] || grep -q default_toolchain "$RUSTUP_HOME/settings.toml" 2>/dev/null || echo 'default_toolchain = "it"' >>"$RUSTUP_HOME/settings.toml"
"#,
        log = log.display(),
    );
    paddock_testkit::exe::write_program(shims.join("rustup"), &script).unwrap();
    // The install is checked by running cargo and the components the file asks for (clippy here); a test may replace this one.
    install_cargo(&shims, true, |c| c.stdout("cargo 1.90.0"));
    (shims, log)
}

#[cfg(unix)]
#[test]
fn a_runner_with_rustup_but_without_the_pinned_toolchain_installs_it_before_building() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let (_, log) = rustup_without_toolchain(&f, Rustup::Works);
    let (code, out, err) = run_wrapper(
        &f,
        &scratch.path().join("home"),
        &[("GITHUB_ACTIONS", "true".to_string()), ("PADDOCK_DEV_DOWNLOAD", "0".to_string())],
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "built-by-shim");
    assert!(
        err.contains("installing the toolchain") && err.contains("installed the pinned toolchain in"),
        "{err}"
    );
    let log = std::fs::read_to_string(log).unwrap();
    assert!(
        log.contains("tools/paddock-dev: toolchain install"),
        "rustup ran in the tool's folder, so it reads the file: {log}"
    );
}

#[cfg(unix)]
#[test]
fn a_failed_toolchain_install_is_an_error_with_the_next_step_and_runs_no_cached_tool() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    cached_tool(&home.join("bin/some-hash/paddock-dev-test-host"));
    rustup_without_toolchain(&f, Rustup::Fails);
    let (code, out, err) = run_wrapper(&f, &home, &[]);
    assert_eq!(code, 2, "{out}{err}");
    assert!(
        err.contains("::error::./dev: 'rustup toolchain install'") && err.contains("exit 1") && err.contains("network, disk, a proxy"),
        "{err}"
    );
    assert!(!out.contains("cached ran"), "{out}");
}

#[cfg(unix)]
#[test]
fn ensure_toolchain_succeeds_when_the_compiler_runs_after_the_install() {
    let f = Fixture::new();
    let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
    let shims_dir = shims.to_path_buf();
    let run = || {
        TestCommand::new("sh")
            .arg(f.root().join("dev"))
            .arg("--ensure-toolchain")
            .current_dir(f.root())
            .path_first(&shims_dir)
            .env("CARGO_HOME", f.cargo_home.path())
            .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
            .env_remove("RUSTC")
            .env_remove("CARGO_BUILD_RUSTC")
            .env_remove("CARGO_TARGET_DIR")
            .env_remove("CARGO_BUILD_TARGET_DIR")
            .output()
            .unwrap()
    };
    let first = run();
    assert_eq!(first.status.code(), Some(0), "{}", String::from_utf8_lossy(&first.stderr));
    // Second time the compiler runs: nothing is installed again.
    let second = run();
    assert_eq!(second.status.code(), Some(0));
    assert!(
        !String::from_utf8_lossy(&second.stderr).contains("installing"),
        "{}",
        String::from_utf8_lossy(&second.stderr)
    );
}

/// Windows' way, here through a stand-in `uname`: the install runs under the lock of the machine, a failure comes through with one error, and
/// no record is left that somebody would have to judge.
#[cfg(unix)]
#[test]
fn on_windows_the_toolchain_is_installed_under_the_machines_lock() {
    const LEFT: [&str; 2] = [".paddock-install-1.90.0.machine-lock", "toolchains"];
    let windows = |shims: &Path| {
        StandIn::new(shims, "uname")
            .stdout("MINGW64_NT-10.0")
            .install()
            .map(|_| ())
            .unwrap()
    };
    let files = |f: &Fixture| {
        let mut names: Vec<_> = std::fs::read_dir(f.cargo_home.path().join("rustup"))
            .unwrap()
            .map(|e| e.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    };
    let ensure = |f: &Fixture, shims: &Path| {
        let out = TestCommand::new("sh")
            .arg(f.root().join("dev"))
            .arg("--ensure-toolchain")
            .current_dir(f.root())
            .path_first(shims)
            .env("CARGO_HOME", f.cargo_home.path())
            .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
            .output()
            .unwrap();
        (out.status.code(), String::from_utf8_lossy(&out.stderr).into_owned())
    };
    for (how, want, errors) in [(Rustup::Works, 0, 0), (Rustup::Fails, 2, 2)] {
        let f = Fixture::new();
        let (shims, log) = rustup_without_toolchain(&f, how);
        windows(&shims);
        let (code, err) = ensure(&f, &shims);
        assert_eq!((code, err.matches("::error::").count()), (Some(want), errors), "{err}");
        assert_eq!(
            std::fs::read_to_string(log).unwrap().matches("toolchain install").count(),
            1,
            "{err}"
        );
        // A failed install leaves nothing in rustup's home but the lock's file.
        let left = if want == 0 { &LEFT[..] } else { &LEFT[..1] };
        assert_eq!(files(&f), left, "{err}");
    }
    for (how, want) in [(Rustup::Works, 0), (Rustup::Fails, 1)] {
        let f = Fixture::new();
        let (shims, _) = rustup_without_toolchain(&f, how);
        windows(&shims);
        let out = install_toolchain(&f, &shims, &["1.90.0", "clippy", ""]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(want), "{err}");
        assert_eq!(err.matches("::error::").count(), want as usize, "{err}");
        // An install by name makes the first toolchain the default one.
        let made = if want == 0 { &["settings.toml", LEFT[1]][..] } else { &[] };
        assert_eq!(files(&f), [&LEFT[..1], made].concat(), "{err}");
    }
}

/// A rustup whose install leaves the toolchain broken in the way `what` names, as the Windows runner's 1.100.0 after two jobs
/// installed it at once (CI run 8060: "cargo-clippy is not applicable to the toolchain") and after a repair uninstalled it under
/// running jobs (run 8063: "can't find crate for `std`"). Returns the shims and rustup's log.
#[cfg(unix)]
fn rustup_installing_broken(f: &Fixture, what: &str) -> (PathBuf, PathBuf) {
    let (shims, log) = rustup_without_toolchain(f, Rustup::Works);
    match what {
        "clippy" => install_cargo(&shims, true, |c| {
            c.stdout("cargo 1.90.0").when_args(
                &["clippy", "--version"],
                Actions::new()
                    .stderr("error: the 'cargo-clippy' binary is not applicable to the toolchain")
                    .exit(1),
            )
        }),
        "std" => StandIn::new(&shims, "rustc")
            .answers(rustc_version_lines(Actions::new()))
            .when_arg_contains(".rs", Actions::new().stderr("error[E0463]: can't find crate for 'std'").exit(1))
            .when(
                &no_compiler(),
                Actions::new().stderr("error: toolchain '1.90.0' is not installed").exit(1),
            )
            .install()
            .map(|_| ())
            .unwrap(),
        other => panic!("unknown breakage {other}"),
    }
    (shims, log)
}

#[cfg(unix)]
fn install_toolchain(f: &Fixture, shims: &Path, args: &[&str]) -> std::process::Output {
    // Run from outside any repository: the setup-rust action calls this mode before anything else is set up.
    let outside = tempfile::tempdir().unwrap();
    TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .arg("--install-toolchain")
        .args(args)
        .current_dir(outside.path())
        .path_first(shims)
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .unwrap()
}

/// ER-26 (runs 8027, 8028, 8060, 8063): a toolchain whose install finished but whose std, cargo, clippy or rustfmt does not work is an
/// error that names the manual repair, done with no jobs running. Nobody uninstalls a finished toolchain: other jobs on the runner may be
/// compiling with it (run 8063: a repair's uninstall took std away from four running jobs). The error holds the compiler's own words.
#[cfg(unix)]
#[test]
fn a_broken_toolchain_is_an_error_naming_the_manual_repair_and_is_never_uninstalled() {
    for (what, says, was_there) in [
        (
            "clippy",
            "cargo clippy does not run (exit 1): error: the 'cargo-clippy' binary is not applicable to the toolchain",
        ),
        (
            "std",
            "a std program does not compile (exit 1): error[E0463]: can't find crate for 'std'",
        ),
    ]
    .into_iter()
    .flat_map(|(what, says)| [(what, says, true), (what, says, false)])
    {
        let f = Fixture::new();
        let (shims, log) = rustup_installing_broken(&f, what);
        let folder = toolchain_folder(&f, "1.90.0-test-host");
        if was_there {
            std::fs::create_dir_all(folder.join("lib/rustlib")).unwrap();
            std::fs::write(folder.join(LAST_FILE), "").unwrap();
        }
        let out = install_toolchain(&f, &shims, &["1.90.0", "clippy", ""]);
        let err = String::from_utf8_lossy(&out.stderr);
        assert_eq!(out.status.code(), Some(1), "{what}: {err}");
        assert_eq!(err.matches("::error::").count(), 1, "{what}: one error line (ER-27): {err}");
        assert!(
            err.contains(says)
                && was_there == err.contains("with no jobs running, run 'rustup toolchain uninstall 1.90.0'")
                && was_there != err.contains("was changed"),
            "{what}: {err}"
        );
        // One that is there already stays, a new one that doesn't work never comes to its place.
        assert_eq!(folder.try_exists().unwrap(), was_there, "{what}");
        let log = std::fs::read_to_string(log).unwrap();
        assert!(!log.contains("uninstall"), "{what}: a finished toolchain stays: {log}");
        assert_eq!(log.matches("toolchain install").count(), 1, "{what}: {log}");
        assert!(
            !f.cargo_home
                .path()
                .join("rustup/.paddock-install-1.90.0.lock")
                .try_exists()
                .unwrap(),
            "{what}: the lock is released on failure too"
        );
    }
}

/// ./dev's own install (a machine whose rustc does not run) checks the toolchain the same way and never uninstalls it either.
#[cfg(unix)]
#[test]
fn ensure_toolchain_refuses_a_broken_install_without_uninstalling_it() {
    let f = Fixture::new();
    let (shims, log) = rustup_installing_broken(&f, "clippy");
    let out = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .arg("--ensure-toolchain")
        .current_dir(f.root())
        .path_first(&shims)
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .env_remove("RUSTC")
        .env_remove("CARGO_BUILD_RUSTC")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_ne!(out.status.code(), Some(0), "{err}");
    assert!(err.contains("cargo clippy does not run") && err.contains("was changed"), "{err}");
    assert!(!toolchain_folder(&f, "1.90.0-test-host").try_exists().unwrap());
    assert!(!std::fs::read_to_string(log).unwrap().contains("uninstall"));
}

/// A working toolchain passes the check after its install, with the components and targets asked for.
#[cfg(unix)]
#[test]
fn a_working_toolchain_passes_the_check_after_its_install() {
    let f = Fixture::new();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    let out = install_toolchain(&f, &shims, &["1.90.0", "clippy", "x86_64-pc-windows-msvc"]);
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(0), "{err}");
    // ER-26: the job log shows which rustup and which compiler it got, so drift (a self-update, a new stable) is visible.
    assert!(err.contains("rustup 9.9.9 (test)") && err.contains("rustc 1.90.0"), "{err}");
    let log = std::fs::read_to_string(log).unwrap();
    assert!(
        log.contains("toolchain install 1.90.0 --profile minimal --component clippy --target x86_64-pc-windows-msvc --no-self-update"),
        "{log}"
    );
}

#[cfg(unix)]
#[test]
fn a_sparse_checkout_without_the_tool_is_told_how_to_add_it() {
    let f = Fixture::new();
    std::fs::remove_file(f.root().join("tools/paddock-dev/inputs.txt")).unwrap();
    let scratch = tempfile::tempdir().unwrap();
    let (code, _, err) = run_wrapper(&f, &scratch.path().join("home"), &[]);
    assert_eq!(code, 2);
    assert!(
        err.contains("tools/paddock-dev is not in this checkout") && err.contains("git sparse-checkout add tools"),
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn a_compiler_without_a_release_line_and_a_build_target_are_refused_aloud() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let odd = scratch.path().join("odd-rustc");
    write_tool(&odd, &StandIn::new(Path::new(""), "odd").stdout("not rustc"));
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", odd.display().to_string())]);
    assert_eq!(code, 2);
    assert!(err.contains("printed no release line"), "{err}");
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(
        &f,
        &home,
        &[("RUSTC", rustc), ("CARGO_BUILD_TARGET", "wasm32-unknown-unknown".to_string())],
    );
    assert_eq!(code, 2);
    assert!(err.contains("CARGO_BUILD_TARGET is set"), "{err}");
}

#[cfg(unix)]
#[test]
fn only_the_five_newest_cached_tools_are_kept() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    for i in 0..7 {
        write_tool(&home.join(format!("bin/old-{i}/paddock-dev-test-host")), &idle_tool());
        // Older directories get older times so the order is certain.
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400 - i * 100);
        std::fs::File::open(home.join(format!("bin/old-{i}")))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    let kept = std::fs::read_dir(home.join("bin")).unwrap().count();
    assert_eq!(kept, 5);
}

#[cfg(unix)]
#[test]
fn a_source_only_cache_keeps_the_five_newest_tools_and_leaves_bin_alone() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    for i in 0..7 {
        write_tool(&home.join(format!("bin-source/old-{i}/paddock-dev-test-host")), &idle_tool());
        // Older directories get older times so the order is certain; all are past the one-day window a tool is kept for.
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 86_400 + 1000 - i * 100);
        std::fs::File::open(home.join(format!("bin-source/old-{i}")))
            .unwrap()
            .set_modified(t)
            .unwrap();
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc), ("PADDOCK_DEV_DOWNLOAD", "0".to_string())]);
    assert_eq!(code, 0, "{err}");
    let kept = std::fs::read_dir(home.join("bin-source")).unwrap().count();
    assert_eq!(kept, 5);
    assert!(
        !home.join("bin").try_exists().unwrap(),
        "a run that never downloads writes only its own cache"
    );
}

#[cfg(unix)]
#[test]
fn a_trace_of_the_wrapper_never_prints_what_a_config_holds() {
    let f = Fixture::new();
    let token = "dummy-registry-token-0123456789";
    std::fs::write(
        f.cargo_home.path().join("config.toml"),
        format!("[registry]\ntoken = \"{token}\"\n"),
    )
    .unwrap();
    let env = f.env(&[]);
    let out = TestCommand::new("sh")
        .arg("-x")
        .arg(f.root().join("dev"))
        .arg("--wrapper-hash")
        .current_dir(f.root())
        .env_remove("RUSTC")
        .env_remove("CARGO_BUILD_RUSTC")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR")
        .envs(env.iter().cloned())
        .env("PADDOCK_DEV_HOME", f.cargo_home.path().join("dev-home"))
        .output()
        .unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    let everything = format!("{}{}", String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    assert!(
        everything.contains("config-file"),
        "the trace shows the steps, so the test looks at something: {everything}"
    );
    assert!(!everything.contains(token), "the token reached the trace");
    // ...and the token still counts: the Rust hash, which agrees with the wrapper, changes when it does.
    let before = f.both(&[]).0;
    std::fs::write(f.cargo_home.path().join("config.toml"), "[registry]\ntoken = \"another\"\n").unwrap();
    assert_ne!(f.both(&[]).0, before);
}

/// The local sccache's machine file names its shim in `[build] rustc-wrapper`, and every worktree of another pin rewrites it: that must
/// not change the tool's hash (each change made every worktree build the tool again: 190 s and 110 s in one landing). The wrapper and the
/// tool agree (`both`); another target or a flag in the same file still changes the hash.
#[cfg(unix)]
#[test]
fn a_config_that_only_names_the_compile_wrapper_does_not_change_the_hash_but_a_target_or_a_flag_does() {
    let f = Fixture::new();
    let config = f.cargo_home.path().join("config.toml");
    let none = f.both(&[]).0;
    let wrapper = |p: &str| format!("# Written by `./dev sccache env`\n[build]\nrustc-wrapper = \"{p}\"\n");
    std::fs::write(&config, wrapper("/h/tools/sccache/a/shim/sccache")).unwrap();
    assert_eq!(f.both(&[]).0, none, "a wrapper alone does not count");
    std::fs::write(&config, wrapper("/h/tools/sccache/b/shim/sccache")).unwrap();
    assert_eq!(f.both(&[]).0, none, "another wrapper path: the same hash");
    std::fs::write(&config, format!("{}target = \"wasm32-unknown-unknown\"\n", wrapper("/h/x"))).unwrap();
    let wasm = f.both(&[]).0;
    assert_ne!(wasm, none, "another target counts");
    std::fs::write(&config, format!("{}rustflags = [\"-Cx\"]\n", wrapper("/h/x"))).unwrap();
    assert_ne!(f.both(&[]).0, none, "a flag counts");
    assert_ne!(f.both(&[]).0, wasm);
}

#[cfg(unix)]
#[test]
fn on_a_ci_runner_the_tool_never_lives_on_the_kept_mount_and_an_explicit_home_still_wins() {
    // ADR 0111: no folder is shared between concurrent CI lanes. The tool and its build folder were on the runner's /sccache mount
    // (sccache's LRU evicted cargo's rlibs there, run 8373; another lane's build could replace the binary in use). They are in the
    // job's own home now, and the mount is not touched.
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let mount = scratch.path().join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    install_cargo(&f.cargo_home.path().join("shims"), true, |c| building(c, shim_cargo()));
    let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
    let run = |extra: &[(&str, &Path)]| {
        let mut cmd = TestCommand::new("sh");
        cmd.arg(f.root().join("dev"))
            .arg("hello")
            .current_dir(f.root())
            .path_first(&shims_dir)
            .env("HOME", scratch.path().join("home"))
            .env("CARGO_HOME", f.cargo_home.path())
            .env("RUSTC", &rustc)
            .env("GITHUB_ACTIONS", "true")
            .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
            .env("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:9/generic")
            // The variable of the wrapper before ADR 0111: it names a mount that exists and is writable, and is now ignored.
            .env("PADDOCK_CI_MOUNT", &mount);
        cmd.envs(extra.iter().map(|(k, v)| (*k, *v)));
        let out = cmd.output().unwrap();
        (out.status.code().unwrap(), String::from_utf8_lossy(&out.stdout).trim().to_string())
    };
    assert_eq!(run(&[]), (0, "built-by-shim".to_string()));
    let cached = scratch
        .path()
        .join("home/.paddock-dev/bin")
        .join(&hash)
        .join("paddock-dev-test-host");
    assert!(cached.try_exists().unwrap(), "the tool is in the job's own home: {cached:?}");
    assert_eq!(
        std::fs::read_dir(&mount).unwrap().count(),
        0,
        "nothing is written to the kept mount"
    );
    // An explicit home is used as given.
    let own = scratch.path().join("own");
    assert_eq!(run(&[("PADDOCK_DEV_HOME", own.as_path())]).0, 0);
    assert!(own.join("bin").join(&hash).try_exists().unwrap());
}

/// The programs `./dev --wrapper-hash` may start. The child's `PATH` holds only counting shims of these, so a program missing here
/// fails the run instead of going uncounted.
#[cfg(unix)]
const COUNTED: &[&str] = &[
    "git", "grep", "tr", "sed", "awk", "dirname", "ls", "uname", "sort", "cut", "env", "head", "cat",
];

/// Starts of one `./dev --wrapper-hash` (with `RUSTC` set and one config file), measured on macOS 2026-11-22 once the walk up the
/// folders and the parsing were done by the shell itself: 13. Before, 42 in the same test (eleven folder levels: a `dirname` per
/// level, and grep, sed, cut and tr per parsed line), at about 45 ms each on the Windows runner plus a fork per command substitution
/// (ER-20; run 8546, job 44099).
#[cfg(unix)]
const WRAPPER_HASH_STARTS: usize = 13;

#[cfg(unix)]
#[test]
fn a_wrapper_hash_costs_a_bounded_number_of_starts_whatever_the_folder_depth() {
    // ER-20: a command's count of process starts is a measured budget a test guards. The wrapper tests start `--wrapper-hash` many
    // times; on Windows each start costs about 45 ms and each `$(...)` a fork, so a start per folder level put one test over
    // nextest's 60 s (run 8546).
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc-real", "1.90.0", "aaaa", "test-host");
    let shims = scratch.path().join("shims");
    std::fs::create_dir_all(&shims).unwrap();
    let log = scratch.path().join("starts.log");
    // conformance: test-env — the counted programs are only looked up on it; no process starts here
    let path = paddock_dev::process_env::var("PATH").unwrap_or_default();
    let shim = |name: &str, real: &Path| {
        let body = format!("#!/bin/sh\necho {name} >> '{}'\nexec '{}' \"$@\"\n", log.display(), real.display());
        paddock_testkit::exe::write_program(shims.join(name), body).unwrap();
    };
    for name in COUNTED {
        let real = paddock_dev::pathfind::find_program(&path, name, false, &[]).unwrap_or_else(|| panic!("{name} is not on PATH"));
        shim(name, &real);
    }
    shim("rustc", Path::new(&rustc));
    let mut cmd = TestCommand::new("sh");
    cmd.arg(f.root().join("dev"))
        .arg("--wrapper-hash")
        .current_dir(f.root().join("tools/paddock-dev/src"))
        .env("PATH", &shims)
        .env("RUSTC", shims.join("rustc"))
        .env("CARGO_HOME", f.cargo_home.path())
        .env("PADDOCK_DEV_HOME", f.cargo_home.path().join("dev-home"))
        .env_remove("CARGO_BUILD_RUSTC")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR");
    let out = cmd.output().unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{err}");
    let starts: Vec<String> = std::fs::read_to_string(&log).unwrap().lines().map(str::to_string).collect();
    // Positive control: the probe sees the starts it must (the tree is read with git, the compiler is asked).
    assert!(
        starts.iter().any(|s| s == "git") && starts.iter().any(|s| s == "rustc"),
        "{starts:?}"
    );
    assert!(!starts.iter().any(|s| s == "dirname"), "no start per folder level: {starts:?}");
    assert!(
        starts.len() <= WRAPPER_HASH_STARTS,
        "{} starts, over the budget of {WRAPPER_HASH_STARTS}: {starts:?}",
        starts.len()
    );
}

#[cfg(unix)]
#[test]
fn a_cache_hit_costs_two_starts_the_probe_and_the_command() {
    // ER-20: a process count is a measured budget a test guards. The probe is `self hash` alone (no `--version` first), then the
    // command itself: two starts for a hit.
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let env = [("RUSTC", rustc.clone())];
    let (hash, _) = f.both(&env);
    let home = scratch.path().join("home");
    let log = scratch.path().join("starts.log");
    write_tool(
        &home.join("bin").join(&hash).join("paddock-dev-test-host"),
        &StandIn::new(Path::new(""), "cached")
            .answers(
                Actions::new()
                    .stdout_with("cached ran {args}")
                    .appends_with(&log.display().to_string(), "{args}\n"),
            )
            .when_args(
                &["self"],
                Actions::new()
                    .stdout(&format!("embedded {hash}"))
                    .appends_with(&log.display().to_string(), "{args}\n"),
            ),
    );
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim()), (0, "cached ran hello"), "{err}");
    let starts: Vec<String> = std::fs::read_to_string(&log).unwrap().lines().map(str::to_string).collect();
    assert_eq!(starts, ["self hash", "hello"], "one probe start and one command start");
}

#[cfg(unix)]
#[test]
fn a_restored_binary_that_is_not_for_this_hash_is_rebuilt_and_one_for_it_is_used() {
    // The dev-tool cache restores a binary under the key of this hash; it may hold other bytes (a flipped byte, a tool of another
    // hash under a stale key). The wrapper runs it only when it runs and says it was built for this hash (ER-33).
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let env = [("RUSTC", rustc.clone())];
    let (hash, _) = f.both(&env);
    let home = scratch.path().join("home");
    let cached = home.join("bin").join(&hash).join("paddock-dev-test-host");
    // 1. runs, but was built for another hash.
    cached_tool_for(&cached, "0000000000000000000000000000000000000000");
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("is not for hash"), "{err}");
    // 2. a byte flipped in a good copy: it no longer runs.
    std::fs::remove_dir_all(f.cargo_home.path().join("target")).unwrap();
    let mut bytes = std::fs::read(&cached).unwrap();
    // The first byte (the file's magic): a flip inside the program's data may leave a copy that still runs, which `self hash` covers.
    bytes[0] ^= 0xff;
    std::fs::write(&cached, &bytes).unwrap();
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim()), (0, "built-by-shim"), "{err}");
    assert!(err.contains("rebuilding"), "{err}");
    // 3. positive control: a copy for this hash is run as it is, with no build.
    cached_tool_for(&cached, &hash);
    let (code, out, err) = run_wrapper(&f, &home, &env);
    assert_eq!((code, out.trim()), (0, "cached ran hello"), "{err}");
}

/// A stand-in `cargo` that writes its binary, announces itself with a file of its own in `$BARRIER`, and returns only once the test
/// has created `$BARRIER/go`: the test decides when the builds overlap, no sleep does.
#[cfg(unix)]
fn barrier_cargo() -> Actions {
    shim_cargo()
        .appends_with("{env:BARRIER}.dirs", &format!("{BUILD_FOLDER}\n"))
        .writes_with("{env:BARRIER}/built-{env:PADDOCK_DEV_HASH}-{pid}", "")
        .waits_for_file("{env:BARRIER}/go")
}

/// Starts one wrapper per compiler against one kept mount; returns once `expected` builds are inside `cargo`, then lets them all go.
#[cfg(unix)]
fn run_overlapping(rustcs: &[&str], expected: usize, shared_target: bool) -> (tempfile::TempDir, Vec<std::process::Output>, Fixture) {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let mount = scratch.path().join("mount");
    let barrier = scratch.path().join("barrier");
    std::fs::create_dir_all(&mount).unwrap();
    std::fs::create_dir_all(&barrier).unwrap();
    install_cargo(&f.cargo_home.path().join("shims"), true, |c| building(c, barrier_cargo()));
    let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
    let mut children: Vec<_> = rustcs
        .iter()
        .enumerate()
        .map(|(i, rustc)| {
            // The child outlives this closure: its private folder is the test's, removed with `scratch`.
            let mut cmd = TestCommand::new_in("sh", &scratch.path().join(format!("child-{i}")));
            cmd.arg(f.root().join("dev"))
                .arg("hello")
                .current_dir(f.root())
                .path_first(&shims_dir)
                .env("HOME", scratch.path().join("home"))
                .env("CARGO_HOME", f.cargo_home.path())
                .env("RUSTC", rustc)
                .env("GITHUB_ACTIONS", "true")
                .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
                .env("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:9/generic")
                .env("PADDOCK_DEV_HOME", mount.join("paddock-dev"))
                .env("BARRIER", &barrier);
            // A host runner's fixed build folder (`dev ci isolation` sets PADDOCK_DEV_TARGET_DIR for every job).
            if shared_target {
                cmd.env("PADDOCK_DEV_TARGET_DIR", scratch.path().join("shared-target"));
            }
            cmd.output_child()
        })
        .collect();
    // A wrapper that ends before its build is inside `cargo` can never reach the barrier: stop waiting at once and show what it
    // said (run 8327 waited out the test's timeout with nothing to show: a stand-in cargo had failed its install and exited 70).
    let mut ended_early = false;
    let overlapped = paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || {
        ended_early = children.iter_mut().any(|c| matches!(c.try_wait(), Ok(Some(_))));
        ended_early || std::fs::read_dir(&barrier).unwrap().count() >= expected
    });
    std::fs::write(barrier.join("go"), "").unwrap();
    let outs: Vec<std::process::Output> = children.into_iter().map(|c| c.wait_with_output().unwrap()).collect();
    let said = || {
        outs.iter()
            .map(|o| format!("exit {:?}: {}", o.status.code(), String::from_utf8_lossy(&o.stderr)))
            .collect::<Vec<_>>()
            .join("\n---\n")
    };
    assert!(!ended_early, "a wrapper ended before the builds overlapped:\n{}", said());
    assert!(overlapped, "the builds never overlapped in 60 s:\n{}", said());
    (scratch, outs, f)
}

#[cfg(unix)]
fn rustcs(dir: &Path) -> (String, String) {
    (
        fake_rustc(dir, "rustc-a", "1.90.0", "aaaa", "test-host"),
        fake_rustc(dir, "rustc-b", "1.91.0", "bbbb", "test-host"),
    )
}

#[cfg(unix)]
fn assert_cached(mount: &Path, hash: &str) {
    let bin = mount.join("paddock-dev/bin").join(hash);
    #[expect(clippy::disallowed_methods, reason = "the cached binary under test; the test waits for it")]
    let out = Command::new(bin.join("paddock-dev-test-host"))
        .args(["self", "hash"])
        .output()
        .unwrap();
    assert_eq!(
        String::from_utf8_lossy(&out.stdout).trim(),
        format!("embedded {hash}"),
        "the binary cached under {hash} was built for another hash"
    );
    let names: Vec<_> = std::fs::read_dir(&bin)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    assert_eq!(names, ["paddock-dev-test-host"], "no temporary copy is left behind");
}

#[cfg(unix)]
#[test]
fn two_wrappers_with_different_hashes_on_one_kept_mount_each_cache_their_own_binary() {
    let probe = Fixture::new();
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = rustcs(tmp.path());
    let (hash_a, _) = probe.both(&[("RUSTC", a.clone())]);
    let (hash_b, _) = probe.both(&[("RUSTC", b.clone())]);
    assert_ne!(hash_a, hash_b);
    // Both builds are inside cargo at once, so a shared build folder would hold the later binary when the earlier one is copied.
    let (scratch, outs, _f) = run_overlapping(&[&a, &b], 2, false);
    for o in &outs {
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    }
    for hash in [&hash_a, &hash_b] {
        assert_cached(&scratch.path().join("mount"), hash);
    }
}

/// One build of a hash per host (user, 2026-11-26): two jobs on one host that need the same new hash built it at once (on 48 h of
/// runs, 38 such pairs, about 144 runner-min). The second wrapper waits for the first one's build lock, says so, and then runs the binary
/// the first one published: one build. Control: the first wrapper is held inside `cargo` until the second one is waiting, so a wrapper
/// without the lock would be inside `cargo` too (two builds) before either can publish.
#[cfg(unix)]
#[test]
fn two_wrappers_with_the_same_hash_on_one_kept_mount_build_it_once_and_both_run_it() {
    two_wrappers(true);
}

/// Two tools of one compiler share a build folder. Cargo made the second build wait without a word, so its log said "built in 895 s" and nothing
/// of the waiting (run 12774).
#[cfg(unix)]
#[test]
fn a_build_that_waits_for_another_ones_folder_says_so() {
    two_wrappers(false);
}

#[cfg(unix)]
fn two_wrappers(one_hash: bool) {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let (a, _) = rustcs(scratch.path());
    let (hash, _) = f.both(&[("RUSTC", a.clone())]);
    let mount = scratch.path().join("mount");
    let barrier = scratch.path().join("barrier");
    std::fs::create_dir_all(&mount).unwrap();
    std::fs::create_dir_all(&barrier).unwrap();
    install_cargo(&f.cargo_home.path().join("shims"), true, |c| building(c, barrier_cargo()));
    let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
    let said_b = scratch.path().join("b.err");
    let start = |i: usize, err: Option<&Path>| {
        let mut cmd = TestCommand::new_in("sh", &scratch.path().join(format!("child-{i}")));
        match err {
            Some(e) => cmd.args(["-c", "exec sh \"$0\" hello 2>\"$1\""]).arg(f.root().join("dev")).arg(e),
            None => cmd.arg(f.root().join("dev")).arg("hello"),
        };
        cmd.current_dir(f.root())
            .path_first(&shims_dir)
            .env("HOME", scratch.path().join("home"))
            .env("CARGO_HOME", f.cargo_home.path())
            .env("RUSTC", &a)
            .env("GITHUB_ACTIONS", "true")
            .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
            .env("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:9/generic")
            .env("PADDOCK_DEV_HOME", mount.join("paddock-dev"))
            .env(
                "PADDOCK_DEV_TARGET_DIR",
                scratch.path().join(if one_hash { format!("target-{i}") } else { "target".into() }),
            )
            .env("BARRIER", &barrier);
        if !one_hash && i == 1 {
            cmd.env("RUSTFLAGS", "--cfg other");
        }
        cmd.output_child()
    };
    let builds = || {
        std::fs::read_dir(&barrier)
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().starts_with("built-"))
            .count()
    };
    let first = start(0, None);
    assert!(
        paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || builds() >= 1),
        "the first build never started"
    );
    let second = start(1, Some(&said_b));
    let waiting = || std::fs::read_to_string(&said_b).unwrap_or_default().contains("waiting for it");
    // The second wrapper either waits for the lock (it says so) or, without one, builds too.
    let settled = paddock_testkit::poll_until_within(paddock_testkit::HANG_GUARD, || waiting() || builds() >= 2);
    let beside = builds();
    std::fs::write(barrier.join("go"), "").unwrap();
    let outs = [first.wait_with_output().unwrap(), second.wait_with_output().unwrap()];
    let said = std::fs::read_to_string(&said_b).unwrap_or_default();
    assert!(settled, "the second wrapper neither waited nor built in 60 s: {said}");
    for o in &outs {
        assert_eq!(o.status.code(), Some(0), "{}{said}", String::from_utf8_lossy(&o.stderr));
        assert_eq!(String::from_utf8_lossy(&o.stdout).trim(), "built-by-shim");
    }
    assert_eq!(beside, 1, "one build at a time; the second wrapper said: {said}");
    assert_eq!(
        builds(),
        if one_hash { 1 } else { 2 },
        "one build of a hash on this host; the second wrapper said: {said}"
    );
    assert!(waiting(), "the second wrapper says it waits for the first one's build: {said}");
    assert_cached(&mount, &hash);
}

#[cfg(unix)]
#[test]
fn a_cache_hit_counts_as_use_and_an_orphaned_legacy_build_folder_goes() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let hours = |h: u64| std::time::SystemTime::now() - std::time::Duration::from_secs(h * 3600);
    let set = |p: &Path, t| std::fs::File::open(p).unwrap().set_modified(t).unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    // The tool of this hash, published long ago and used just now: a hit must refresh it.
    write_tool(
        &home.join("bin").join(&hash).join("paddock-dev-test-host"),
        &StandIn::new(Path::new(""), "tool")
            .when_args(&["--version"], Actions::new().stdout("0"))
            .when_args(&["hello"], Actions::new()),
    );
    set(&home.join("bin").join(&hash), hours(72));
    // Five newer tools push it past the keep count; build folders: one orphaned and old, one orphaned and fresh, one with a tool.
    for i in 0..5 {
        write_tool(&home.join(format!("bin/newer-{i}/paddock-dev-test-host")), &idle_tool());
        set(&home.join(format!("bin/newer-{i}")), hours(48));
    }
    let kept_target = format!("target-{hash}");
    for (name, age) in [("target-orphan-old", 72), ("target-orphan-new", 0), (kept_target.as_str(), 72)] {
        std::fs::create_dir_all(home.join(name)).unwrap();
        set(&home.join(name), hours(age));
    }
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc.clone())]);
    assert_eq!(code, 0, "{err}");
    assert!(
        home.join("bin").join(&hash).try_exists().unwrap(),
        "a hit refreshed it, so it is not the oldest"
    );
    // A second run that misses (another compiler) prunes with the hit's refreshed time in place.
    let other = fake_rustc(scratch.path(), "rustc2", "1.91.0", "bbbb", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", other)]);
    assert_eq!(code, 0, "{err}");
    assert!(
        home.join("bin").join(&hash).try_exists().unwrap(),
        "the tool in use is kept over older ones"
    );
    assert!(
        !home.join("target-orphan-old").try_exists().unwrap(),
        "an old build folder with no tool is removed"
    );
    assert!(
        home.join("target-orphan-new").try_exists().unwrap(),
        "a fresh one may be a build in progress"
    );
    assert!(
        home.join(&kept_target).try_exists().unwrap(),
        "a legacy build folder whose tool was published is the tool's"
    );
}

#[cfg(unix)]
trait SpawnPiped {
    fn output_child(&mut self) -> paddock_testkit::TestChild;
}

#[cfg(unix)]
impl SpawnPiped for TestCommand {
    fn output_child(&mut self) -> paddock_testkit::TestChild {
        use std::process::Stdio;
        self.stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().unwrap()
    }
}

#[cfg(unix)]
#[test]
fn a_failed_build_names_the_hash_and_the_next_step_in_an_annotation() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    install_cargo(&f.cargo_home.path().join("shims"), true, |c| c.stderr("boom").exit(101));
    let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
    let out = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .current_dir(f.root())
        .path_first(&shims_dir)
        .env("PADDOCK_DEV_HOME", scratch.path().join("home"))
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTC", rustc)
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("::error::./dev could not build paddock-dev") && err.contains("cargo build --release --locked"),
        "{err}"
    );
}

#[cfg(unix)]
#[test]
fn a_ci_run_without_a_kept_mount_says_so() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    install_cargo(&f.cargo_home.path().join("shims"), true, |c| building(c, shim_cargo()));
    let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
    let out = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .current_dir(f.root())
        .path_first(&shims_dir)
        .env("HOME", scratch.path().join("home"))
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTC", rustc)
        .env("GITHUB_ACTIONS", "true")
        .env(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1)
        .env("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:9/generic")
        .env("PADDOCK_CI_MOUNT", scratch.path().join("missing"))
        .env_remove("PADDOCK_DEV_HOME")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert!(err.contains("::notice::./dev builds paddock-dev in this job"), "{err}");
}

#[cfg(unix)]
#[test]
fn a_cached_tool_touched_in_the_last_minutes_is_never_pruned() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    for i in 0..7 {
        write_tool(&home.join(format!("bin/recent-{i}/paddock-dev-test-host")), &idle_tool());
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        std::fs::read_dir(home.join("bin")).unwrap().count(),
        8,
        "a job on the same mount may be about to run them"
    );
}

#[cfg(unix)]
#[test]
fn print_binary_names_the_cached_tool_without_running_it() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    let (code, out, err) = {
        let mut cmd = TestCommand::new("sh");
        install_cargo(&f.cargo_home.path().join("shims"), true, |c| building(c, shim_cargo()));
        let shims_dir = f.cargo_home.path().join("shims").to_path_buf();
        cmd.arg(f.root().join("dev"))
            .arg("--print-binary")
            .current_dir(f.root())
            .path_first(&shims_dir)
            .env("PADDOCK_DEV_HOME", &home)
            .env("PADDOCK_DEV_TARGET_DIR", f.cargo_home.path().join("target"))
            .env("CARGO_HOME", f.cargo_home.path())
            .env("RUSTC", rustc);
        let o = cmd.output().unwrap();
        (
            o.status.code().unwrap(),
            String::from_utf8_lossy(&o.stdout).trim().to_string(),
            String::from_utf8_lossy(&o.stderr).into_owned(),
        )
    };
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        out,
        home.join("bin").join(&hash).join("paddock-dev-test-host").display().to_string()
    );
    assert!(Path::new(&out).try_exists().unwrap(), "built and cached, not run");
}

#[cfg(unix)]
#[test]
fn a_tool_used_two_hours_ago_is_kept_beyond_the_five_newest() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let old = std::time::SystemTime::now() - std::time::Duration::from_secs(2 * 3600);
    for i in 0..7 {
        write_tool(&home.join(format!("bin/used-{i}/paddock-dev-test-host")), &idle_tool());
        std::fs::File::open(home.join(format!("bin/used-{i}")))
            .unwrap()
            .set_modified(old)
            .unwrap();
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(
        std::fs::read_dir(home.join("bin")).unwrap().count(),
        8,
        "a job that started two hours ago still needs its tool"
    );
}

#[cfg(unix)]
#[test]
fn print_binary_refuses_a_build_with_uncommitted_inputs() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    std::fs::write(f.root().join("tools/paddock-dev/src/new_module.rs"), "// new\n").unwrap();
    let out = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .arg("--print-binary")
        .current_dir(f.root())
        .env("PADDOCK_DEV_HOME", scratch.path().join("home"))
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTC", rustc)
        .output()
        .unwrap();
    assert_eq!(out.status.code(), Some(3), "{}", String::from_utf8_lossy(&out.stderr));
    assert!(out.stdout.is_empty(), "no path to pin");
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("uncommitted"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

#[cfg(unix)]
#[test]
fn builds_of_two_compilers_on_one_explicit_build_folder_get_a_folder_each() {
    let probe = Fixture::new();
    let tmp = tempfile::tempdir().unwrap();
    let (a, b) = rustcs(tmp.path());
    let (hash_a, _) = probe.both(&[("RUSTC", a.clone())]);
    let (hash_b, _) = probe.both(&[("RUSTC", b.clone())]);
    // Run 8027: two jobs of one host built in the fixed folder at once and broke each other's compiler outputs. Both builds are
    // inside cargo at once; a shared folder would hold the later binary when the earlier one is copied, and cargo would be told
    // the same CARGO_TARGET_DIR twice.
    let (scratch, outs, _f) = run_overlapping(&[&a, &b], 2, true);
    for o in &outs {
        assert_eq!(o.status.code(), Some(0), "{}", String::from_utf8_lossy(&o.stderr));
    }
    for hash in [&hash_a, &hash_b] {
        assert_cached(&scratch.path().join("mount"), hash);
    }
    let dirs = std::fs::read_to_string(scratch.path().join("barrier.dirs")).unwrap();
    let set: std::collections::HashSet<&str> = dirs.lines().collect();
    assert_eq!(set.len(), 2, "each build is given a folder of its own: {dirs}");
    // One folder per compiler, kept for the next build (warm), named by the compiler.
    let mut left: Vec<String> = std::fs::read_dir(scratch.path().join("shared-target"))
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().to_string())
        .collect();
    left.sort();
    assert_eq!(left, ["rustc-aaaa", "rustc-bbbb"], "{left:?}");
}

/// A compiler whose commit follows the number of cargo runs so far (capped), as a toolchain updated by rustup mid-build does.
#[cfg(unix)]
fn updating_rustc(dir: &Path, cap: u32) -> String {
    let state = dir.join("state");
    std::fs::create_dir_all(&state).unwrap();
    let n = format!("{{lines:{}|{cap}}}", state.join("cargo-runs").display());
    let p = dir.join("rustc-updating");
    StandIn::new(dir, "rustc-updating")
        .answers(
            Actions::new()
                .stdout_with(&format!("rustc 1.9{n}.0"))
                .stdout("binary: rustc")
                .stdout_with(&format!("commit-hash: c{n}"))
                .stdout("commit-date: d")
                .stdout("host: test-host")
                .stdout_with(&format!("release: 1.9{n}.0"))
                .stdout("LLVM version: 1"),
        )
        .write_single_file(&p)
        .unwrap();
    p.display().to_string()
}

#[cfg(unix)]
fn run_with_updating_compiler(cap: u32) -> (i32, String, String, tempfile::TempDir) {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = updating_rustc(scratch.path(), cap);
    let state = scratch.path().join("state");
    let pre = Actions::new().appends(&state.join("cargo-runs"), "run\n");
    let cargo = cargo_builds(BUILD_FOLDER, pre, &built_tool("built-by-shim", "{env:PADDOCK_DEV_HASH}"));
    let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join("home"), &[("RUSTC", rustc)], |c| building(c, cargo));
    (code, out, err, scratch)
}

#[cfg(unix)]
#[test]
fn a_compiler_that_changes_during_the_build_starts_the_wrapper_over_once() {
    let (code, out, err, scratch) = run_with_updating_compiler(1);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "built-by-shim");
    assert!(
        err.contains("::warning::./dev: the Rust compiler changed while paddock-dev was building"),
        "{err}"
    );
    assert!(err.contains("starting over once"), "{err}");
    // Only the tool built by the compiler that is installed now is published; the build folder of the first try is gone.
    let bins: Vec<_> = std::fs::read_dir(scratch.path().join("home/bin")).unwrap().flatten().collect();
    assert_eq!(bins.len(), 1, "{bins:?}");
}

#[cfg(unix)]
#[test]
fn a_compiler_that_changes_again_during_the_second_build_is_a_clear_error() {
    let (code, _, err, scratch) = run_with_updating_compiler(9);
    assert_eq!(code, 1, "{err}");
    assert!(err.contains("::error::./dev: the Rust compiler changed again"), "{err}");
    assert!(err.contains("rustup show"), "{err}");
    assert!(
        !scratch.path().join("home/bin").try_exists().unwrap(),
        "nothing is published from a build the compiler changed under"
    );
}

#[cfg(unix)]
#[test]
fn an_uncommitted_input_builds_in_a_folder_of_its_own_compiler() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let a = fake_rustc(scratch.path(), "rustc-a", "1.90.0", "aaaa1111bbbb2222", "test-host");
    let b = fake_rustc(scratch.path(), "rustc-b", "1.91.0", "cccc3333dddd4444", "test-host");
    std::fs::write(f.root().join("tools/paddock-dev/src/new.rs"), "// uncommitted\n").unwrap();
    for rustc in [&a, &b] {
        let (code, _, err) = run_wrapper(&f, &scratch.path().join("home"), &[("RUSTC", rustc.clone())]);
        assert_eq!(code, 0, "{err}");
    }
    let target = f.cargo_home.path().join("target");
    assert!(
        target.join("rustc-aaaa1111bbbb/release/paddock-dev").try_exists().unwrap(),
        "{:?}",
        std::fs::read_dir(&target).map(|r| r.flatten().count())
    );
    assert!(target.join("rustc-cccc3333dddd/release/paddock-dev").try_exists().unwrap());
}

/// The steps of a `cargo` that builds a tool printing `what` (a template the tool fills when it runs), after running `pre`.
#[cfg(unix)]
fn cargo_building(pre: Actions, what: &str) -> Actions {
    cargo_builds(BUILD_FOLDER, pre, &built_tool(what, "{env:PADDOCK_DEV_HASH}"))
}

#[cfg(unix)]
#[test]
fn the_restart_marker_is_not_passed_on_to_the_tool_so_a_nested_dev_can_restart() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = updating_rustc(scratch.path(), 1);
    let state = scratch.path().join("state");
    let cargo = cargo_building(
        Actions::new().appends(&state.join("cargo-runs"), "run\n"),
        "restarted={{env:PADDOCK_DEV_RESTARTED|unset}}",
    );
    let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join("home"), &[("RUSTC", rustc)], |c| building(c, cargo));
    assert_eq!(code, 0, "{err}");
    assert!(err.contains("starting over once"), "the run did restart: {err}");
    assert_eq!(out.trim(), "restarted=unset");
}

#[cfg(unix)]
#[test]
fn a_changed_input_builds_warm_in_the_folder_of_the_same_compiler() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa1111bbbb2222", "test-host");
    let home = scratch.path().join("home");
    let first = cargo_building(Actions::new().writes_with(&format!("{BUILD_FOLDER}/warm-marker"), ""), "first");
    let (code, _, err) = run_wrapper_with_cargo(&f, &home, &[("RUSTC", rustc.clone())], |c| building(c, first));
    assert_eq!(code, 0, "{err}");
    // A new commit under an input path: a new hash, the same compiler, so the same folder with what the first build left in it.
    std::fs::write(f.root().join("tools/paddock-dev/src/main.rs"), "fn main() { /* changed */ }\n").unwrap();
    git(f.root(), &["commit", "-q", "-am", "chore: change an input"]);
    let second = cargo_building(Actions::new(), "second");
    let (code, out, err) = run_wrapper_with_cargo(&f, &home, &[("RUSTC", rustc)], |c| {
        building(c, second).when(
            &Case::new().file_missing_with(&format!("{BUILD_FOLDER}/warm-marker")),
            Actions::new().stderr("cold").exit(101),
        )
    });
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "second");
}

#[cfg(unix)]
#[test]
fn a_binary_replaced_by_another_build_before_the_copy_is_built_again() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let tries = scratch.path().join("tries");
    // The first run of cargo leaves a tool for another hash (a build of another input in the same folder got there first).
    // Another input's build in the same folder got there first: the first run's tool names a hash that is not this one's.
    let build = |hash: &str| {
        cargo_builds(
            BUILD_FOLDER,
            Actions::new().appends(&tries, "t\n"),
            &built_tool("built-by-shim", hash),
        )
    };
    let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join("home"), &[("RUSTC", rustc)], |c| {
        building(c, build("{env:PADDOCK_DEV_HASH}")).when(&build_call().file_missing(&tries), build("somebody-elses"))
    });
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "built-by-shim");
    assert!(err.contains("try 2"), "{err}");
}

#[cfg(unix)]
#[test]
fn build_folders_of_old_compilers_go_after_a_week_and_the_one_in_use_never() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let target = f.cargo_home.path().join("target");
    let days = |d: u64| std::time::SystemTime::now() - std::time::Duration::from_secs(d * 86400);
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    for (name, age) in [("rustc-old", 30), ("rustc-recent", 2), ("rustc-aaaa", 30)] {
        std::fs::create_dir_all(target.join(name)).unwrap();
        std::fs::File::open(target.join(name)).unwrap().set_modified(days(age)).unwrap();
    }
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert!(
        !target.join("rustc-old").try_exists().unwrap(),
        "another compiler's folder, a month unused"
    );
    assert!(target.join("rustc-recent").try_exists().unwrap());
    assert!(
        target.join("rustc-aaaa").try_exists().unwrap(),
        "the compiler in use keeps its folder whatever its age"
    );
}

/// The start time of a running process as the wrapper records it: through the same builder, so `ps` prints it in the same locale
/// (the machine's `LANG` writes `Fri 13 Nov`, a clean environment `Fri Nov 13`).
#[cfg(unix)]
fn stamp_of(pid: u32) -> String {
    let out = TestCommand::new("ps")
        .args(["-o", "lstart=", "-p", &pid.to_string()])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
}

#[cfg(unix)]
fn install_lock(f: &Fixture, owner_pid: u32, stamp: &str) -> PathBuf {
    let lock = f.cargo_home.path().join("rustup/.paddock-install-1.90.0.lock");
    std::fs::create_dir_all(&lock).unwrap();
    std::fs::write(lock.join("owner"), format!("{owner_pid}\n{stamp}\n")).unwrap();
    lock
}

/// The folder of the pinned toolchain in the fixture's own `RUSTUP_HOME`.
#[cfg(unix)]
fn toolchain_folder(f: &Fixture, name: &str) -> PathBuf {
    f.cargo_home.path().join("rustup/toolchains").join(name)
}

/// What rustup writes last.
#[cfg(unix)]
const LAST_FILE: &str = "lib/rustlib/multirust-channel-manifest.toml";

/// `./dev <args>` in the fixture, with its own `RUSTUP_HOME`: the exit code and what it said.
#[cfg(unix)]
fn dev_says(f: &Fixture, shims: &Path, args: &[&str]) -> (Option<i32>, String) {
    let (code, _, err) = dev_answers(f, shims, args, None);
    (code, err)
}

/// [`dev_says`] with its standard output between the two, and a toolchain that the environment names.
#[cfg(unix)]
fn dev_answers(f: &Fixture, shims: &Path, args: &[&str], toolchain: Option<&str>) -> (Option<i32>, String, String) {
    let mut cmd = TestCommand::new("sh");
    cmd.arg(f.root().join("dev"))
        .args(args)
        .current_dir(f.root())
        .path_first(shims)
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .env_remove("RUSTC")
        .env_remove("CARGO_BUILD_RUSTC")
        .env_remove("CARGO_TARGET_DIR")
        .env_remove("CARGO_BUILD_TARGET_DIR");
    if let Some(t) = toolchain {
        cmd.env("RUSTUP_TOOLCHAIN", t);
    }
    let out = cmd.output().unwrap();
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

/// An unfinished toolchain in the real home, with a compiler that runs.
#[cfg(unix)]
fn half(f: &Fixture, name: &str) -> PathBuf {
    let folder = toolchain_folder(f, name);
    std::fs::create_dir_all(folder.join("lib/rustlib")).unwrap();
    std::fs::create_dir_all(folder.join("bin")).unwrap();
    std::fs::write(folder.join("bin/rustc"), "").unwrap();
    folder
}

/// Our own home for a new toolchain, beside the others.
#[cfg(unix)]
fn beside(f: &Fixture) -> PathBuf {
    f.cargo_home.path().join("rustup/.paddock-new-1.90.0")
}

#[cfg(unix)]
const BOTH_WAYS: [&[&str]; 2] = [&["--ensure-toolchain"], &["--install-toolchain", "1.90.0"]];

/// A new toolchain is made in a home of its own and comes to its place in one step. So an install that ends in the middle leaves nothing in the
/// real home, and the next one works.
#[cfg(unix)]
#[test]
fn a_toolchain_comes_to_its_place_only_when_it_is_finished() {
    for args in BOTH_WAYS {
        let f = Fixture::new();
        let folder = toolchain_folder(&f, "1.90.0-test-host");
        for (how, says) in [
            (Rustup::Killed, "(exit 137"),
            (Rustup::Fails, "(exit 1"),
            (Rustup::Short, "was never finished"),
        ] {
            let (shims, _) = rustup_without_toolchain(&f, how);
            let (code, err) = dev_says(&f, &shims, args);
            assert_ne!(code, Some(0), "{args:?}: {err}");
            assert!(err.contains(says) && err.contains("was changed"), "{args:?}: {err}");
            assert!(
                !folder.try_exists().unwrap() && !beside(&f).try_exists().unwrap(),
                "{args:?}: {err}"
            );
        }
        // ./dev itself was ended too: the rest of its install lies in our own home.
        std::fs::create_dir_all(beside(&f).join("toolchains/1.90.0-test-host/lib/rustlib")).unwrap();
        let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
        let (code, err) = dev_says(&f, &shims, args);
        assert_eq!(code, Some(0), "{args:?}: {err}");
        assert!(folder.join(LAST_FILE).try_exists().unwrap(), "{args:?}: not in its place: {err}");
        assert!(!beside(&f).try_exists().unwrap(), "{args:?}: our own home is still there: {err}");
        let calls = std::fs::read_to_string(&log).unwrap();
        let made: Vec<_> = calls.lines().filter(|l| l.contains("toolchain install")).collect();
        assert!(
            made.last().unwrap().ends_with(&format!("home={}]", beside(&f).display())),
            "made in our own home: {calls}"
        );
        // The second time there is nothing to do.
        assert_eq!(dev_says(&f, &shims, &["--ensure-toolchain"]), (Some(0), String::new()));
    }
}

/// Somebody else's rustup asks nobody and may be quicker. A finished one of theirs is used, one that is not is left alone.
#[cfg(unix)]
#[test]
fn a_place_that_is_taken_meanwhile_is_left_as_it_is() {
    for args in BOTH_WAYS {
        for theirs in [Theirs::Finished, Theirs::Unfinished, Theirs::Empty] {
            let f = Fixture::new();
            let (shims, log) = rustup_without_toolchain(&f, Rustup::Beside(theirs));
            let (code, err) = dev_says(&f, &shims, args);
            let there = toolchain_folder(&f, "1.90.0-test-host").join(LAST_FILE).try_exists().unwrap();
            if theirs != Theirs::Finished {
                // The one that was just made is used from our own home. It isn't downloaded a second time.
                assert_eq!(code, Some(0), "{args:?}: {err}");
                assert!(!there, "{args:?}: ours went over theirs");
                assert!(
                    own(&f).join(LAST_FILE).try_exists().unwrap() && !beside(&f).try_exists().unwrap(),
                    "{err}"
                );
                assert_eq!(err.matches(WARNED).count(), 1, "{err}");
                let calls = std::fs::read_to_string(&log).unwrap();
                assert_eq!(calls.matches("toolchain install").count(), 1, "{calls}");
            } else {
                assert_eq!((code, there), (Some(0), true), "{args:?}: {err}");
                assert!(err.contains("somebody else installed"), "{err}");
                assert!(!beside(&f).try_exists().unwrap());
            }
        }
    }
}

/// Rustup removes the whole folder when an install fails that began while there was none, ours in it included. The next run installs it again.
#[cfg(unix)]
#[test]
fn a_toolchain_that_somebody_elses_failed_install_took_away_is_installed_again() {
    let f = Fixture::new();
    let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
    let folder = toolchain_folder(&f, "1.90.0-test-host");
    for _ in 0..2 {
        let (code, err) = dev_says(&f, &shims, &["--ensure-toolchain"]);
        assert_eq!(code, Some(0), "{err}");
        assert!(err.contains("there is no 1.90.0 in"), "it says why: {err}");
        assert!(folder.join(LAST_FILE).try_exists().unwrap(), "{err}");
        std::fs::remove_dir_all(&folder).unwrap();
    }
}

/// A finished toolchain that cannot be moved stays in our own home. The next run only checks and moves it, without the network. One that does
/// not work, or lacks a part that is asked for now, is made again. A link with that name is not ours.
#[cfg(unix)]
#[test]
fn what_lies_in_our_own_home_is_used_or_cleared() {
    let f = Fixture::new();
    let folder = toolchain_folder(&f, "1.90.0-test-host");
    let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
    let perl = crate::dev_toolchain_lock::find_tool("perl").unwrap();
    let held = format!(
        "#!/bin/sh\ncase \"$*\" in *'rename('*) printf 'Permission denied'; exit 3 ;; esac\nexec '{}' \"$@\"\n",
        perl.display()
    );
    paddock_testkit::exe::write_program(shims.join("perl"), &held).unwrap();
    let (code, err) = dev_says(&f, &shims, &["--ensure-toolchain"]);
    assert_eq!(code, Some(2), "{err}");
    assert!(
        err.contains("could not be moved") && err.contains("(Permission denied)") && err.contains("end what uses that folder"),
        "{err}"
    );
    let waits = beside(&f).join("toolchains/1.90.0-test-host");
    assert!(
        waits.join(LAST_FILE).try_exists().unwrap() && !folder.try_exists().unwrap(),
        "{err}"
    );
    std::fs::write(waits.join("this one"), "").unwrap();

    // Now nothing holds it, and there is no network.
    std::fs::remove_file(shims.join("perl")).unwrap();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Fails);
    std::fs::remove_file(&log).unwrap();
    let (code, err) = dev_says(&f, &shims, &["--ensure-toolchain"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(
        folder.join("this one").try_exists().unwrap() && !beside(&f).try_exists().unwrap(),
        "{err}"
    );
    let calls = std::fs::read_to_string(&log).unwrap();
    assert!(!calls.contains("toolchain install"), "{calls}");

    // One that waits and isn't good for this.
    let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
    for (what, wrong, asked) in [
        ("without a compiler", "bin/rustc", &["1.90.0"][..]),
        ("without its last file", LAST_FILE, &["1.90.0"]),
        ("without a part", "", &["1.90.0", "rust-src"]),
        ("without a target", "", &["1.90.0", "clippy", "other-host"]),
    ] {
        std::fs::create_dir_all(beside(&f).join("toolchains")).unwrap();
        std::fs::rename(&folder, &waits).unwrap();
        std::fs::write(waits.join("this one"), "").unwrap();
        if !wrong.is_empty() {
            std::fs::remove_file(waits.join(wrong)).unwrap();
        }
        let (code, err) = dev_says(&f, &shims, &[&["--install-toolchain"], asked].concat());
        assert_eq!(code, Some(0), "{what}: {err}");
        assert!(folder.join(LAST_FILE).try_exists().unwrap(), "{what}: {err}");
        assert!(!folder.join("this one").try_exists().unwrap(), "{what}: the waiting one was used");
    }
    std::fs::write(folder.join("this one"), "").unwrap();

    std::fs::rename(&folder, f.cargo_home.path().join("somebodys")).unwrap();
    let somebodys = f.cargo_home.path().join("elsewhere");
    std::fs::create_dir_all(somebodys.join("toolchains")).unwrap();
    std::fs::rename(f.cargo_home.path().join("somebodys"), somebodys.join("toolchains/1.90.0-test-host")).unwrap();
    std::os::unix::fs::symlink(&somebodys, beside(&f)).unwrap();
    let (code, err) = dev_says(&f, &shims, &["--ensure-toolchain"]);
    assert_eq!(code, Some(0), "{err}");
    assert!(somebodys.join("toolchains/1.90.0-test-host/this one").try_exists().unwrap());
    assert!(!folder.join("this one").try_exists().unwrap() && beside(&f).symlink_metadata().is_err());
}

/// A `toolchains` folder on another disk: the cause is said, not "something uses a file", and nothing of ours stays.
#[cfg(target_os = "linux")]
#[test]
fn a_place_on_another_disk_is_named_as_the_cause() {
    use std::os::unix::fs::MetadataExt;
    let f = Fixture::new();
    let other = match tempfile::tempdir_in("/dev/shm") {
        Ok(d) => d,
        Err(e) => paddock_testkit::not_measured!(&format!("no second disk, /dev/shm: {e}"), "run it where /dev/shm can be written"),
    };
    if other.path().metadata().unwrap().dev() == f.cargo_home.path().metadata().unwrap().dev() {
        paddock_testkit::not_measured!(
            "no second disk: /dev/shm is the same one",
            "run it where /dev/shm is a disk of its own"
        );
    }
    let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
    std::fs::create_dir_all(f.cargo_home.path().join("rustup")).unwrap();
    std::os::unix::fs::symlink(other.path(), f.cargo_home.path().join("rustup/toolchains")).unwrap();
    let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("lies on another disk") && err.contains("run 'rustup toolchain install 1.90.0' by hand"),
        "{err}"
    );
    assert!(!err.contains("something uses a file"), "{err}");
    assert!(
        !beside(&f).try_exists().unwrap() && std::fs::read_dir(other.path()).unwrap().next().is_none(),
        "{err}"
    );
}

/// Without perl nothing is downloaded: the error says what is missing.
#[cfg(unix)]
#[test]
fn without_perl_nothing_is_installed_and_the_error_says_so() {
    let f = Fixture::new();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    // Every program of the system but perl.
    let programs = f.cargo_home.path().join("programs");
    std::fs::create_dir(&programs).unwrap();
    for dir in ["/usr/bin", "/bin"] {
        for e in std::fs::read_dir(dir).unwrap() {
            let e = e.unwrap();
            let link = programs.join(e.file_name());
            if !e.file_name().to_string_lossy().starts_with("perl") && link.symlink_metadata().is_err() {
                std::os::unix::fs::symlink(e.path(), link).unwrap();
            }
        }
    }
    let out = TestCommand::new("/bin/sh")
        .arg(f.root().join("dev"))
        .args(["--install-toolchain", "1.90.0"])
        .current_dir(f.root())
        .env("PATH", std::env::join_paths([&shims, &programs]).unwrap())
        .env("CARGO_HOME", f.cargo_home.path())
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .env_remove("RUSTUP_TOOLCHAIN")
        .output()
        .unwrap();
    let err = String::from_utf8_lossy(&out.stderr);
    assert_eq!(out.status.code(), Some(1), "{err}");
    assert!(
        err.contains("perl is missing") && err.contains("repair that, then run this again"),
        "{err}"
    );
    assert!(!std::fs::read_to_string(&log).unwrap().contains("toolchain install"));
    assert!(!beside(&f).try_exists().unwrap(), "{err}");
}

/// The person's settings count for our own home too, and are never written: an install by name makes the first toolchain the default one, and
/// changes nothing where there is one.
#[cfg(unix)]
#[test]
fn a_default_toolchain_that_is_set_stays() {
    for before in [Some("profile = \"default\"\ndefault_toolchain = \"mine\"\n"), None] {
        let f = Fixture::new();
        let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
        let settings = f.cargo_home.path().join("rustup/settings.toml");
        if let Some(text) = before {
            std::fs::create_dir_all(settings.parent().unwrap()).unwrap();
            std::fs::write(&settings, text).unwrap();
        }
        let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0"]);
        assert_eq!(code, Some(0), "{err}");
        assert_eq!(
            std::fs::read_to_string(settings).unwrap(),
            before.unwrap_or("default_toolchain = \"1.90.0-test-host\"\n")
        );
        let counted = toolchain_folder(&f, "1.90.0-test-host").join("settings that count");
        assert_eq!(std::fs::read_to_string(counted).ok().as_deref(), before, "in our own home");
    }
}

/// `./dev` itself doesn't compile with a compiler whose install was never finished, though it runs.
#[cfg(unix)]
#[test]
fn a_compiler_that_was_never_finished_is_not_used() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    rustup_without_toolchain(&f, Rustup::Works);
    let folder = half(&f, "1.90.0-test-host");
    // The cargo that runs the tests names a version of its own.
    let pinned = [("PADDOCK_DEV_DOWNLOAD", "0".to_string()), ("RUSTUP_TOOLCHAIN", UNSET.into())];
    let failed_before = [&pinned[..], &[("PADDOCK_TOOLCHAIN_FAILED", "1".into())]].concat();
    let (code, out, err) = run_wrapper(&f, &scratch.path().join("home"), &failed_before);
    assert_eq!(code, 2, "{out}{err}");
    assert!(err.contains("or its install was never finished"), "{err}");
    assert!(!out.contains("built-by-shim"), "{out}");
    // The tool that is built says with which compiler, and the one that is started hears the same.
    let named = |env: &[(&str, String)], home: &str| {
        let tool = built_tool("uses={{env:RUSTUP_TOOLCHAIN}}", "{env:PADDOCK_DEV_HASH}");
        let log = f.cargo_home.path().join(format!("{home}.log"));
        let logged = || Actions::new().appends_with(&log.display().to_string(), "{args} [{env:RUSTUP_TOOLCHAIN}]\n");
        let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join(home), env, |c| {
            building(c, cargo_builds(BUILD_FOLDER, logged(), &tool))
                .when_args(&["--version"], logged().stdout("cargo 1.90.0"))
                .when_args(&["clippy", "--version"], logged())
        });
        assert_eq!(code, 0, "{err}");
        let calls = std::fs::read_to_string(log).unwrap();
        let built = calls.lines().find(|l| l.starts_with("build ")).unwrap().rsplit_once('[').unwrap().1;
        (built.trim_end_matches(']').to_string(), out.trim().to_string(), err)
    };
    let ours = own(&f).display().to_string();
    let (built, out, err) = named(&pinned, "gone-around");
    assert_eq!((built, out), (ours.clone(), format!("uses={ours}")), "{err}");
    assert_eq!(err.matches(WARNED).count(), 1, "{err}");
    // A person's repair counts from the next run on, for the build too.
    std::fs::write(folder.join(LAST_FILE), "").unwrap();
    let (built, out, err) = named(&pinned, "repaired");
    assert_eq!((built.as_str(), out.as_str()), ("", "uses="), "{err}");
    assert!(!err.contains(WARNED), "{err}");
}

/// Our own copy of the pinned toolchain, for when rustup's was never finished.
#[cfg(unix)]
fn own(f: &Fixture) -> PathBuf {
    f.cargo_home.path().join("rustup/.paddock-own/toolchains/1.90.0-test-host")
}

/// The one warning of a run that goes around.
#[cfg(unix)]
const WARNED: &str = "::warning::./dev uses a toolchain of its own";

/// Every file below `folder` with what it holds, and when it was last written.
#[cfg(unix)]
fn all_in(folder: &Path) -> Vec<(PathBuf, String, std::time::SystemTime)> {
    let mut found = Vec::new();
    for e in std::fs::read_dir(folder).unwrap() {
        let path = e.unwrap().path();
        let meta = path.symlink_metadata().unwrap();
        if meta.is_dir() {
            found.push((path.clone(), String::new(), meta.modified().unwrap()));
            found.extend(all_in(&path));
        } else {
            found.push((path.clone(), std::fs::read_to_string(&path).unwrap(), meta.modified().unwrap()));
        }
    }
    found.sort();
    found
}

/// The pinned toolchain was never finished in rustup's place: it stays as it is, byte for byte, and `./dev` uses one of its own, by its path. With
/// ours there nothing is asked of the network. A finished one in rustup's place is used again.
#[cfg(unix)]
#[test]
fn a_half_made_toolchain_is_left_alone_and_gone_around() {
    for args in BOTH_WAYS {
        let by_name = args[0] == "--install-toolchain";
        let f = Fixture::new();
        let theirs = half(&f, "1.90.0-test-host");
        std::fs::write(f.cargo_home.path().join("rustup/settings.toml"), "default_toolchain = \"mine\"\n").unwrap();
        let before = all_in(&theirs);
        let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
        let says = |line: String| if by_name { format!("{line}\n") } else { String::new() };
        let ours = own(&f).display().to_string();

        let (code, out, err) = dev_answers(&f, &shims, args, None);
        assert_eq!((code, out), (Some(0), says(ours.clone())), "{args:?}: {err}");
        assert!(
            err.contains(&format!("going around {}", theirs.display())),
            "the log says why: {err}"
        );
        assert_eq!(err.matches(WARNED).count(), 1, "{args:?}: {err}");
        assert!(
            err.contains("run 'rustup toolchain uninstall 1.90.0' and then 'rustup toolchain install 1.90.0 --profile minimal"),
            "the person's repair is of rustup's own place: {err}"
        );
        assert!(own(&f).join(LAST_FILE).try_exists().unwrap() && !err.contains("::error::"), "{err}");
        assert!(
            own(&f).join("settings that count").try_exists().unwrap(),
            "the person's settings count: {err}"
        );

        std::fs::write(&log, "").unwrap();
        let (shims, _) = rustup_without_toolchain(&f, Rustup::Fails);
        let (code, out, err) = dev_answers(&f, &shims, args, None);
        assert_eq!((code, out), (Some(0), says(ours.clone())), "without a network: {err}");
        let calls = std::fs::read_to_string(&log).unwrap();
        assert!(
            !calls.contains("toolchain install") && !calls.contains("uninstall") && !calls.contains(": default 1"),
            "{calls}"
        );
        assert_eq!(all_in(&theirs), before, "{args:?}: theirs was changed");

        // A run that another one started is silent: the first one has said it.
        assert_eq!(
            dev_answers(&f, &shims, &["--ensure-toolchain"], Some(&ours)),
            (Some(0), String::new(), String::new())
        );

        let (shims, _) = rustup_without_toolchain(&f, Rustup::Works);
        std::fs::write(theirs.join(LAST_FILE), "").unwrap();
        let (code, out, err) = dev_answers(&f, &shims, args, None);
        assert_eq!((code, out), (Some(0), says("1.90.0".into())), "{err}");
        assert!(!err.contains(WARNED), "rustup's own is finished: {err}");
        assert!(own(&f).try_exists().unwrap(), "ours is never removed: a program may be using it");

        // Nothing in rustup's place is no half-made one: it is installed there, whatever we have.
        std::fs::remove_dir_all(&theirs).unwrap();
        let (code, out, err) = dev_answers(&f, &shims, args, None);
        assert_eq!((code, out), (Some(0), says("1.90.0".into())), "{err}");
        assert!(
            theirs.join(LAST_FILE).try_exists().unwrap() && !err.contains(WARNED),
            "{args:?}: {err}"
        );
    }
}

/// Going around stops where our own home doesn't give a toolchain that works: one error, about our home, and nothing of anybody's is removed.
#[cfg(unix)]
#[test]
fn where_ours_cannot_be_had_the_error_is_about_ours() {
    for args in BOTH_WAYS {
        for (how, there, says) in [
            (Rustup::Fails, false, "(exit 1"),
            (Rustup::Killed, false, "(exit 137"),
            (Rustup::Works, true, "RUSTUP_HOME=\""),
        ] {
            let f = Fixture::new();
            let theirs = half(&f, "1.90.0-test-host");
            if there {
                std::fs::create_dir_all(own(&f).join("lib/rustlib")).unwrap();
                std::fs::write(own(&f).join("somebody's"), "").unwrap();
            }
            let (shims, log) = rustup_without_toolchain(&f, how);
            let (code, out, err) = dev_answers(&f, &shims, args, None);
            assert!(code != Some(0) && out.is_empty(), "{args:?}: {err}");
            assert_eq!(
                err.matches("::error::rustup").count() + err.matches("::error::./dev: 'rustup").count(),
                1,
                "{err}"
            );
            assert!(err.contains(says) && !err.contains(WARNED), "{args:?}: {err}");
            if there {
                let home = f.cargo_home.path().join("rustup/.paddock-own");
                let repair = format!("'RUSTUP_HOME=\"{}\" rustup toolchain uninstall 1.90.0'", home.display());
                assert!(err.contains(&repair), "{args:?}: {err}");
                assert!(own(&f).join("somebody's").try_exists().unwrap());
            } else {
                assert!(!own(&f).try_exists().unwrap(), "nothing half-made in our own place: {err}");
            }
            assert!(theirs.join("bin/rustc").try_exists().unwrap());
            assert!(!std::fs::read_to_string(&log).unwrap().contains("uninstall"));
        }
    }
}

/// Which toolchain `RUSTUP_TOOLCHAIN` names. Another one than the pinned one is the caller's choice. Ours counts for the version that it is; in a
/// checkout with another pin it is as if nobody had named one, also where that run is started by a run that uses ours.
#[cfg(unix)]
#[test]
fn a_toolchain_that_was_named_stays_and_ours_counts_for_its_own_version_only() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    rustup_without_toolchain(&f, Rustup::Works);
    let theirs = half(&f, "1.90.0-test-host");
    let toolchains = f.cargo_home.path().join("rustup/.paddock-own/toolchains");
    // Two of ours, also one for another host, which is looked at first.
    for name in ["1.90.0-other-host", "1.90.0-test-host", "1.89.0-test-host"] {
        std::fs::create_dir_all(toolchains.join(name).join("lib/rustlib")).unwrap();
        std::fs::create_dir_all(toolchains.join(name).join("bin")).unwrap();
        std::fs::write(toolchains.join(name).join("bin/rustc"), "").unwrap();
        std::fs::write(toolchains.join(name).join(LAST_FILE), "").unwrap();
    }
    let ours = |name: &str| toolchains.join(name).display().to_string();
    let uses = |named: &str| {
        let finished = theirs.join(LAST_FILE).try_exists().unwrap();
        let home = scratch.path().join(format!("{finished}{}", named.replace('/', "_")));
        let env = [
            ("PADDOCK_DEV_DOWNLOAD", "0".to_string()),
            ("RUSTUP_TOOLCHAIN", if named.is_empty() { UNSET.into() } else { named.into() }),
        ];
        let tool = built_tool("uses={{env:RUSTUP_TOOLCHAIN}}", "{env:PADDOCK_DEV_HASH}");
        let (code, out, err) = run_wrapper_with_cargo(&f, &home, &env, |c| building(c, cargo_builds(BUILD_FOLDER, Actions::new(), &tool)));
        assert_eq!(code, 0, "{named}: {err}");
        out.trim().trim_start_matches("uses=").to_string()
    };
    for (named, used) in [
        ("", ours("1.90.0-test-host")),
        ("1.90.0", ours("1.90.0-test-host")),
        ("1.90.0-test-host", ours("1.90.0-test-host")),
        ("nightly", "nightly".into()),
        (&ours("1.90.0-test-host"), ours("1.90.0-test-host")),
        (&ours("1.89.0-test-host"), ours("1.90.0-test-host")),
        (&ours("1.90.0-gone"), ours("1.90.0-test-host")),
    ] {
        assert_eq!(uses(named), used, "RUSTUP_TOOLCHAIN={named}");
    }
    // A person repaired rustup's own: it is used again, also where the run that started this one, or the job, still names ours.
    std::fs::create_dir_all(theirs.join("lib/rustlib")).unwrap();
    std::fs::write(theirs.join(LAST_FILE), "").unwrap();
    for (named, used) in [
        ("", ""),
        (&ours("1.90.0-test-host"), ""),
        ("1.90.0", "1.90.0"),
        ("nightly", "nightly"),
    ] {
        assert_eq!(uses(named), used, "repaired, RUSTUP_TOOLCHAIN={named}");
    }
}

/// Only the pinned version is gone around. A channel or another version keeps the error that names the repair.
#[cfg(unix)]
#[test]
fn another_toolchain_than_the_pinned_one_is_not_gone_around() {
    for (name, pinned) in [
        ("stable", "1.90.0"),
        ("nightly-2026-10-01", "1.90.0"),
        ("1.89.0", "1.90.0"),
        ("stable", "stable"),
    ] {
        let f = Fixture::new();
        let theirs = half(&f, &format!("{name}-test-host"));
        let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
        std::fs::write(
            f.root().join("rust-toolchain.toml"),
            format!("[toolchain]\nchannel = \"{pinned}\"\n"),
        )
        .unwrap();
        let (code, out, err) = dev_answers(&f, &shims, &["--install-toolchain", name], None);
        assert_eq!((code, out.as_str()), (Some(1), ""), "{name}: {err}");
        assert!(
            err.contains("was never finished") && err.contains(&format!("run 'rustup toolchain uninstall {name}'")),
            "{name}: {err}"
        );
        assert!(
            !f.cargo_home.path().join("rustup/.paddock-own").try_exists().unwrap(),
            "{name}: {err}"
        );
        assert!(theirs.join("bin/rustc").try_exists().unwrap());
        assert!(!std::fs::read_to_string(&log).unwrap().contains("toolchain install"));
    }
}

/// Two runs at once: one installs ours, and both use it.
#[cfg(unix)]
#[test]
fn two_runs_at_once_install_ours_once() {
    let f = Fixture::new();
    let theirs = half(&f, "1.90.0-test-host");
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    let both: Vec<_> = std::thread::scope(|s| {
        let runs = [0, 1].map(|_| s.spawn(|| dev_answers(&f, &shims, BOTH_WAYS[1], None)));
        runs.into_iter().map(|r| r.join().unwrap()).collect()
    });
    for (code, out, err) in both {
        assert_eq!((code, out), (Some(0), format!("{}\n", own(&f).display())), "{err}");
    }
    let calls = std::fs::read_to_string(&log).unwrap();
    assert_eq!(calls.matches("toolchain install").count(), 1, "{calls}");
    assert!(!theirs.join(LAST_FILE).try_exists().unwrap());
}

/// What is in the place of the toolchain already. An unfinished one is gone around, and one that nobody can look at is an error: not known
/// is no reason to go around. Nothing there is ever removed: somebody may be installing it, or compiling with it.
#[cfg(unix)]
#[test]
fn what_is_there_already_is_never_removed() {
    type Before = fn(&Fixture, &Path);
    let cases: [(&str, Before, Option<&str>); 5] = [
        (
            "finished",
            |f, _| std::fs::write(half(f, "1.90.0-test-host").join(LAST_FILE), "").unwrap(),
            None,
        ),
        (
            "a link to a toolchain somewhere else",
            |f, _| {
                half(f, "elsewhere");
                std::os::unix::fs::symlink("elsewhere", toolchain_folder(f, "1.90.0-test-host")).unwrap();
            },
            // The stand-in, like the real one, installs nothing onto it.
            Some("exit 1"),
        ),
        ("unfinished", |f, _| drop(half(f, "1.90.0-test-host")), None),
        (
            "a folder that cannot be looked at",
            |f, shims| {
                half(f, "1.90.0-test-host");
                paddock_testkit::exe::write_program(shims.join("ls"), "#!/bin/sh\nexit 2\n").unwrap();
            },
            Some("give this account the right to read that folder"),
        ),
        (
            "a link in it that leads nowhere",
            |f, _| {
                let folder = half(f, "1.90.0-test-host");
                std::fs::remove_dir_all(folder.join("lib")).unwrap();
                std::os::unix::fs::symlink("nowhere", folder.join("lib")).unwrap();
            },
            Some("give this account the right to read that folder"),
        ),
    ];
    for (what, before, wrong) in cases {
        let f = Fixture::new();
        let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
        before(&f, &shims);
        let folder = toolchain_folder(&f, "1.90.0-test-host");
        std::fs::write(folder.join("theirs"), "").unwrap();
        let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0"]);
        assert_eq!(code, Some(i32::from(wrong.is_some())), "{what}: {err}");
        assert!(err.contains(wrong.unwrap_or("")), "{what}: {err}");
        assert_eq!(err.matches("::error::").count(), usize::from(wrong.is_some()), "{what}: {err}");
        assert!(folder.join("theirs").try_exists().unwrap(), "{what}: {err}");
        assert_eq!(own(&f).try_exists().unwrap(), what == "unfinished", "{what}: {err}");
        assert!(!std::fs::read_to_string(&log).unwrap().contains("uninstall"), "{what}");
    }
}

/// rustup's stand-ins for rustc and cargo install a missing toolchain by themselves, beside our lock. So each of our questions tells them not
/// to; the tool that is started then doesn't hear of it.
#[cfg(unix)]
#[test]
fn no_question_installs_a_toolchain() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    let logged = || Actions::new().appends_with(&log.display().to_string(), "{name} {args} [auto={env:RUSTUP_AUTO_INSTALL} home=]\n");
    StandIn::new(&shims, "rustc")
        .answers(rustc_version_lines(logged()))
        .when(&no_compiler(), logged().exit(1))
        .install()
        .unwrap();
    let env = [("PADDOCK_DEV_DOWNLOAD", "0".to_string()), ("RUSTUP_AUTO_INSTALL", UNSET.into())];
    let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join("home"), &env, |c| {
        let tool = built_tool("auto={{env:RUSTUP_AUTO_INSTALL}}", "{env:PADDOCK_DEV_HASH}");
        building(c, cargo_builds(BUILD_FOLDER, logged(), &tool))
            .when_args(&["--version"], logged().stdout("cargo 1.90.0"))
            .when_args(&["clippy", "--version"], logged())
    });
    assert_eq!((code, out.trim()), (0, "auto="), "{err}");
    let calls = std::fs::read_to_string(&log).unwrap();
    for asked in [
        "rustc -vV",
        "rustc --version",
        "rustc --edition",
        "cargo --version",
        "cargo clippy",
        "cargo build",
        "show home",
    ] {
        assert!(calls.contains(asked), "{asked}: {calls}");
    }
    let without: Vec<_> = calls.lines().filter(|l| !l.contains("[auto=0 ")).collect();
    assert!(without.len() == 1 && without[0].contains("toolchain install"), "{without:?}");
}

/// A check that gets no answer says that it is not known, and sends nobody to repair a compiler that may be fine. (The stand-in ends with
/// the code that `./dev` gives a program that said nothing for 15 minutes.)
#[cfg(unix)]
#[test]
fn a_check_without_an_answer_is_not_known_and_asks_for_no_repair() {
    let f = Fixture::new();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    install_cargo(&shims, true, |c| {
        c.stdout("cargo 1.90.0")
            .when_args(&["clippy", "--version"], Actions::new().exit(124))
    });
    let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0", "clippy"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains("it is not known whether it works: cargo gave no answer in 15 minutes") && err.contains("then run this again"),
        "{err}"
    );
    assert!(!err.contains("uninstall") && !err.contains("does not run"), "{err}");
    assert!(!std::fs::read_to_string(log).unwrap().contains("uninstall"));
}

#[cfg(unix)]
#[test]
fn an_install_waits_for_a_live_holder_of_the_lock_and_never_runs_beside_it() {
    use std::io::{BufRead, BufReader};
    let f = Fixture::new();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    let installs = || match std::fs::read_to_string(&log) {
        Ok(text) => text.matches("toolchain install").count(),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => 0,
        Err(e) => panic!("{e}"),
    };
    // This test process is a live owner (pid and start time match), however old the lock is.
    let me = std::process::id();
    let lock = install_lock(&f, me, &stamp_of(me));
    let mut run = TestCommand::new("sh")
        .arg(f.root().join("dev"))
        .args(["--install-toolchain", "1.90.0"])
        .path_first(&shims)
        .env("RUSTUP_HOME", f.cargo_home.path().join("rustup"))
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    let mut said = BufReader::new(run.stderr.take().unwrap()).lines().map(Result::unwrap);
    let waits = said.by_ref().find(|l| l.contains("waiting")).expect("it waits");
    assert!(waits.contains(&format!("(process {me}) holds")), "{waits}");
    assert!(lock.try_exists().unwrap(), "a live holder's lock is not taken");
    assert_eq!(installs(), 0, "no install beside the holder");
    std::fs::remove_dir_all(&lock).unwrap();
    let rest: Vec<String> = said.collect();
    assert_eq!(run.wait().unwrap().code(), Some(0), "{rest:?}");
    assert_eq!(installs(), 1, "{rest:?}");
}

/// A run that was cut off between the folder of the lock and the name in it: nobody can say whether it is still at work. That ends with an
/// error that names the folder, and the folder stays. A name that cannot be written leaves no such folder.
#[cfg(unix)]
#[test]
fn a_lock_that_names_nobody_ends_with_an_error() {
    let f = Fixture::new();
    let (shims, log) = rustup_without_toolchain(&f, Rustup::Works);
    paddock_testkit::exe::write_program(shims.join("sleep"), "#!/bin/sh\n[ \"$1\" = 1 ] || exec /bin/sleep \"$@\"\n").unwrap();
    let lock = f.cargo_home.path().join("rustup/.paddock-install-1.90.0.lock");
    std::fs::create_dir_all(&lock).unwrap();
    let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(
        err.contains(&format!(
            "::error::./dev installs no toolchain: the lock folder {} has named nobody",
            lock.display()
        )),
        "{err}"
    );
    assert!(lock.try_exists().unwrap());

    // The disk is full: `cat` reads back something else than what was written.
    std::fs::remove_dir(&lock).unwrap();
    paddock_testkit::exe::write_program(
        shims.join("cat"),
        "#!/bin/sh\ncase $1 in *.lock/owner) exit 0 ;; esac\nexec /bin/cat \"$@\"\n",
    )
    .unwrap();
    let (code, err) = dev_says(&f, &shims, &["--install-toolchain", "1.90.0"]);
    assert_eq!(code, Some(1), "{err}");
    assert!(err.contains("::error::./dev cannot write its name into the lock folder"), "{err}");
    assert!(!lock.try_exists().unwrap());
    assert!(!std::fs::read_to_string(log).unwrap().contains("toolchain install"));
}

#[cfg(unix)]
#[test]
fn a_lock_of_a_gone_owner_or_of_a_reused_pid_is_taken_over_whatever_its_age() {
    let me = std::process::id();
    let dead = paddock_testkit::process::NOBODY;
    // The record of an older ./dev (two lines) names a pid that is gone; a pid that runs is never taken on its local-time stamp alone
    // (dev_toolchain_lock.rs). A pid reused by another process is told apart by the new record's lines: `flock` (the kernel lock is
    // ours) or the UTC stamp (`mkdir`, with the /proc form pinned off so the `ps` form is the one on every OS).
    let old_stamp = "Mon Jan 1 00:00:00 2001";
    let cases: [(Vec<String>, &str); 3] = [
        (vec![dead.to_string(), old_stamp.into()], "a gone owner"),
        (
            vec![me.to_string(), old_stamp.into(), "flock".into(), old_stamp.into()],
            "a reused pid under a free kernel lock",
        ),
        (
            vec![me.to_string(), old_stamp.into(), "mkdir".into(), old_stamp.into()],
            "a reused pid by its UTC stamp",
        ),
    ];
    for (lines, what) in cases {
        let f = Fixture::new();
        let scratch = tempfile::tempdir().unwrap();
        let (_, log) = rustup_without_toolchain(&f, Rustup::Works);
        let lock = install_lock(&f, 0, "");
        std::fs::write(lock.join("owner"), format!("{}\n", lines.join("\n"))).unwrap();
        let (code, _, err) = run_wrapper(
            &f,
            &scratch.path().join("home"),
            &[
                ("PADDOCK_DEV_DOWNLOAD", "0".to_string()),
                ("PADDOCK_DEV_PROC_ROOT", scratch.path().join("no-proc").display().to_string()),
            ],
        );
        assert_eq!(code, 0, "{what}: {err}");
        assert!(err.contains("taking it over"), "{what}: {err}");
        assert!(std::fs::read_to_string(log).unwrap().contains("toolchain install"), "{what}");
    }
}

#[cfg(unix)]
#[test]
fn after_a_failed_install_earlier_in_the_job_no_second_install_is_tried() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let (_, log) = rustup_without_toolchain(&f, Rustup::Fails);
    let (code, _, err) = run_wrapper(&f, &scratch.path().join("home"), &[("PADDOCK_TOOLCHAIN_FAILED", "1".to_string())]);
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("an earlier step of this job failed to"), "{err}");
    assert!(!log.try_exists().unwrap(), "rustup was not run at all");
}

/// Seven cached tools of three days ago: past the keep count and past the day a tool is kept for.
#[cfg(unix)]
fn old_entries(home: &Path, names: &[String], file: &str) {
    for (i, n) in names.iter().enumerate() {
        write_tool(&home.join("bin").join(n).join(file), &idle_tool());
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400 - i as u64 * 100);
        std::fs::File::open(home.join("bin").join(n)).unwrap().set_modified(t).unwrap();
    }
}

#[cfg(unix)]
#[test]
fn a_cached_tool_that_a_run_holds_is_never_pruned() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let names: Vec<String> = (0..7).map(|i| format!("old-{i}")).collect();
    old_entries(&home, &names, "paddock-dev-test-host");
    // A run holds the oldest (a hard link under held/, as tool_cache::hold makes): it is still running it.
    std::fs::create_dir_all(home.join("held")).unwrap();
    // conformance: not-a-program — the flat hard-linked hold an older paddock-dev made, which the prune still reads; never started
    std::fs::hard_link(home.join("bin/old-0/paddock-dev-test-host"), home.join("held/paddock-dev-1-1")).unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert!(
        home.join("bin/old-0").try_exists().unwrap(),
        "a held tool is kept, whatever its age: {err}"
    );
    assert!(
        err.contains("kept 1 cached tools held by live runs; stale holds not swept"),
        "the kept entry is said once, and a tool without the sweep says it was not measured (ER-27, ER-33): {err}"
    );
    assert_eq!(
        std::fs::read_dir(home.join("bin")).unwrap().count(),
        6,
        "the five newest and the held one"
    );
}

/// Rule 112: on macOS a hold is a copy (a removed hard link of a program that starts gets its siblings
/// killed there), so it adds no link to count; it sits in `held/<entry>/`, and that folder keeps the entry. When the prune removes an
/// entry nobody holds, it removes the entry's empty folder under held/ with it.
#[cfg(unix)]
#[test]
fn a_cached_tool_held_by_a_copy_in_its_entrys_folder_is_never_pruned_and_a_pruned_entry_takes_its_empty_folder() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let names: Vec<String> = (0..7).map(|i| format!("old-{i}")).collect();
    old_entries(&home, &names, "paddock-dev-test-host");
    std::fs::create_dir_all(home.join("held/old-0")).unwrap();
    std::fs::copy(
        home.join("bin/old-0/paddock-dev-test-host"),
        home.join("held/old-0/paddock-dev-1-1"),
    )
    .unwrap();
    // old-1 had a hold that ended: its folder is empty.
    std::fs::create_dir_all(home.join("held/old-1")).unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert!(
        home.join("bin/old-0").try_exists().unwrap(),
        "a tool held by a copy is kept, whatever its age: {err}"
    );
    assert!(err.contains("kept 1 cached tools held by live runs"), "{err}");
    assert!(!home.join("bin/old-1").try_exists().unwrap(), "an entry nobody holds goes: {err}");
    assert!(
        !home.join("held/old-1").try_exists().unwrap(),
        "with its empty folder under held/: {err}"
    );
    assert!(home.join("held/old-0/paddock-dev-1-1").try_exists().unwrap());
}

/// Five held tools past the five newest make ONE summary line, not one line each, and the number the tool's `self sweep-holds` reports
/// is the one printed (2026-11-30: 176 lines on one `./dev setup`).
#[cfg(unix)]
#[test]
fn many_held_tools_make_one_summary_line_with_the_sweep_counts() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let names: Vec<String> = (0..10).map(|i| format!("old-{i}")).collect();
    old_entries(&home, &names, "paddock-dev-test-host");
    std::fs::create_dir_all(home.join("held")).unwrap();
    for (i, n) in names.iter().take(5).enumerate() {
        // conformance: not-a-program — flat hard-linked holds an older paddock-dev made, which the prune still reads; never started
        std::fs::hard_link(
            home.join("bin").join(n).join("paddock-dev-test-host"),
            home.join(format!("held/paddock-dev-1-{i}")),
        )
        .unwrap();
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let tool = built_tool("built", "{env:PADDOCK_DEV_HASH}")
        .when_args(
            &["self", "hash"],
            Actions::new()
                .stderr("a word of self hash")
                .stdout("embedded {env:PADDOCK_DEV_HASH}"),
        )
        .when_args(
            &["self", "sweep-holds"],
            Actions::new().stderr("::warning::a hold stays").stdout("swept 7 2 3"),
        );
    let (code, _, err) = run_wrapper_with_cargo(&f, &home, &[("RUSTC", rustc)], |c| {
        building(c, cargo_builds(BUILD_FOLDER, Actions::new(), &tool))
    });
    assert_eq!(code, 0, "{err}");
    let lines: Vec<&str> = err.lines().filter(|l| l.contains("cached tools held by live runs")).collect();
    assert_eq!(
        lines,
        [
            "dev: kept 5 cached tools held by live runs; removed 7 stale holds; 2 holds could not be verified and stay; 3 holds from other runs' namespaces kept."
        ],
        "{err}"
    );
    assert!(!err.contains("a run holds it"), "no line per kept tool: {err}");
    assert!(
        err.contains("a word of self hash") && err.contains("::warning::a hold stays"),
        "what the tool itself says is shown: {err}"
    );
}

#[cfg(unix)]
#[test]
fn other_tools_in_the_cache_are_not_counted_as_the_wrappers_own_and_keep_five_of_their_own() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let mine: Vec<String> = (0..3).map(|i| format!("old-{i}")).collect();
    old_entries(&home, &mine, "paddock-dev-test-host");
    let heavy: Vec<String> = (0..7).map(|i| format!("throttle-{i:040x}")).collect();
    old_entries(&home, &heavy, "throttle");
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    // A legacy build folder named like a heavy entry is not the wrapper's to remove for it.
    std::fs::create_dir_all(home.join(format!("target-{}", heavy[0]))).unwrap();
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    for n in &mine {
        assert!(
            home.join("bin").join(n).try_exists().unwrap(),
            "{n}: four of paddock-dev's own, all within its five"
        );
    }
    assert!(home.join("bin").join(&hash).try_exists().unwrap());
    let heavy_left = heavy.iter().filter(|n| home.join("bin").join(n).try_exists().unwrap()).count();
    assert_eq!(heavy_left, 5, "heavy keeps its own five newest");
    assert!(
        !home.join("bin").join(&heavy[0]).try_exists().unwrap() && !home.join("bin").join(&heavy[1]).try_exists().unwrap(),
        "its two oldest go"
    );
    assert!(home.join(format!("target-{}", heavy[0])).try_exists().unwrap());
}

#[cfg(unix)]
#[test]
fn a_cached_tool_that_fails_its_probe_is_replaced_never_removed_first() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let env = [("RUSTC", rustc)];
    let (hash, _) = f.both(&env);
    let home = scratch.path().join("home");
    let cached = home.join("bin").join(&hash).join("paddock-dev-test-host");
    // A probe that fails (on a loaded machine a slow `--version` is enough) and a build that fails: another run pinned to this
    // path (`--print-binary`) must still find it.
    write_tool(
        &cached,
        &StandIn::new(Path::new(""), "tool")
            .stdout("pinned")
            .when_args(&["--version"], Actions::new().exit(1)),
    );
    let (code, _, err) = run_wrapper_with_cargo(&f, &home, &env, |c| c.exit(1));
    assert_ne!(code, 0, "{err}");
    assert!(
        paddock_testkit::path::is_file(&cached),
        "the cached file is replaced by the rebuild's rename, never removed before it: {err}"
    );
}

#[cfg(unix)]
#[test]
fn the_cached_tool_holds_itself_for_its_run_and_completes_when_its_cache_entry_is_pruned_meanwhile() {
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    let entry = home.join("bin").join("0123456789abcdef0123456789abcdef01234567");
    std::fs::create_dir_all(&entry).unwrap();
    let cached = entry.join("paddock-dev-test-host");
    std::fs::copy(crate::dev_bin::PATH, &cached).unwrap();
    let signal = scratch.path().join("signal.log");
    std::fs::write(&signal, "").unwrap();
    let repo = scratch.path().join("repo");
    std::fs::create_dir_all(&repo).unwrap();
    let init = TestCommand::new("git").args(["init", "-q"]).current_dir(&repo).output().unwrap();
    assert!(init.status.success(), "{}", String::from_utf8_lossy(&init.stderr));
    let mut run = TestCommand::new(&cached)
        .args(["wait", "--file"])
        .arg(&signal)
        .args(["--line", "^go$", "--include-past", "--max", "60s", "--interval", "100ms"])
        // `wait` keeps its one-waiter lock in the git folder of the repository it runs in: run it in a repository of the test's own,
        // never the checkout (ER-45; the checkout is read-only in the Linux container, where the lock write failed the run).
        .current_dir(&repo)
        // The harness points the lock folder at the test's private folder (STATE_FOLDERS); this test is about the repository's own, so the
        // setting is removed (the repository is the test's own, never the checkout).
        .env_remove("PADDOCK_WAIT_STATE")
        .env("PADDOCK_DEV_HOME", &home)
        .stdout(std::process::Stdio::null())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // The hold is made before the command runs, and `wait` says it is waiting once it runs: one line read is the event.
    // The holds: files in held/ and in each entry's folder there (tool_cache::hold).
    let held = |home: &Path| {
        let files = |dir: &Path| {
            std::fs::read_dir(dir)
                .map(|d| d.flatten().filter(|e| paddock_testkit::path::is_file(e.path())).count())
                .unwrap_or(0)
        };
        let folders: Vec<_> = std::fs::read_dir(home.join("held"))
            .map(|d| d.flatten().map(|e| e.path()).collect())
            .unwrap_or_default();
        files(&home.join("held"))
            + folders
                .iter()
                .filter(|p| paddock_testkit::path::is_dir(p))
                .map(|p| files(p))
                .sum::<usize>()
    };
    let mut err = std::io::BufReader::new(run.stderr.take().unwrap());
    let mut first = String::new();
    std::io::BufRead::read_line(&mut err, &mut first).unwrap();
    assert!(first.contains("waiting for a line"), "{first}");
    assert_eq!(held(&home), 1, "the run holds its own binary");
    let waits = repo.join(".git/paddock/waits");
    // The per-target lock is a file here; the worktree's lock is in the `worktrees` folder beside it.
    let locks = std::fs::read_dir(&waits)
        .map(|d| {
            d.filter(|e| e.as_ref().is_ok_and(|e| paddock_testkit::path::is_file(e.path())))
                .count()
        })
        .unwrap_or(0);
    assert_eq!(
        locks,
        1,
        "the waiter's lock is in the test's own repository ({}), not the checkout's",
        waits.display()
    );
    // In the entry's folder under held/, so `./dev`'s prune keeps the entry (a copy on macOS adds no link to count).
    assert_eq!(
        std::fs::read_dir(home.join("held").join(entry.file_name().unwrap()))
            .map(|d| d.count())
            .unwrap_or(0),
        1,
        "so `./dev`'s prune would keep the entry"
    );
    // Another run's prune (or a failed probe) removes the cache entry in the middle of the run; the run still completes.
    std::fs::remove_dir_all(&entry).unwrap();
    std::fs::write(&signal, "go\n").unwrap();
    let out = run.wait_with_output().unwrap();
    assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stderr));
    assert_eq!(held(&home), 0, "the hold ends with the run");
    assert!(
        !String::from_utf8_lossy(&out.stderr).contains("this run holds"),
        "the self-hold is quiet"
    );
}

#[cfg(unix)]
#[test]
fn empty_cache_folders_are_a_group_of_their_own_and_never_take_the_cache_with_them() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("home");
    for i in 0..7 {
        let d = home.join(format!("bin/empty-{i}"));
        std::fs::create_dir_all(&d).unwrap();
        let t = std::time::SystemTime::now() - std::time::Duration::from_secs(3 * 86_400 - i * 100);
        std::fs::File::open(&d).unwrap().set_modified(t).unwrap();
    }
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let (hash, _) = f.both(&[("RUSTC", rustc.clone())]);
    let (code, _, err) = run_wrapper(&f, &home, &[("RUSTC", rustc)]);
    assert_eq!(code, 0, "{err}");
    assert!(
        paddock_testkit::path::is_dir(home.join("bin").join(&hash)),
        "the tool just built is still cached: {err}"
    );
    let empty_left = (0..7).filter(|i| home.join(format!("bin/empty-{i}")).try_exists().unwrap()).count();
    assert_eq!(empty_left, 5, "the empty folders keep five, like any tool");
}

/// What a stand-in `sccache` answers to `--show-adv-stats` in the self-build tests: the counters the wrapper reports, without cache paths.
#[cfg(unix)]
const SELF_BUILD_STATS: &str = "Compile requests                    385
Compile requests executed           316
Cache hits                          312
Cache misses                          1
Cache hits rate                  99.68 %
Effective cache mode            ReadWrite
";
/// What it answers when its server is gone.
#[cfg(unix)]
const SELF_BUILD_NO_SERVER: &str = "Compile requests                      0
Cache hits                            0
Cache misses                          0
";

/// Credentials that a job or a person's shell can hold: the store's read key under both its names, the runner's own, and the one that may write.
#[cfg(unix)]
const KEYS: [&str; 4] = ["PADDOCK_DEV_TOKEN", "GITHUB_TOKEN", "ACTIONS_RUNTIME_TOKEN", "GITEA_TOKEN"];

/// One run of the wrapper in a cold CI job (`GITHUB_ACTIONS`, a kept volume, a stand-in `sccache`) with a stand-in `cargo` that logs the
/// compile-cache variables it was started with and its arguments. Returns (exit code, wrapper output, cargo's log, sccache's calls).
#[cfg(unix)]
fn self_build(extra_env: &[(&str, String)], sccache_start_fails: bool, stats: &str) -> (i32, String, String, String) {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let mount = scratch.path().join("mount");
    std::fs::create_dir_all(&mount).unwrap();
    let (cargo_log, sccache_log) = (scratch.path().join("cargo-log"), scratch.path().join("sccache-log"));
    let call = |a: Actions| a.appends_with(&sccache_log.display().to_string(), "{args}\n");
    let mut sccache = stand_in_at(&f.cargo_home.path().join("shims").join("sccache"))
        .answers(call(Actions::new()))
        .when_args(&["--show-adv-stats"], call(Actions::new()).stdout(stats));
    if sccache_start_fails {
        sccache = sccache.when_args(&["--start-server"], call(Actions::new()).stderr("cannot bind").exit(1));
    }
    sccache.install().unwrap();
    // The lock itself is the kernel's (util-linux `flock`, on the Linux CI image): macOS has none, and a stand-in that succeeds lets
    // the test see what the wrapper runs under it.
    stand_in_at(&f.cargo_home.path().join("shims").join("flock")).install().unwrap();
    let mut env = vec![
        ("RUSTC", rustc),
        ("GITHUB_ACTIONS", "true".to_string()),
        ("PADDOCK_SCCACHE_MOUNT", mount.display().to_string()),
        // A download that cannot connect (nothing listens on port 1): the wrapper then builds, and no test reaches the network.
        ("PADDOCK_DEV_DOWNLOAD", "1".to_string()),
        ("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:1".to_string()),
        ("CARGO_BUILD_JOBS", "3".to_string()),
    ];
    env.extend(extra_env.iter().map(|(k, v)| (*k, v.clone())));
    let log = cargo_log.display().to_string();
    let keys: String = KEYS.iter().map(|k| format!("{{env:{k}|no}},")).collect();
    let line = format!("keys={keys} ")
        + "wrapper={env:RUSTC_WRAPPER|unset} dir={env:SCCACHE_DIR|unset} jobs={env:CARGO_BUILD_JOBS|unset} incr={env:CARGO_INCREMENTAL|unset} args={args}\n";
    let (code, out, err) = run_wrapper_with_cargo(&f, &scratch.path().join("home"), &env, |c| {
        building(
            c,
            cargo_builds(
                BUILD_FOLDER,
                Actions::new().appends_with(&log, &line),
                &built_tool("built-by-shim", "{env:PADDOCK_DEV_HASH}"),
            ),
        )
    });
    let read = |p: &Path| std::fs::read_to_string(p).unwrap_or_default();
    assert_eq!(code, 0, "{out}{err}");
    (code, format!("{out}{err}"), read(&cargo_log), read(&sccache_log))
}

/// The cold self-build of a CI job on a runner with the kept volume compiles through a local-disk sccache in a folder of that volume:
/// the dependencies come from it, so only the tool's own crate compiles (docs/benchmarks.md, 2026-11-27, "the tool's own build").
/// The server runs for this build alone (started, then stopped), and the counters are printed for the job log (ER-27).
#[cfg(unix)]
#[test]
fn a_cold_self_build_in_a_ci_job_compiles_through_the_kept_local_sccache() {
    let (_, said, cargo, sccache) = self_build(&[], false, SELF_BUILD_STATS);
    assert!(
        cargo.contains("wrapper=sccache") && cargo.contains("/mount/paddock-dev-build-cache ") && cargo.contains("incr=0"),
        "{cargo}"
    );
    // The job count goes by flag: sccache hashes CARGO_BUILD_JOBS into its keys, which then differ from runner to runner.
    assert!(cargo.contains("jobs=unset") && cargo.contains("-j 3"), "{cargo}");
    let calls: Vec<&str> = sccache.lines().collect();
    assert_eq!(
        calls,
        ["--stop-server", "--start-server", "--show-adv-stats", "--stop-server"],
        "a stale server is stopped, ours runs for this build, and ends with it"
    );
    assert!(
        said.contains("compile cache") && said.contains("312 hits") && said.contains("1 misses"),
        "{said}"
    );
}

/// Cargo starts the build scripts of 356 foreign packages, and none of them needs a key: all packages are public. So no credential that somebody's
/// shell or a job has reaches it, whichever way the tool builds itself.
#[cfg(unix)]
#[test]
fn a_self_build_shows_no_key_to_cargo() {
    let keys = || KEYS.map(|k| (k, format!("seen-{k}")));
    for (way, more, seen) in [
        ("with the compile cache", None, "wrapper=sccache"),
        ("without it", Some((NO_KEPT_CACHE.0, NO_KEPT_CACHE.1.to_string())), "wrapper=unset"),
        ("a fresh build", Some(("PADDOCK_DEV_FRESH", "1".to_string())), "wrapper=unset"),
    ] {
        let env: Vec<(&str, String)> = keys().into_iter().chain(more).collect();
        let (_, said, cargo, _) = self_build(&env, false, SELF_BUILD_STATS);
        assert!(cargo.contains(seen), "{way}: {cargo}{said}");
        assert!(cargo.contains(&format!("keys={} ", "no,".repeat(KEYS.len()))), "{way}: {cargo}");
    }
}

/// The server is gone at the end of the build: the build is as good as before, and nobody reads "0 hits".
#[cfg(unix)]
#[test]
fn a_self_build_whose_server_is_gone_says_that_its_hits_are_unknown() {
    let (_, said, cargo, _) = self_build(&[], false, SELF_BUILD_NO_SERVER);
    assert!(cargo.contains("wrapper=sccache"), "{cargo}");
    assert!(said.contains("unknown hits, unknown misses"), "{said}");
}

/// The wrapper's hash does not know about the compile cache: the same inputs name the same tool with or without it (the dev-tool
/// store and the Actions cache are keyed by it).
#[cfg(unix)]
#[test]
fn the_compile_cache_does_not_change_the_hash() {
    let f = Fixture::new();
    let scratch = tempfile::tempdir().unwrap();
    let rustc = fake_rustc(scratch.path(), "rustc", "1.90.0", "aaaa", "test-host");
    let plain = f.both(&[("RUSTC", rustc.clone())]);
    let cached = f.both(&[
        ("RUSTC", rustc),
        ("GITHUB_ACTIONS", "true".to_string()),
        ("RUSTC_WRAPPER", "sccache".to_string()),
        ("SCCACHE_DIR", "/sccache/x".to_string()),
        ("CARGO_INCREMENTAL", "0".to_string()),
        ("PADDOCK_SCCACHE_MOUNT", scratch.path().display().to_string()),
    ]);
    assert_eq!(plain, cached);
}

/// An explicit `RUSTC_WRAPPER` wins (the job's own setup-rust, a developer's shim), and so do the cases where the cache must not be
/// read: not a CI job, no kept volume, a release, rule 54 or tag run (a tag build reads nothing kept, ADR 0085), the switch off.
#[cfg(unix)]
#[test]
fn an_explicit_wrapper_and_every_release_or_missing_volume_case_leave_the_build_as_it_was() {
    let cases: Vec<(&str, Vec<(&str, String)>)> = vec![
        ("explicit wrapper", vec![("RUSTC_WRAPPER", "/opt/my-wrapper".to_string())]),
        ("not a CI job", vec![("GITHUB_ACTIONS", "false".to_string())]),
        ("no kept volume", vec![(NO_KEPT_CACHE.0, NO_KEPT_CACHE.1.to_string())]),
        ("a release or rule 54 run", vec![("PADDOCK_DEV_DOWNLOAD", "0".to_string())]),
        ("a tag run", vec![("GITHUB_REF", "refs/tags/v1.2.3".to_string())]),
        ("a tag rehearsal", vec![("PADDOCK_TAG_REHEARSAL", "1".to_string())]),
        ("switched off", vec![("PADDOCK_DEV_SELFBUILD_CACHE", "off".to_string())]),
    ];
    for (what, env) in cases {
        let (_, said, cargo, sccache) = self_build(&env, false, SELF_BUILD_STATS);
        let want = env
            .iter()
            .find(|(k, _)| *k == "RUSTC_WRAPPER")
            .map_or("unset".to_string(), |(_, v)| v.clone());
        assert!(cargo.contains(&format!("wrapper={want} ")), "{what}: {cargo}");
        assert!(
            cargo.contains("jobs=3") && !cargo.contains("-j 3"),
            "{what}: the job count stays in the environment: {cargo}"
        );
        assert_eq!(sccache, "", "{what}: sccache was not started");
        assert!(!said.contains("compile cache"), "{what}: {said}");
    }
}

/// The cache slows a build down, never fails it: a server that does not start leaves the build as it was, with one notice.
#[cfg(unix)]
#[test]
fn a_server_that_does_not_start_leaves_the_build_without_the_compile_cache() {
    let (_, said, cargo, sccache) = self_build(&[], true, SELF_BUILD_STATS);
    assert!(cargo.contains("wrapper=unset ") && cargo.contains("jobs=3"), "{cargo}");
    assert!(said.contains("::notice::") && said.contains("did not start"), "{said}");
    assert!(sccache.contains("--start-server") && !sccache.contains("stats"), "{sccache}");
}

// ---- The CI kit's setup, done by the script itself (670, part 11) ----

/// A checkout that has the two scripts the CI setup of `./dev` asks (the CI home, whether the job may download): the real ones.
#[cfg(unix)]
fn ci_checkout() -> Fixture {
    let f = Fixture::new();
    let dir = f.root().join("conformance/ci");
    std::fs::create_dir_all(&dir).unwrap();
    for name in ["ci-home.sh", "dev-tool-cache.sh"] {
        std::fs::copy(repo_root().join("conformance/ci").join(name), dir.join(name)).unwrap();
    }
    f
}

/// What a CI step of a host runner sees: no PADDOCK_DEV_HOME of its own, a scratch HOME and GITHUB_ENV, and the read token.
#[cfg(unix)]
fn ci_env(scratch: &Path, extra: &[(&str, &str)]) -> Vec<(&'static str, String)> {
    std::fs::create_dir_all(scratch.join("compiler")).unwrap();
    let mut env: Vec<(&'static str, String)> = vec![
        ("GITHUB_ACTIONS", "true".to_string()),
        ("RUNNER_OS", "macOS".to_string()),
        ("HOME", scratch.join("home").display().to_string()),
        ("GITHUB_ENV", scratch.join("github-env").display().to_string()),
        ("GITHUB_TOKEN", "tok".to_string()),
        ("PADDOCK_DEV_HOME", UNSET.to_string()),
        ("PADDOCK_DEV_TARGET_DIR", UNSET.to_string()),
        ("PADDOCK_DEV_PACKAGES", "http://127.0.0.1:9/generic".to_string()),
        (
            "RUSTC",
            fake_rustc(&scratch.join("compiler"), "rustc", "1.90.0", "aaaa", "test-host"),
        ),
    ];
    env.extend(
        extra
            .iter()
            .map(|(k, v)| (Box::leak(k.to_string().into_boxed_str()) as &'static str, v.to_string())),
    );
    env
}

#[cfg(unix)]
fn run_ci(f: &Fixture, scratch: &Path, args: &[&str], extra: &[(&str, &str)], tool: StandIn) -> (i32, String, String) {
    std::fs::create_dir_all(scratch.join("home")).unwrap();
    let env = ci_env(scratch, extra);
    let env: Vec<(&str, String)> = env.iter().map(|(k, v)| (*k, v.clone())).collect();
    run_wrapper_args(f, &scratch.join("unused-home"), args, &env, |c| {
        building(c, cargo_builds(BUILD_FOLDER, Actions::new(), &tool))
    })
}

#[cfg(unix)]
fn github_env(scratch: &Path) -> String {
    std::fs::read_to_string(scratch.join("github-env")).unwrap_or_default()
}

/// A host runner keeps the tool in the CI home's `tools` folder and tells the job's later steps through GITHUB_ENV; a Linux container, a
/// person's machine and an explicit PADDOCK_DEV_HOME are left alone.
#[cfg(unix)]
#[test]
fn a_host_job_keeps_the_tool_under_the_ci_homes_tools_folder_and_tells_its_later_steps() {
    let tool = || built_tool("ran", "{env:PADDOCK_DEV_HASH}");
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let of_a_release = scratch.path().join("home/.paddock-ci/tools/release-1-bundle.a");
    std::fs::create_dir_all(&of_a_release).unwrap();
    let then = std::time::SystemTime::now() - std::time::Duration::from_secs(99 * 3600);
    std::fs::File::open(&of_a_release).unwrap().set_modified(then).unwrap();
    let (code, out, err) = run_ci(&f, scratch.path(), &["hello"], &[], tool());
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "ran");
    assert!(of_a_release.try_exists().unwrap(), "only a release removes what releases left");
    let home = scratch.path().join("home/.paddock-ci/tools/paddock-dev");
    assert!(
        home.join("bin").try_exists().unwrap(),
        "the tool is in the CI home's tools folder: {err}"
    );
    assert_eq!(
        github_env(scratch.path()),
        format!(
            "PADDOCK_DEV_HOME={}\nPADDOCK_DEV_TARGET_DIR={}\nPADDOCK_DEV_JOB_DOWNLOAD=yes\n",
            home.display(),
            scratch.path().join("home/.paddock-ci/tools/paddock-dev-target").display()
        ),
        "the later steps of the job find the same folder, so a plain ./dev does not build it again, and the job's answer to the download question"
    );
    // Left alone: a Linux container, a person's machine, an explicit home.
    for (what, extra) in [
        ("a Linux container", vec![("RUNNER_OS", "Linux")]),
        ("a person's machine", vec![("GITHUB_ACTIONS", "")]),
        ("an explicit home", vec![("PADDOCK_DEV_HOME", "/nonexistent-explicit-home")]),
    ] {
        let f = ci_checkout();
        let scratch = tempfile::tempdir().unwrap();
        let mut extra = extra;
        if what == "an explicit home" {
            extra = vec![(
                "PADDOCK_DEV_HOME",
                Box::leak(scratch.path().join("mine").display().to_string().into_boxed_str()),
            )];
        }
        let (code, _, err) = run_ci(&f, scratch.path(), &["hello"], &extra, tool());
        assert_eq!(code, 0, "{what}: {err}");
        assert!(
            !github_env(scratch.path()).contains("PADDOCK_DEV_HOME"),
            "{what}: no folder is told to the later steps"
        );
        assert!(
            !scratch.path().join("home/.paddock-ci").try_exists().unwrap(),
            "{what}: no CI home is made"
        );
    }
}

/// Rule 78: on a host a release takes neither the tool nor the build folder that other jobs write to. Each job has its own, and every ./dev
/// of that job finds them, in the step that made them too.
#[cfg(unix)]
#[test]
fn a_release_on_a_host_builds_its_own_tool_in_new_folders_of_its_job() {
    let said = |line: &'static str| built_tool(line, "{env:PADDOCK_DEV_HASH}");
    for release in [
        ("GITHUB_REF", "refs/tags/dyno-v1.0.0"),
        ("PADDOCK_TAG_REHEARSAL", "1"),
        ("PADDOCK_DEV_DOWNLOAD", "0"),
    ] {
        let f = ci_checkout();
        let scratch = tempfile::tempdir().unwrap();
        let tools = scratch.path().join("home/.paddock-ci/tools");
        // A job without the read token leaves a tool of this very hash where a release would take it.
        let no_token = [("GITHUB_TOKEN", UNSET), ("PADDOCK_DEV_TOKEN", UNSET)];
        let (code, out, err) = run_ci(&f, scratch.path(), &["hello"], &no_token, said("another job's"));
        assert_eq!((code, out.trim()), (0, "another job's"), "{err}");
        assert!(tools.join("paddock-dev/bin-source").try_exists().unwrap());

        let job = |temp: &str, line: &'static str| {
            let temp = scratch.path().join(temp);
            std::fs::create_dir_all(&temp).unwrap();
            std::fs::write(scratch.path().join("github-env"), "").unwrap();
            let extra = [
                release,
                ("RUNNER_TEMP", temp.to_str().unwrap()),
                ("GITHUB_RUN_ID", "7"),
                ("GITHUB_JOB", "bundle"),
            ];
            let (code, out, err) = run_ci(&f, scratch.path(), &["hello"], &extra, said(line));
            assert_eq!(code, 0, "{release:?}: {err}");
            let env = github_env(scratch.path());
            let value = |name: &str| {
                env.lines()
                    .find_map(|l| l.strip_prefix(name))
                    .expect("a folder for the later steps")
                    .to_string()
            };
            (
                out.trim().to_string(),
                value("PADDOCK_DEV_HOME="),
                value("PADDOCK_DEV_TARGET_DIR="),
                temp,
            )
        };
        let (out, home, target, temp) = job("one", "its own");
        assert_eq!(out, "its own", "{release:?}: the tool of another job was taken");
        assert!(
            Path::new(&home).starts_with(&tools) && home.contains("/release-7-bundle."),
            "{home}"
        );
        assert!(
            Path::new(&target).starts_with(&temp),
            "the build folder goes with the job: {target}"
        );
        let again = job("one", "built a second time");
        assert_eq!(
            (again.0.as_str(), again.1.as_str()),
            ("its own", home.as_str()),
            "one tool in one job"
        );
        let (out, other, ..) = job("two", "the second job's");
        assert_eq!(out, "the second job's");
        assert_ne!(other, home);
    }
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let tag = [("GITHUB_REF", "refs/tags/dyno-v1.0.0"), ("RUNNER_TEMP", "")];
    let (code, _, err) = run_ci(&f, scratch.path(), &["hello"], &tag, said("x"));
    assert!(
        code == 2 && err.contains("RUNNER_TEMP") && err.contains("Next step:"),
        "{code}: {err}"
    );
}

/// What a release leaves goes with a later release, once it is a day old: a younger one may still be running.
#[cfg(unix)]
#[test]
fn a_release_removes_the_tools_that_releases_left_more_than_a_day_ago() {
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let tools = scratch.path().join("home/.paddock-ci/tools");
    for (name, hours) in [("release-1-bundle.a", 25), ("release-2-bundle.b", 23), ("cargo-nextest", 99)] {
        let dir = tools.join(name);
        std::fs::create_dir_all(dir.join("bin-source")).unwrap();
        let then = std::time::SystemTime::now() - std::time::Duration::from_secs(hours * 3600);
        std::fs::File::open(&dir).unwrap().set_modified(then).unwrap();
    }
    let temp = scratch.path().display().to_string();
    let extra = [("GITHUB_REF", "refs/tags/dyno-v1.0.0"), ("RUNNER_TEMP", temp.as_str())];
    let (code, _, err) = run_ci(&f, scratch.path(), &["hello"], &extra, built_tool("ran", "{env:PADDOCK_DEV_HASH}"));
    assert_eq!(code, 0, "{err}");
    let left = |name: &str| tools.join(name).try_exists().unwrap();
    assert!(
        !left("release-1-bundle.a") && left("release-2-bundle.b") && left("cargo-nextest"),
        "{err}"
    );
}

/// A job with no read token builds ./dev from source and never downloads it (its tool lives in `bin-source`); the tool it starts still
/// sees the PADDOCK_DEV_DOWNLOAD the workflow set (nothing), so the missing token alone makes no release. With the token the job's
/// answer is handed to the later steps, which then do not decide again.
#[cfg(unix)]
#[test]
fn a_job_without_a_read_token_builds_from_source_and_the_tool_it_starts_never_sees_a_zero_for_it() {
    let tool = || built_tool("dl={env:PADDOCK_DEV_DOWNLOAD}.", "{env:PADDOCK_DEV_HASH}");
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let (code, out, err) = run_ci(
        &f,
        scratch.path(),
        &["hello"],
        &[("GITHUB_TOKEN", UNSET), ("PADDOCK_DEV_TOKEN", UNSET)],
        tool(),
    );
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "dl=.", "the tool sees what the workflow set: nothing");
    let tools = scratch.path().join("home/.paddock-ci/tools/paddock-dev");
    assert!(
        tools.join("bin-source").try_exists().unwrap() && !tools.join("bin").try_exists().unwrap(),
        "built from source, kept apart: {err}"
    );
    assert!(
        !github_env(scratch.path()).contains("PADDOCK_DEV_JOB_DOWNLOAD"),
        "a job that never had the token records nothing"
    );
    // With the token: the store is asked (nothing answers here), the tool is built into `bin`, and the job's answer is recorded once.
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let (code, _, err) = run_ci(&f, scratch.path(), &["hello"], &[], tool());
    assert_eq!(code, 0, "{err}");
    let tools = scratch.path().join("home/.paddock-ci/tools/paddock-dev");
    assert!(
        tools.join("bin").try_exists().unwrap() && !tools.join("bin-source").try_exists().unwrap(),
        "{err}"
    );
    assert!(github_env(scratch.path()).contains("PADDOCK_DEV_JOB_DOWNLOAD=yes"));
    // A later step of that job without the token reads the answer and stays on `bin`.
    let (code, _, err) = run_ci(
        &f,
        scratch.path(),
        &["hello"],
        &[("GITHUB_TOKEN", UNSET), ("PADDOCK_DEV_JOB_DOWNLOAD", "yes")],
        tool(),
    );
    assert_eq!(code, 0, "{err}");
    assert!(
        !tools.join("bin-source").try_exists().unwrap(),
        "it did not decide again and build from source: {err}"
    );
}

/// A failed setup step (the build-jobs step, an isolation acquire), a tool that could not be built included, marks the job; a good one
/// leaves it alone. Run 8027: the crate job on Windows ran its tests after ./dev could not be built.
#[cfg(unix)]
#[test]
fn a_failed_setup_step_marks_the_job_aborted_and_says_so_and_a_good_one_leaves_it_alone() {
    let failing = || {
        built_tool("ran", "{env:PADDOCK_DEV_HASH}")
            .when_args(&["ci", "build-jobs"], Actions::new().exit(7))
            .when_args(&["ci", "isolation"], Actions::new().exit(7))
    };
    for args in [&["ci", "build-jobs"][..], &["ci", "isolation", "acquire"]] {
        let f = ci_checkout();
        let scratch = tempfile::tempdir().unwrap();
        let (code, _, err) = run_ci(
            &f,
            scratch.path(),
            args,
            &[("PADDOCK_DEV_HOME", scratch.path().join("h").to_str().unwrap())],
            failing(),
        );
        assert_eq!(code, 7, "{args:?}: {err}");
        assert!(err.contains("::error::A job setup step failed (exit 7"), "{args:?}: {err}");
        assert!(
            github_env(scratch.path()).contains("PADDOCK_JOB_ABORTED=1"),
            "{args:?} marks the job"
        );
    }
    // The tool cannot be built: the same.
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let home = scratch.path().join("h");
    std::fs::create_dir_all(scratch.path().join("home")).unwrap();
    let env = ci_env(scratch.path(), &[("PADDOCK_DEV_HOME", home.to_str().unwrap())]);
    let env: Vec<(&str, String)> = env.iter().map(|(k, v)| (*k, v.clone())).collect();
    let (code, _, err) = run_wrapper_args(&f, &scratch.path().join("unused-home"), &["ci", "build-jobs"], &env, |c| {
        c.when(&build_call(), Actions::new().stderr("error: could not compile").exit(101))
    });
    assert_ne!(code, 0, "{err}");
    assert!(
        github_env(scratch.path()).contains("PADDOCK_JOB_ABORTED=1"),
        "a tool that cannot be built marks the job: {err}"
    );
    // A good setup step, and a step that is no setup step, mark nothing.
    for args in [&["ci", "build-jobs"][..], &["ci", "sccache-stats"]] {
        let f = ci_checkout();
        let scratch = tempfile::tempdir().unwrap();
        let (code, _, err) = run_ci(
            &f,
            scratch.path(),
            args,
            &[("PADDOCK_DEV_HOME", scratch.path().join("h").to_str().unwrap())],
            built_tool("ok", "{env:PADDOCK_DEV_HASH}"),
        );
        assert_eq!(code, 0, "{args:?}: {err}");
        assert!(!github_env(scratch.path()).contains("PADDOCK_JOB_ABORTED"), "{args:?}");
    }
}

/// A measurement branch on a CI machine: whatever a step asks for, nothing of its tool is built or started, not even a pinned or cached one.
/// The names are the ones that the rest of the tool refuses.
#[cfg(unix)]
#[test]
fn a_measurement_branch_starts_no_tool_of_its_own_on_a_ci_machine() {
    let tool = || built_tool("own tool", "{env:PADDOCK_DEV_HASH}");
    let f = ci_checkout();
    for (git_ref, refused) in [
        ("refs/heads/measure/x", true),
        ("refs/heads/trial/measure/x", true),
        ("refs/heads/sync/measure/x/012345678", true),
        ("refs/heads/fix/measure/x", false),
        ("refs/heads/measured", false),
        ("refs/heads/main", false),
    ] {
        assert_eq!(paddock_dev::trailers::measurement_refusal(git_ref).is_some(), refused, "{git_ref}");
        let scratch = tempfile::tempdir().unwrap();
        let (code, out, err) = run_ci(&f, scratch.path(), &["hello"], &[("GITHUB_REF", git_ref)], tool());
        assert_eq!(
            (code, out.trim()),
            if refused { (3, "") } else { (0, "own tool") },
            "{git_ref}: {err}"
        );
    }
    let scratch = tempfile::tempdir().unwrap();
    let pinned = scratch.path().join("pinned");
    write_tool(
        &pinned,
        &StandIn::new(Path::new(""), "pinned").answers(Actions::new().stdout("own tool")),
    );
    for args in [
        &["hello"][..],
        &["ci", "step", "--name", "x", "--", "true"],
        &["ci", "build-jobs"],
        &["ci", "isolation", "acquire"],
        &["ci", "job-record", "write"],
        &["ci", "host-cleanup"],
        &["--print-binary"],
        &["--install-toolchain", "1.90.0"],
    ] {
        let env = [
            ("GITHUB_REF", "refs/heads/measure/x"),
            ("PADDOCK_DEV", pinned.to_str().unwrap()),
            ("PADDOCK_CI_SLOT", "s1"),
        ];
        let (code, out, err) = run_ci(&f, scratch.path(), args, &env, tool());
        assert_eq!((code, out.trim()), (3, ""), "{args:?}: {err}");
        assert!(
            err.contains("is a measurement branch") && err.contains("Next step: './dev ci run-test'"),
            "{err}"
        );
    }
    assert!(
        github_env(scratch.path()).contains("PADDOCK_JOB_ABORTED=1"),
        "no later step tests in this job"
    );
    // The step that always runs last: taking a slot was refused, so none is given back, and it adds no error of its own.
    let env = [("GITHUB_REF", "refs/heads/measure/x")];
    let (code, out, err) = run_ci(&f, scratch.path(), &["ci", "isolation", "release"], &env, tool());
    assert_eq!((code, out.as_str()), (0, ""), "{err}");
    assert!(err.contains("took no slot") && !err.contains("::error::"), "{err}");
}

/// The tool the job pinned runs a kit step as it is, with the job's compiler wrapper taken off it; a step that is no kit step still gets
/// the tool of the sources. `isolation acquire` pins the tool (PADDOCK_DEV) for the step it runs.
#[cfg(unix)]
#[test]
fn a_kit_step_runs_the_pinned_tool_without_the_jobs_compiler_wrapper_and_acquire_pins_the_tool() {
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    let pinned = scratch.path().join("pinned");
    write_tool(
        &pinned,
        &StandIn::new(Path::new(""), "pinned").answers(Actions::new().stdout_with("pinned ran {args} wrapper={env:RUSTC_WRAPPER}")),
    );
    let own = scratch.path().join("h").display().to_string();
    let extra = |more: &[(&'static str, String)]| -> Vec<(String, String)> {
        let mut v = vec![
            ("PADDOCK_DEV_HOME".to_string(), own.clone()),
            ("RUSTC_WRAPPER".to_string(), "sccache".to_string()),
        ];
        v.extend(more.iter().map(|(k, val)| (k.to_string(), val.clone())));
        v
    };
    let run = |args: &[&str], more: &[(&'static str, String)]| {
        let e = extra(more);
        let e: Vec<(&str, String)> = e.iter().map(|(k, v)| (k.as_str(), v.clone())).collect();
        let mut all = ci_env(scratch.path(), &[]);
        all.retain(|(k, _)| *k != "PADDOCK_DEV_HOME");
        all.extend(e.iter().map(|(k, v)| (*k, v.clone())));
        std::fs::create_dir_all(scratch.path().join("home")).unwrap();
        let all: Vec<(&str, String)> = all.iter().map(|(k, v)| (*k, v.clone())).collect();
        run_wrapper_args(&f, &scratch.path().join("unused-home"), args, &all, |c| {
            building(
                c,
                cargo_builds(
                    BUILD_FOLDER,
                    Actions::new(),
                    &built_tool("built wrapper={env:RUSTC_WRAPPER}", "{env:PADDOCK_DEV_HASH}"),
                ),
            )
        })
    };
    // Acquire has nothing pinned yet: the tool is found or built first, then runs the step with itself as PADDOCK_DEV.
    let (code, out, err) = run(&["ci", "isolation", "acquire"], &[]);
    assert_eq!(code, 0, "{err}");
    assert_eq!(out.trim(), "built wrapper=", "the tool is built without the wrapper: {err}");
    let pin = ("PADDOCK_DEV", pinned.display().to_string());
    for step in [
        "host-tools",
        "sccache-stats",
        "build-folder",
        "prune-folder",
        "host-cleanup",
        "kept-clone",
        "isolation",
    ] {
        let (code, out, err) = run(&["ci", step], std::slice::from_ref(&pin));
        assert_eq!(code, 0, "{step}: {err}");
        assert_eq!(
            out.trim(),
            format!("pinned ran ci {step} wrapper="),
            "{step}: the pinned tool, no compiler wrapper"
        );
    }
    // `health check` is a kit step too (the build-folder action runs it): the pinned tool, no hashing, no compiler wrapper.
    let (code, out, err) = run(&["health", "check"], std::slice::from_ref(&pin));
    assert_eq!(code, 0, "health check: {err}");
    assert_eq!(
        out.trim(),
        "pinned ran health check wrapper=",
        "health check: the pinned tool, no compiler wrapper"
    );
    let (_, out, _) = run(&["ci", "plan"], std::slice::from_ref(&pin));
    assert_eq!(
        out.trim(),
        "built wrapper=",
        "a step that is no kit step gets the tool of the sources (cached by the acquire above), as it was"
    );
}

/// A toolchain that cannot be installed is remembered for the rest of the job (GITHUB_ENV), so later steps do not try again.
#[cfg(unix)]
#[test]
fn a_failed_toolchain_install_in_a_ci_job_is_remembered_for_its_later_steps() {
    let f = ci_checkout();
    let scratch = tempfile::tempdir().unwrap();
    rustup_without_toolchain(&f, Rustup::Fails);
    std::fs::create_dir_all(scratch.path().join("home")).unwrap();
    let env = ci_env(
        scratch.path(),
        &[("PADDOCK_DEV_HOME", scratch.path().join("h").to_str().unwrap()), ("RUSTC", UNSET)],
    );
    let env: Vec<(&str, String)> = env.iter().map(|(k, v)| (*k, v.clone())).collect();
    let (code, _, err) = run_wrapper_args(&f, &scratch.path().join("unused-home"), &["hello"], &env, |c| {
        building(c, shim_cargo())
    });
    assert_eq!(code, 2, "{err}");
    assert!(github_env(scratch.path()).contains("PADDOCK_TOOLCHAIN_FAILED=1"), "{err}");
    // The next step does not install again (it says why) and stops at once.
    let env2: Vec<(&str, String)> = env.iter().cloned().chain([("PADDOCK_TOOLCHAIN_FAILED", "1".to_string())]).collect();
    let (code, _, err) = run_wrapper_args(&f, &scratch.path().join("unused-home"), &["hello"], &env2, |c| {
        building(c, shim_cargo())
    });
    assert_eq!(code, 2, "{err}");
    assert!(err.contains("not installing the toolchain"), "{err}");
}
