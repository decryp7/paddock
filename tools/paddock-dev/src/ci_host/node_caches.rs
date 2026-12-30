//! `dev ci node-caches`: npm's download cache kept between runs (the port of the `node-caches` action). On a host runner it lives in the
//! CI home's kept folders (job-isolation: `npm-<slot>`, the job slot's own). In a Linux container it is the job's own folder
//! `$RUNNER_TEMP/node-caches/npm`, and the action fills and keeps it through `actions/cache` (keyed by Node and the lockfile): no folder
//! of the runner's shared `/sccache` mount is written (ADR 0111).
//!
//! `npm_config_cache` goes to `$GITHUB_ENV` (a native path on Windows).

use super::Step;
use crate::ci_isolation::home;
use crate::safe_remove;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `dev ci node-caches` over the real machine.
pub fn run(env: &HashMap<String, String>, windows: bool, out: &mut dyn Write) -> i32 {
    let mut step = Step {
        env,
        out,
        windows,
        name: "node-caches",
    };
    let Some(os) = step.var("RUNNER_OS").map(str::to_string) else {
        return step.fail("RUNNER_OS is not set.", "run this step in a runner job.");
    };
    // A tag reads no cache a branch run could have written (rule 78, ADR 0085 section 4). It is
    // decided here so every caller of the action gets it, on every OS (the kept slot folders are what branch runs fill).
    if step.var("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/")) {
        return tag_run(&mut step);
    }
    let npm_cache = if os == "Linux" {
        let Some(temp) = step.var("RUNNER_TEMP").map(PathBuf::from) else {
            return step.fail("RUNNER_TEMP is not set.", "run this step in a runner job.");
        };
        let npm = temp.join("node-caches").join("npm");
        if let Err(e) = std::fs::create_dir_all(&npm) {
            return step.fail(
                format!("cannot create {}: {e}.", npm.display()),
                "check the free space of the job's temp folder.",
            );
        }
        // Printed and passed on in the one shared spelling (`winpath::for_tools`: `/` only, also on Windows, where `Path::join` adds `\`);
        // `$GITHUB_ENV` below gets the native form where the OS wants it.
        let os = home::os_of(windows);
        match paddock_env::winpath::for_tools(&npm, os) {
            Ok(text) => text,
            Err(e) => return step.fail(e.to_string(), "use a shorter RUNNER_TEMP."),
        }
    } else {
        // The host's kept folders (job-isolation): npm's cache is the job slot's own.
        match step.isolation(&["path", "npm"]) {
            Ok(p) => p,
            Err(e) => return isolation_failed(&mut step, &e),
        }
    };
    let shown = if windows { home::native(&npm_cache) } else { npm_cache.clone() };
    if let Err(e) = step.append_to("GITHUB_ENV", &format!("npm_config_cache={shown}")) {
        return step.fail(e, "run this step in a runner job.");
    }
    step.say(format!("node-caches: npm {npm_cache}"));
    // A container's folder is new; the action's own cache steps say what filled it.
    let kept = step
        .var("RUNNER_TEMP")
        .filter(|_| os != "Linux" && step.var(paddock_run::programs::RECORD_VAR) == Some("1"))
        .map(PathBuf::from);
    if let Some(temp) = &kept {
        // It costs the job nothing but this note.
        if let Err(why) = note_cache(temp, "npm", holds(Path::new(&npm_cache))) {
            eprintln!("node-caches: whether the npm cache was kept is not in the job's record: {why}");
        }
    }
    0
}

