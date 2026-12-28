//! `dev ci build-folder <workspace> <name>`: a job's Rust build folder, set as cargo configuration and never with
//! `CARGO_TARGET_DIR` (sccache puts every `CARGO_*` variable into its cache key; Paddock lessons, "Test and build speed").
//!
//! Linux containers build in the workspace's `target/` (a new container every run; sccache keeps the compiled crates), so their
//! `ci.toml` holds only the path remap below. Host runners (macOS, Windows) build in a folder that outlives the job, outside the checkout:
//! the kept folder `target` of the job's slot (`ci isolation path target <name>`: `<ci-home>/target-<name>-<slot>`), so two jobs on
//! one host never share one. It is written to `<workspace>/.cargo/ci.toml` (git-ignored, included by the workspace's
//! `.cargo/config.toml` as `include = [{ path = "ci.toml", optional = true }]`), so every cargo command (clippy, nextest, doc
//! tests, `tauri build`, cargo metadata) uses it with no flag and no variable. `PADDOCK_BUILD_FOLDER` (the folder, for the steps
//! that collect from it) goes to `$GITHUB_ENV`.
//!
//! **The path remap (user decision 142).** A build script's `OUT_DIR` is inside the build folder, and a crate that `include!`s a
//! generated file (serde_core) embeds that path in its rlib, so the bytes differed by slot and every dependent's sccache key
//! differed with them (trial 9286: `target-paddock-crate-s3` twice in every serde rlib). `ci.toml` therefore also holds
//! `--remap-path-prefix=<build folder>=/paddock-target`, so the same crate compiles to the same bytes in any folder. Only the build
//! folder is remapped, never the sources, so panics and backtraces keep their source paths (docs/benchmarks.md). It is rustc's
//! stable flag (`--remap-path-prefix`); cargo's `trim-paths` is still unstable (`-Z trim-paths`, cargo 1.100) and would remap the
//! sources as well. It goes in `[target.'cfg(all())']`, not `[build]`: cargo uses ONE source of rustflags, and a matching
//! `target.<cfg>` entry (the root config's Windows `+crt-static`) beats `build.rustflags`, while all matching `target.<cfg>` entries
//! are joined. `--remap-path-prefix` is not a `CARGO_*` variable, and sccache strips its `SCCACHE_BASEDIRS` bases from the argument
//! (docs/dev-setup.md), so the slot does not enter the key.

use super::Step;
use crate::cargo_target::{REMAP_TABLE, REMAP_TARGET};
use clap::Args as ClapArgs;
use devkit_build_sweep::units::{Count, count};
use paddock_ci_config::settings::sccache::release_run;
use paddock_ci_config::settings::{EnvMap, PADDOCK_BUILD_FOLDER, PADDOCK_BUILD_FOLDER_KEPT};
use paddock_env::{Os, There, there, winpath};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `dev ci build-folder`.
#[derive(ClapArgs, Debug)]
pub struct BuildFolderArgs {
    /// The Cargo workspace folder.
    pub workspace: PathBuf,
    /// The kept folder's name on a host runner, one per app and job (`<app>-<job>`); the job's slot is appended.
    pub name: String,
}

/// The short name the CLI uses.
pub type Args = BuildFolderArgs;

/// The text of `ci.toml`: the build folder (`None` in a Linux container, which builds in `target/`) and the remap of the folder.
pub fn ci_toml_text(target_dir: Option<&str>, build_folder: &str) -> String {
    let mut text = String::from("# Written by `./dev ci build-folder` for this CI job (git-ignored).\n");
    if let Some(dir) = target_dir {
        text.push_str(&format!("[build]\ntarget-dir = '{dir}'\n"));
    }
    text.push_str(&format!(
        "{REMAP_TABLE}\nrustflags = ['--remap-path-prefix={build_folder}={REMAP_TARGET}']\n"
    ));
    text
}