/// A tag run: npm's cache is a new folder of this run under the job's temp folder (so every package is downloaded and checked against
/// the lockfile's integrity).
fn tag_run(step: &mut Step<'_>) -> i32 {
    let Some(temp) = step.var("RUNNER_TEMP").map(PathBuf::from) else {
        return step.fail("RUNNER_TEMP is not set.", "run this step in a runner job.");
    };
    let run = step.var("GITHUB_RUN_ID").unwrap_or("local").to_string();
    let cache = temp.join(format!("npm-cache-tag-{run}"));
    let home_dir = step.var("HOME").or_else(|| step.var("USERPROFILE")).map(PathBuf::from);
    let cleared = match there(std::fs::symlink_metadata(&cache)) {
        There::Yes(_) => safe_remove::remove_under(&temp, &cache, home_dir.as_deref()).map_err(|e| e.to_string()),
        There::No => Ok(false),
        There::NotKnown(why) => Err(why.to_string()),
    };
    if let Err(e) = cleared {
        return step.fail(
            format!("cannot clear {}: {e}.", cache.display()),
            "remove that folder by hand, then re-run the job.",
        );
    }
    if let Err(e) = std::fs::create_dir_all(&cache) {
        return step.fail(
            format!("cannot create {}: {e}.", cache.display()),
            "check the free space of the job's temp folder.",
        );
    }
    let text = cache.display().to_string();
    let shown = if step.windows { home::native(&text) } else { text.clone() };
    if let Err(e) = step.append_to("GITHUB_ENV", &format!("npm_config_cache={shown}")) {
        return step.fail(e, "run this step in a runner job.");
    }
    step.say(format!("tag-node-caches: npm {text} (new, this run only)"));
    0
}

/// The isolation's own message is the cause; it already carries its next step.
fn isolation_failed(step: &mut Step<'_>, text: &str) -> i32 {
    step.say(text);
    1
}

/// The lines the job's cache steps wrote (`conformance/ci/cache-report.sh` and [`note_cache`]), beside the record.
pub const CACHES_FILE: &str = "cache-reports.txt";

/// Whether a kept folder holds more than the isolation's own marks, which begin with a dot and are in every one.
fn holds(folder: &Path) -> std::io::Result<bool> {
    let list = match there(std::fs::read_dir(folder)) {
        There::Yes(list) => list,
        There::No => return Ok(false),
        There::NotKnown(why) => return Err(why),
    };
    for entry in list {
        if !entry?.file_name().to_string_lossy().starts_with('.') {
            return Ok(true);
        }
    }
    Ok(false)
}

/// Notes what a kept folder of this machine held when a step came to it, for the job's record, which shows any outcome it does not know as not
/// measured. `temp`: the job's temp folder.
pub fn note_cache(temp: &Path, name: &str, held: std::io::Result<bool>) -> std::io::Result<()> {
    use std::io::Write as _;
    let dir = temp.join(super::sccache_stats::METRICS_DIR);
    let outcome = match held {
        Ok(true) => "exact",
        Ok(false) => "miss",
        Err(why) => {
            eprintln!("node-caches: what the kept {name} cache holds is not known: {why}");
            "unread"
        }
    };
    let line = format!("cache-report: name={name} outcome={outcome} saved=n/a key=kept-folder\n");
    std::fs::create_dir_all(&dir)?;
    let mut file = std::fs::OpenOptions::new().append(true).create(true).open(dir.join(CACHES_FILE))?;
    file.write_all(line.as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_env::Os;

    fn env_in(dir: &Path, os: &str) -> HashMap<String, String> {
        [
            ("RUNNER_OS", os.to_string()),
            ("PADDOCK_CI_SLOT", "s1".into()),
            ("HOME", dir.join("home").display().to_string()),
            ("GITHUB_ENV", dir.join("github-env").display().to_string()),
            ("PADDOCK_CI_MOUNT", dir.join("no-mount").display().to_string()),
        ]
        .into_iter()
        .map(|(k, v)| (k.to_string(), v))
        .collect()
    }

    /// A kept folder that cannot be read (here a file stands in its place) is no empty one.
    #[test]
    fn a_kept_folder_that_cannot_be_read_is_no_miss() {
        let d = tempfile::tempdir().unwrap();
        let at = |name: &str| d.path().join(name);
        std::fs::create_dir_all(at("marked/.slot")).unwrap();
        std::fs::create_dir_all(at("full/_cacache")).unwrap();
        std::fs::write(at("file"), "").unwrap();
        for name in ["none", "marked", "full", "file"] {
            note_cache(d.path(), name, holds(&at(name))).unwrap();
        }
        let said = std::fs::read_to_string(at(super::super::sccache_stats::METRICS_DIR).join(CACHES_FILE)).unwrap();
        let outcomes: Vec<&str> = said.lines().filter_map(|l| l.split(' ').nth(2)).collect();
        assert_eq!(outcomes, ["outcome=miss", "outcome=miss", "outcome=exact", "outcome=unread"]);
    }

    fn go(env: &HashMap<String, String>, win: bool) -> (i32, String) {
        let mut out = Vec::new();
        let code = run(env, win, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    fn setup() -> (tempfile::TempDir, HashMap<String, String>) {
        let d = crate::ci_host::canonical_tempdir();
        std::fs::create_dir_all(d.path().join("home")).unwrap();
        let env = env_in(d.path(), "macOS");
        (d, env)
    }

    /// A link whose target is gone is there all the same: `exists()` said no, and it stayed in the way of the new folder.
    #[cfg(unix)]
    #[test]
    fn a_tag_run_clears_an_old_cache_whatever_it_is() {
        let (d, mut env) = setup();
        env.insert("GITHUB_REF".into(), "refs/tags/debrief-v1.0.0".into());
        env.insert("RUNNER_TEMP".into(), d.path().join("tmp").display().to_string());
        env.insert("GITHUB_RUN_ID".into(), "77".into());
        std::fs::create_dir_all(d.path().join("tmp")).unwrap();
        let cache = d.path().join("tmp/npm-cache-tag-77");
        std::os::unix::fs::symlink("not-there", &cache).unwrap();
        let (code, out) = go(&env, false);
        assert_eq!(code, 0, "{out}");
        assert!(cache.symlink_metadata().unwrap().is_dir());
    }

    #[test]
    fn a_tag_run_gets_a_fresh_npm_folder_on_any_os() {
        for (os, win) in [("macOS", false), ("Linux", false), ("Windows", true)] {
            let (d, mut env) = setup();
            env.insert("RUNNER_OS".into(), os.into());
            env.insert("GITHUB_REF".into(), "refs/tags/debrief-v1.0.0".into());
            env.insert("RUNNER_TEMP".into(), d.path().join("tmp").display().to_string());
            env.insert("GITHUB_RUN_ID".into(), "77".into());
            let (code, out) = go(&env, win);
            assert_eq!(code, 0, "{os}: {out}");
            let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
            assert!(written.contains("npm-cache-tag-77"), "{os}: {written}");
            assert!(!written.contains(".paddock-ci"), "{os}: no slot folder: {written}");
            assert!(paddock_testkit::path::is_dir(d.path().join("tmp/npm-cache-tag-77")), "{os}");
        }
    }

    #[test]
    fn a_host_keeps_npm_in_its_slots_folder() {
        let (d, env) = setup();
        let (code, out) = go(&env, false);
        assert_eq!(code, 0, "{out}");
        let kept_text = paddock_testkit::path::text(d.path().join("home/.paddock-ci"));
        let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
        assert_eq!(written, format!("npm_config_cache={kept_text}/npm-s1\n"));
        assert!(out.contains(&format!("node-caches: npm {kept_text}/npm-s1")), "{out}");
    }

    /// A job that is recorded keeps what its slot's folder held; any other keeps nothing.
    #[test]
    fn a_recorded_job_notes_what_the_slots_folder_held() {
        let (d, mut env) = setup();
        env.insert("RUNNER_TEMP".into(), d.path().join("temp").display().to_string());
        let notes = d
            .path()
            .join("temp")
            .join(crate::ci_host::sccache_stats::METRICS_DIR)
            .join(CACHES_FILE);
        go(&env, false);
        assert!(!notes.try_exists().unwrap());
        env.insert(paddock_run::programs::RECORD_VAR.into(), "1".into());
        std::fs::create_dir_all(d.path().join("home/.paddock-ci/npm-s1/_cacache")).unwrap();
        go(&env, false);
        let said = std::fs::read_to_string(notes).unwrap();
        let (reports, unread) = crate::ci_runs::cache_audit::parse(&said);
        let of: Vec<_> = reports.iter().map(|r| (r.name.as_str(), r.outcome.as_str())).collect();
        assert_eq!((of, unread.len()), (vec![("npm", "exact")], 0));
    }

    #[test]
    fn a_containers_folder_is_printed_in_the_one_tools_spelling() {
        // `Path::join` on Windows gave `C:/x/temp\\node-caches\\npm` (run 8495, job 43574): the shared spelling for anything printed is
        // `winpath::for_tools`, tested here for the Windows rules on any OS.
        let joined = Path::new(r"C:/x/temp").join("node-caches").join("npm");
        let spelled = |p: &Path| paddock_env::winpath::for_tools(p, Os::Windows).unwrap();
        assert_eq!(spelled(Path::new(r"C:/x/temp\node-caches\npm")), "C:/x/temp/node-caches/npm");
        assert_eq!(spelled(&Path::new(r"C:\x\temp").join("node-caches")), "C:/x/temp/node-caches");
        assert_eq!(spelled(&joined), "C:/x/temp/node-caches/npm");
    }

    #[test]
    fn a_container_keeps_npms_cache_in_the_jobs_own_temp_folder_never_on_the_mount() {
        let (d, mut env) = setup();
        env.insert("RUNNER_OS".into(), "Linux".into());
        env.insert("RUNNER_TEMP".into(), d.path().join("temp").display().to_string());
        // The runner's old mount exists and is writable: it is not used (ADR 0111).
        let mount = d.path().join("no-mount");
        std::fs::create_dir(&mount).unwrap();
        let (code, out) = go(&env, false);
        assert_eq!(code, 0, "{out}");
        let npm = d.path().join("temp").join("node-caches").join("npm");
        assert_eq!(
            std::fs::read_to_string(d.path().join("github-env")).unwrap(),
            format!("npm_config_cache={}\n", npm.display())
        );
        assert_eq!(std::fs::read_dir(&mount).unwrap().count(), 0, "nothing is written to the mount");
        env.remove("RUNNER_TEMP");
        let (code, out) = go(&env, false);
        assert_eq!(code, 1);
        assert!(out.contains("::error::node-caches: RUNNER_TEMP is not set"), "{out}");
    }

    #[test]
    fn windows_writes_native_paths_and_a_missing_slot_fails_with_the_isolations_message() {
        let (d, mut env) = setup();
        let (code, _) = go(&env, true);
        assert_eq!(code, 0);
        let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
        #[cfg(windows)]
        assert!(written.contains('\\'), "{written}");
        #[cfg(not(windows))]
        assert!(written.starts_with("npm_config_cache="), "{written}");
        env.remove("PADDOCK_CI_SLOT");
        let (code, out) = go(&env, false);
        assert_eq!(code, 1);
        assert!(out.contains("::error::job-isolation:"), "{out}");
    }

    /// Nothing can look at a path with a zero byte in it.
    #[test]
    fn a_tag_run_does_not_go_on_beside_a_cache_it_cannot_look_at() {
        let (_d, mut env) = setup();
        env.insert("GITHUB_REF".into(), "refs/tags/debrief-v1.0.0".into());
        env.insert("GITHUB_RUN_ID".into(), "77".into());
        env.insert("RUNNER_TEMP".into(), "a\0b".into());
        let (code, out) = go(&env, false);
        assert!(code != 0 && out.contains("cannot clear"), "the npm folder: {out}");
    }
}