/// Whether the workspace's `.cargo/config.toml` includes the job's `ci.toml` (the script's `grep -Eq`).
pub fn includes_ci_toml(config: &str) -> bool {
    // The pattern is a constant, so it always compiles; a failure would read as "does not include", which fails the step safely.
    regex::Regex::new(r#"(?m)^include = \[.*\{ *path *= *"ci\.toml", *optional *= *true *\}"#).is_ok_and(|re| re.is_match(config))
}

/// The file whose time says since when this job uses its kept build folder.
fn began_file(step: &Step<'_>) -> Option<PathBuf> {
    step.var("RUNNER_TEMP").map(|temp| Path::new(temp).join("build-folder-began"))
}

/// How long the units are counted at most: it is a line of the log, which no job waits for.
const COUNT_LIMIT: std::time::Duration = std::time::Duration::from_secs(10);

/// What this job used of its kept build folder: a line for its log. `None` where cargo sets no marks (a container, a release).
pub(super) fn used_line(step: &Step<'_>) -> Option<String> {
    step.var(devkit_build_sweep::marks::VARIABLE.0)?;
    let folder = PathBuf::from(step.var(PADDOCK_BUILD_FOLDER.name)?);
    let began = || {
        let file = began_file(step).ok_or("RUNNER_TEMP is not set, so when this job began to use it is not known")?;
        let time = file.metadata().and_then(|m| m.modified());
        time.map_err(|why| format!("when this job began to use it is not known: {}: {why}", file.display()))
    };
    let name = folder.file_name().unwrap_or(folder.as_os_str()).to_string_lossy();
    Some(match began().and_then(|since| count(&folder, since, COUNT_LIMIT)) {
        Ok(count) => said(&name, &count),
        Err(why) => format!("build folder {name}: what this job used of it is not measured: {why}"),
    })
}

/// The line for `count`. A build mostly uses units of the builds before it, so a job that marked none of them says what that can mean.
fn said(folder: &str, count: &Count) -> String {
    let Count { units, used, built } = count;
    let line = format!("build folder {folder}: {units} units, {used} used by this job, {built} of them built by it");
    if units == built || used > built {
        return line;
    }
    format!(
        "{line}. No unit of an earlier build carries a mark of this job: no cargo build ran here, everything was built again (a new compiler), \
         or cargo sets no marks any more (crates/devkit-build-sweep/src/marks.rs, \"When a new cargo drops it\")"
    )
}

/// The command over the real machine.
pub fn run(env: &HashMap<String, String>, windows: bool, args: &Args, out: &mut dyn Write) -> i32 {
    run_with(env, windows, args, out, &|p| winpath::real_verbatim(p), Os::current())
}

/// The command over an explicit `canonicalize` and OS (tests fake a verbatim `\\?\C:\...` answer on any OS).
pub fn run_with(
    env: &HashMap<String, String>,
    windows: bool,
    args: &Args,
    out: &mut dyn Write,
    canon: &dyn Fn(&Path) -> std::io::Result<PathBuf>,
    os_kind: Os,
) -> i32 {
    let mut step = Step {
        env,
        out,
        windows,
        name: "build-folder",
    };
    if args.name.is_empty()
        || !args
            .name
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || matches!(b, b'.' | b'_' | b'-'))
    {
        return step.fail(
            format!("the name '{}' may only hold letters, digits, '.', '_' and '-'", args.name),
            "pass <app>-<job> as the name.",
        );
    }
    let Some(os) = step.var("RUNNER_OS").map(str::to_string) else {
        return step.fail("RUNNER_OS is not set.", "run this step in a runner job.");
    };
    if step.var("GITHUB_ENV").is_none() {
        return step.fail("GITHUB_ENV is not set.", "run this step in a runner job.");
    }
    // The folders to read and write are the workspace as given, made absolute; the text that goes into ci.toml and $GITHUB_ENV is
    // the canonical path for programs: plain, with `/` separators (paddock_env::winpath, never the verbatim `\\?\` form).
    let ws = match std::path::absolute(&args.workspace) {
        Ok(p) => p,
        Err(e) => {
            return step.fail(
                format!("the Cargo workspace {} cannot be read: {e}", args.workspace.display()),
                "pass the workspace folder.",
            );
        }
    };
    let ws_text = match canon(&args.workspace) {
        Ok(c) => match winpath::for_tools(&c, os_kind) {
            Ok(t) => t,
            Err(e) => return step.fail(e.to_string(), "use a workspace folder with a plain path."),
        },
        Err(e) => {
            return step.fail(
                format!("the Cargo workspace {} cannot be resolved: {e}", args.workspace.display()),
                "pass the workspace folder.",
            );
        }
    };
    let config = ws.join(".cargo").join("config.toml");
    let included = match there(std::fs::read_to_string(&config)) {
        There::Yes(text) => includes_ci_toml(&text),
        There::No => false,
        There::NotKnown(why) => {
            return step.fail(
                format!("{} cannot be read: {why}", config.display()),
                "make it a text file that the runner's user can read.",
            );
        }
    };
    if !included {
        return step.fail(
            format!(
                "{} must include the job's build folder: include = [{{ path = \"ci.toml\", optional = true }}]",
                config.display()
            ),
            "add that line to the workspace's .cargo/config.toml.",
        );
    }
    let ci_toml = ws.join(".cargo").join("ci.toml");
    let (dir, text) = if os == "Linux" {
        let dir = format!("{ws_text}/target");
        let text = ci_toml_text(None, &dir);
        (dir, text)
    } else {
        let kept = match step.isolation(&["path", "target", &args.name]) {
            Ok(p) => p,
            Err(e) => {
                step.say(e);
                return 1;
            }
        };
        // Cargo on Windows wants a native path; forward slashes work in cargo, Node and Git bash alike.
        let dir = if windows { kept.replace('\\', "/") } else { kept };
        let text = ci_toml_text(Some(&dir), &dir);
        (dir, text)
    };
    if dir.contains('\'') {
        return step.fail(
            format!("the build folder {dir} has a quote in its path"),
            "use a CI home (or a checkout) without a quote in its path.",
        );
    }
    if let Err(e) = write_file(&ci_toml, &text) {
        return step.fail(
            format!("cannot write {}: {e}", ci_toml.display()),
            "check the workspace's permissions.",
        );
    }
    if let Err(e) = step.append_to("GITHUB_ENV", &format!("PADDOCK_BUILD_FOLDER={dir}")) {
        return step.fail(e, "run this step in a runner job.");
    }
    // A host runner's folder outlives the job, the one case where incremental builds pay: the previous build is on disk. `ci setup-rust`
    // reads this declared variable (settings::PADDOCK_BUILD_FOLDER_KEPT) and turns cargo's incremental builds on (a release or rule 54 run excepted); a Linux container's
    // `target/` is new every run and sets nothing.
    if os != "Linux"
        && let Err(e) = step.append_to("GITHUB_ENV", &format!("{}=1", PADDOCK_BUILD_FOLDER_KEPT.name))
    {
        return step.fail(e, "run this step in a runner job.");
    }
    // Cargo marks what this job uses of the folder, so that the rest can go one day. Not in a release, which a plain cargo builds.
    if os != "Linux" && release_run(&EnvMap(env)).is_none() {
        let (name, value) = devkit_build_sweep::marks::VARIABLE;
        if let Err(e) = step.append_to("GITHUB_ENV", &format!("{name}={value}")) {
            return step.fail(e, "run this step in a runner job.");
        }
        // A missing file costs one line of the log, which then says so.
        if let Some(file) = began_file(&step)
            && let Err(why) = std::fs::write(&file, "")
        {
            step.warn(format!("{} cannot be written: {why}", file.display()));
        }
    }
    step.say(format!("build folder: {dir}"));
    0
}

fn write_file(p: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(p, text)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(include: bool) -> (tempfile::TempDir, PathBuf) {
        let d = crate::ci_host::canonical_tempdir();
        let ws = d.path().join("ws");
        std::fs::create_dir_all(ws.join(".cargo")).unwrap();
        std::fs::write(
            ws.join(".cargo/config.toml"),
            if include {
                "include = [{ path = \"ci.toml\", optional = true }]\n"
            } else {
                "[alias]\n"
            },
        )
        .unwrap();
        std::fs::write(ws.join(".cargo/ci.toml"), "# left by an earlier job\n").unwrap();
        std::fs::create_dir_all(d.path().join("home")).unwrap();
        (d, ws)
    }

    fn go(d: &Path, ws: &Path, os: &str, name: &str, slot: &str) -> (i32, String, String, Option<String>) {
        go_with(d, ws, os, name, slot, &[])
    }

    fn go_with(d: &Path, ws: &Path, os: &str, name: &str, slot: &str, more: &[(&str, &str)]) -> (i32, String, String, Option<String>) {
        let mut env: HashMap<String, String> = [
            ("RUNNER_OS", os.to_string()),
            ("HOME", d.join("home").display().to_string()),
            ("GITHUB_ENV", d.join("github-env").display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        env.extend(more.iter().map(|(k, v)| (k.to_string(), v.to_string())));
        if !slot.is_empty() {
            env.insert("PADDOCK_CI_SLOT".into(), slot.into());
        }
        let mut out = Vec::new();
        let code = run(
            &env,
            false,
            &Args {
                workspace: ws.to_path_buf(),
                name: name.into(),
            },
            &mut out,
        );
        let written = std::fs::read_to_string(d.join("github-env")).unwrap_or_default();
        let _ = std::fs::remove_file(d.join("github-env"));
        (
            code,
            String::from_utf8(out).unwrap(),
            written,
            std::fs::read_to_string(ws.join(".cargo/ci.toml")).ok(),
        )
    }

    #[test]
    fn a_host_job_builds_in_the_kept_folder_of_its_slot_through_the_included_ci_toml() {
        let (d, ws) = fixture(true);
        let (code, out, env, ci) = go(d.path(), &ws, "macOS", "spotter-rust", "s1");
        assert_eq!(code, 0, "{out}");
        let kept = format!(
            "{}/.paddock-ci/target-spotter-rust-s1",
            paddock_testkit::path::text(d.path().join("home"))
        );
        let canon = paddock_env::winpath::real(&d.path().join("home")).unwrap();
        let kept = if Path::new(&kept).try_exists().unwrap() {
            kept
        } else {
            format!("{}/.paddock-ci/target-spotter-rust-s1", paddock_testkit::path::text(&canon))
        };
        assert_eq!(
            ci.unwrap().split('\n').skip(1).collect::<Vec<_>>().join("\n"),
            format!("[build]\ntarget-dir = '{kept}'\n[target.'cfg(all())']\nrustflags = ['--remap-path-prefix={kept}=/paddock-target']\n"),
            "the remap names the slot's own folder and one fixed target, so two slots compile the same bytes"
        );
        assert_eq!(
            env,
            format!(
                "PADDOCK_BUILD_FOLDER={kept}\n{}=1\n__CARGO_TEST_CHANNEL_OVERRIDE_DO_NOT_USE_THIS=nightly\n",
                PADDOCK_BUILD_FOLDER_KEPT.name
            ),
            "a kept folder says so: incremental builds pay there, and cargo marks what it uses"
        );
        assert!(paddock_testkit::path::is_dir(Path::new(&kept)));
        assert_eq!(out, format!("build folder: {kept}\n"));
        let (_, _, env2, _) = go(d.path(), &ws, "macOS", "spotter-rust", "s2");
        assert!(
            env2.contains("/.paddock-ci/target-spotter-rust-s2\n"),
            "a concurrent job builds in its own slot: {env2}"
        );
    }

    /// The line of a job's log: the number, or why there is none; nothing where cargo sets no marks.
    #[test]
    fn a_job_says_what_it_used_of_its_kept_folder() {
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().join("target-a-s1");
        let line = |marks: bool| {
            let mut env = HashMap::from([
                ("PADDOCK_BUILD_FOLDER".to_string(), folder.display().to_string()),
                ("RUNNER_TEMP".to_string(), d.path().display().to_string()),
            ]);
            if marks {
                env.insert(devkit_build_sweep::marks::VARIABLE.0.into(), "nightly".into());
            }
            let mut out = Vec::new();
            used_line(&Step {
                env: &env,
                out: &mut out,
                windows: cfg!(windows),
                name: "t",
            })
        };
        assert_eq!(line(false), None);
        let said = line(true).unwrap();
        assert!(
            said.contains("is not measured: when this job began to use it is not known"),
            "{said}"
        );
        std::fs::write(d.path().join("build-folder-began"), "").unwrap();
        assert_eq!(
            line(true).unwrap(),
            "build folder target-a-s1: 0 units, 0 used by this job, 0 of them built by it"
        );
        let unit = folder.join("debug/build/a/0123456789abcdef/fingerprint");
        std::fs::create_dir_all(&unit).unwrap();
        for file in ["lib-a", "lib-a.json"] {
            std::fs::write(unit.join(file), "x").unwrap();
        }
        assert_eq!(
            line(true).unwrap(),
            "build folder target-a-s1: 1 units, 1 used by this job, 1 of them built by it"
        );
    }

    /// A job that finds units of earlier builds and marks none says so, whether it built something or not.
    #[test]
    fn a_job_without_a_mark_on_an_older_unit_says_what_that_can_mean() {
        let none = |units, used, built| said("t", &Count { units, used, built }).contains("No unit of an earlier build");
        assert!(none(5, 0, 0) && none(5, 2, 2));
        assert!(!none(5, 3, 2) && !none(5, 5, 0) && !none(2, 2, 2) && !none(0, 0, 0));
    }

    /// The first step of a job and its last one, one after the other: what the first leaves is what the last one needs.
    #[cfg(unix)]
    #[test]
    fn the_last_step_of_a_job_says_what_was_used_since_its_first() {
        let (d, ws) = fixture(true);
        let temp = d.path().display().to_string();
        let (code, out, written, _) = go_with(d.path(), &ws, "macOS", "dyno", "s1", &[("RUNNER_TEMP", &temp)]);
        assert_eq!(code, 0, "{out}");
        let mut env: HashMap<String, String> = written
            .lines()
            .filter_map(|l| l.split_once('='))
            .map(|(k, v)| (k.to_string(), v.to_string()))
            .collect();
        let unit = Path::new(&env[PADDOCK_BUILD_FOLDER.name]).join("debug/build/a/0123456789abcdef/fingerprint");
        std::fs::create_dir_all(&unit).unwrap();
        for file in ["lib-a", "lib-a.json"] {
            std::fs::write(unit.join(file), "x").unwrap();
        }
        // The step only looks for sccache here: without a server of the job's own it starts none.
        paddock_testkit::StandIn::new(d.path(), "sccache")
            .answers(paddock_testkit::Actions::new().exit(1))
            .install()
            .unwrap();
        env.extend([
            ("PATH".to_string(), temp.clone()),
            ("RUNNER_TEMP".to_string(), temp),
            ("PADDOCK_CGROUP_DIR".to_string(), d.path().join("no-cgroup").display().to_string()),
        ]);
        let mut out = Vec::new();
        assert_eq!(crate::ci_host::sccache_stats::run(&env, &mut out), 0);
        let out = String::from_utf8(out).unwrap();
        let line = "build folder target-dyno-s1: 1 units, 1 used by this job, 1 of them built by it\n";
        assert!(out.contains(line), "{out}");
    }

    /// What is released or signed is built by a plain stable cargo.
    #[test]
    fn a_release_in_a_kept_folder_does_not_open_cargos_unstable_options() {
        let (d, ws) = fixture(true);
        for release in [
            ("GITHUB_REF", "refs/tags/dyno-v1.0.0"),
            ("PADDOCK_TAG_REHEARSAL", "1"),
            ("PADDOCK_DEV_DOWNLOAD", "0"),
        ] {
            let (code, out, env, _) = go_with(d.path(), &ws, "macOS", "dyno", "s1", &[release]);
            assert_eq!(code, 0, "{out}");
            assert!(
                env.contains(PADDOCK_BUILD_FOLDER_KEPT.name) && !env.contains("__CARGO"),
                "{release:?}: {env}"
            );
        }
    }

    #[test]
    fn a_container_builds_in_target_and_its_ci_toml_holds_only_the_remap() {
        let (d, ws) = fixture(true);
        let (code, out, env, ci) = go(d.path(), &ws, "Linux", "x", "");
        assert_eq!(code, 0, "{out}");
        let canon = winpath::real_for_tools(&ws).unwrap();
        assert_eq!(env, format!("PADDOCK_BUILD_FOLDER={canon}/target\n"));
        assert_eq!(
            ci.unwrap().split('\n').skip(1).collect::<Vec<_>>().join("\n"),
            format!("[target.'cfg(all())']\nrustflags = ['--remap-path-prefix={canon}/target=/paddock-target']\n"),
            "no target-dir (cargo's default target/), the old file is replaced"
        );
    }

    #[test]
    fn a_config_that_does_not_include_ci_toml_and_bad_names_and_a_missing_slot_fail() {
        let (d, ws) = fixture(false);
        let (code, out, _, _) = go(d.path(), &ws, "macOS", "x", "s1");
        assert_eq!(code, 1);
        assert!(
            out.contains("::error::build-folder:") && out.contains("must include the job's build folder") && out.contains("Next step:"),
            "{out}"
        );
        let (d, ws) = fixture(true);
        assert_eq!(go(d.path(), &ws, "macOS", "a b", "s1").0, 1);
        let (code, out, _, _) = go(d.path(), &ws, "macOS", "x", "");
        assert_eq!(code, 1, "a host job without a slot could share a folder");
        assert!(out.contains("::error::job-isolation:"), "{out}");
    }

    #[test]
    fn the_include_line_is_found_only_as_the_scripts_pattern_has_it() {
        assert!(includes_ci_toml("[build]\ninclude = [{ path = \"ci.toml\", optional = true }]\n"));
        assert!(includes_ci_toml("include = [{path=\"ci.toml\",optional=true}]"));
        assert!(!includes_ci_toml("# include = [{ path = \"ci.toml\", optional = true }]"));
        assert!(!includes_ci_toml("include = [{ path = \"other.toml\", optional = true }]"));
    }

    #[test]
    fn a_verbatim_canonical_path_never_reaches_the_build_folder_text() {
        // Windows' `canonicalize` answers `\\?\C:\...`; any OS fakes it (a container leg builds in `<workspace>/target`).
        let (d, ws) = fixture(true);
        let env: HashMap<String, String> = [
            ("RUNNER_OS", "Linux".to_string()),
            ("HOME", d.path().join("home").display().to_string()),
            ("GITHUB_ENV", d.path().join("github-env").display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut out = Vec::new();
        let args = Args {
            workspace: ws,
            name: "x".into(),
        };
        let code = run_with(&env, true, &args, &mut out, &|_| Ok(PathBuf::from(r"\\?\C:\ci\ws")), Os::Windows);
        let out = String::from_utf8(out).unwrap();
        assert_eq!(code, 0, "{out}");
        assert_eq!(
            std::fs::read_to_string(d.path().join("github-env")).unwrap(),
            "PADDOCK_BUILD_FOLDER=C:/ci/ws/target\n"
        );
        assert_eq!(out, "build folder: C:/ci/ws/target\n");
    }

    #[test]
    fn a_workspace_whose_canonical_path_has_no_plain_spelling_is_one_error_line() {
        let (d, ws) = fixture(true);
        let env: HashMap<String, String> = [
            ("RUNNER_OS", "Linux".to_string()),
            ("GITHUB_ENV", d.path().join("e").display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect();
        let mut out = Vec::new();
        let args = Args {
            workspace: ws,
            name: "x".into(),
        };
        let code = run_with(
            &env,
            true,
            &args,
            &mut out,
            &|_| Ok(PathBuf::from(r"\\?\Volume{1234}\ws")),
            Os::Windows,
        );
        let out = String::from_utf8(out).unwrap();
        assert_eq!(code, 1);
        assert_eq!(out.lines().filter(|l| l.starts_with("::error::build-folder:")).count(), 1, "{out}");
        assert!(out.contains("Next step:"), "{out}");
    }

    /// A folder stands in the file's place, because no user can read that as a file.
    #[test]
    fn a_cargo_config_that_cannot_be_read_is_not_one_without_the_include() {
        let (d, ws) = fixture(true);
        std::fs::remove_file(ws.join(".cargo/config.toml")).unwrap();
        std::fs::create_dir(ws.join(".cargo/config.toml")).unwrap();
        let (code, out, _, _) = go(d.path(), &ws, "macOS", "spotter-rust", "s1");
        assert!(code != 0 && out.contains("config.toml cannot be read"), "{out}");
    }
}
