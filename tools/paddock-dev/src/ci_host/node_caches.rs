//! `dev ci node-caches`: npm's download cache and the Angular build cache kept between runs (the port of the `node-caches`
//! action). On a host runner they live in the CI home's kept folders (job-isolation: `npm-<slot>` and `angular/<name>-<slot>`, the
//! job slot's own). In a Linux container they are the job's own folders under `$RUNNER_TEMP/node-caches` (`npm/` and
//! `angular/`), and the action fills and keeps them through `actions/cache` (keyed by Node, the lockfile and the app sources):
//! no folder of the runner's shared `/sccache` mount is written (ADR 0111).
//!
//! `npm_config_cache` goes to `$GITHUB_ENV` (a native path on Windows). The Angular cache folder of the workspace
//! (`<workspace>/<angular-dir>/.angular/cache`, turned on in CI by `angular.json`'s `cli.cache.environment: all`) becomes a link
//! (a junction on Windows) to the kept one, so two builds never write one cache at once. The workspace is `PADDOCK_WORKSPACE` (the
//! kept clone of a host job), else `GITHUB_WORKSPACE`.

use super::links::{Links, OsLinks};
use super::{Step, folder_name};
use crate::ci_isolation::home;
use crate::safe_remove;
use clap::Args as ClapArgs;
use paddock_ci_config::settings::PADDOCK_WORKSPACE;
use paddock_env::{There, there};
use std::collections::HashMap;
use std::io::Write;
use std::path::{Path, PathBuf};

/// `dev ci node-caches`.
#[derive(ClapArgs, Debug)]
pub struct NodeCachesArgs {
    /// The Angular workspace whose `.angular/cache` is kept (relative to the checkout); empty keeps only the npm cache.
    #[arg(long, default_value = "")]
    pub angular_dir: String,
    /// The Angular cache's folder: one per job (and per matrix shard); on a host the job's slot is appended.
    #[arg(long)]
    pub name: String,
}

/// The short name the CLI uses.
pub type Args = NodeCachesArgs;

/// The command over the real machine.
pub fn run(env: &HashMap<String, String>, windows: bool, args: &Args, out: &mut dyn Write) -> i32 {
    run_with(env, windows, args, &OsLinks { env, windows }, out)
}

/// The command over an explicit link maker (tests).
pub fn run_with(env: &HashMap<String, String>, windows: bool, args: &Args, links: &dyn Links, out: &mut dyn Write) -> i32 {
    let mut step = Step {
        env,
        out,
        windows,
        name: "node-caches",
    };
    let Some(os) = step.var("RUNNER_OS").map(str::to_string) else {
        return step.fail("RUNNER_OS is not set.", "run this step in a runner job.");
    };
    // A tag reads no cache a branch run could have written (rule 78, ADR 0085 section 4): the same as `conformance/ci/tag-node-caches.sh`,
    // here so every caller of the action gets it, on every OS (the kept slot folders are what branch runs fill).
    if step.var("GITHUB_REF").is_some_and(|r| r.starts_with("refs/tags/")) {
        return tag_run(&mut step, args);
    }
    let folder = folder_name(&args.name);
    let want_angular = !args.angular_dir.is_empty();
    let (npm_cache, ng_cache): (String, String);
    if os == "Linux" {
        let Some(temp) = step.var("RUNNER_TEMP").map(PathBuf::from) else {
            return step.fail("RUNNER_TEMP is not set.", "run this step in a runner job.");
        };
        let base = temp.join("node-caches");
        let npm = base.join("npm");
        if let Err(e) = std::fs::create_dir_all(&npm) {
            return step.fail(
                format!("cannot create {}: {e}.", npm.display()),
                "check the free space of the job's temp folder.",
            );
        }
        // Printed and passed on in the one shared spelling (`winpath::for_tools`: `/` only, also on Windows, where `Path::join` adds `\`);
        // `$GITHUB_ENV` below gets the native form where the OS wants it.
        let os = home::os_of(windows);
        let plain = |p: &Path| paddock_env::winpath::for_tools(p, os).map_err(|e| e.to_string());
        let (npm_text, ng_text) = match (plain(&npm), plain(&base.join("angular"))) {
            (Ok(n), Ok(a)) => (n, a),
            (Err(e), _) | (_, Err(e)) => return step.fail(e, "use a shorter RUNNER_TEMP."),
        };
        npm_cache = npm_text;
        // One per job already (the folder is the job's own), so the action names it without the job's name.
        ng_cache = ng_text;
    } else {
        // The host's kept folders (job-isolation): npm's cache and the Angular cache are the job slot's own.
        npm_cache = match step.isolation(&["path", "npm"]) {
            Ok(p) => p,
            Err(e) => return isolation_failed(&mut step, &e),
        };
        ng_cache = if want_angular {
            match step.isolation(&["path", "angular", &folder]) {
                Ok(p) => p,
                Err(e) => return isolation_failed(&mut step, &e),
            }
        } else {
            String::new()
        };
    }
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
    let note = |name: &str, folder: &str| {
        if let Some(temp) = &kept {
            let noted = note_cache(temp, name, holds(Path::new(folder)));
            // It costs the job nothing but this note.
            if let Err(why) = noted {
                eprintln!("node-caches: whether the {name} cache was kept is not in the job's record: {why}");
            }
        }
    };
    note("npm", &npm_cache);
    if !want_angular {
        return 0;
    }
    // The tree of a host job is the kept clone (PADDOCK_WORKSPACE); on Windows the work folder is only the bootstrap checkout.
    let Some(ws) = step
        .var(PADDOCK_WORKSPACE.name)
        .or_else(|| step.var("GITHUB_WORKSPACE"))
        .map(PathBuf::from)
    else {
        return step.fail(
            "neither PADDOCK_WORKSPACE nor GITHUB_WORKSPACE is set.",
            "run this step in a runner job.",
        );
    };
    let angular = ws.join(&args.angular_dir).join(".angular");
    if let Err(e) = std::fs::create_dir_all(&ng_cache).and_then(|()| std::fs::create_dir_all(&angular)) {
        return step.fail(
            format!("cannot create the Angular cache folders: {e}."),
            "check the CI home's permissions and free space.",
        );
    }
    // angular.json turns the cache on in CI too; its folder is a link to the kept one.
    let link = angular.join("cache");
    let home_dir = step.var("HOME").or_else(|| step.var("USERPROFILE")).map(PathBuf::from);
    if let Err(e) = safe_remove::remove_under(&angular, &link, home_dir.as_deref()) {
        return step.fail(
            format!("cannot clear {}: {e}.", link.display()),
            "remove that folder by hand, then re-run the job.",
        );
    }
    note("Angular", &ng_cache);
    if let Err(e) = links.link_dir(Path::new(&ng_cache), &link) {
        return step.fail(
            format!("cannot link {} to {ng_cache}: {e}.", link.display()),
            "check that the runner may create links there.",
        );
    }
    step.say(format!("node-caches: Angular {} -> {ng_cache}", link.display()));
    0
}

/// A tag run: npm's cache is a new folder of this run under the job's temp folder (so every package is downloaded and checked against
/// the lockfile's integrity) and no kept Angular cache is linked; one an earlier run left in a kept checkout is removed as a link.
fn tag_run(step: &mut Step<'_>, args: &Args) -> i32 {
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
    if args.angular_dir.is_empty() {
        return 0;
    }
    let Some(ws) = step
        .var(PADDOCK_WORKSPACE.name)
        .or_else(|| step.var("GITHUB_WORKSPACE"))
        .map(PathBuf::from)
    else {
        return step.fail(
            "neither PADDOCK_WORKSPACE nor GITHUB_WORKSPACE is set.",
            "run this step in a runner job.",
        );
    };
    let angular = ws.join(&args.angular_dir).join(".angular");
    let link = angular.join("cache");
    let found = match there(std::fs::symlink_metadata(&link)) {
        There::Yes(meta) => Some(meta),
        There::No => None,
        There::NotKnown(why) => {
            return step.fail(
                format!("whether {} is there is not known: {why}.", link.display()),
                "look at it on this runner; a tag must not read a kept Angular cache.",
            );
        }
    };
    if let Some(meta) = found {
        let was_link = meta.file_type().is_symlink();
        // As the shell twin names it: relative to the workspace.
        let shown_link = format!("{}/.angular/cache", args.angular_dir);
        if let Err(e) = safe_remove::remove_under(&angular, &link, home_dir.as_deref()) {
            return step.fail(
                format!("cannot remove {}: {e}.", link.display()),
                "remove it by hand on this runner; a tag must not read a kept Angular cache.",
            );
        }
        step.say(if was_link {
            format!("tag-node-caches: removed the link {shown_link} (the kept Angular cache is not read)")
        } else {
            format!("tag-node-caches: removed {shown_link} (the build writes a new Angular cache)")
        });
    }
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
    use super::super::links::fake::RecordingLinks;
    use super::*;
    use paddock_env::Os;

    fn env_in(dir: &Path, os: &str) -> HashMap<String, String> {
        [
            ("RUNNER_OS", os.to_string()),
            ("PADDOCK_CI_SLOT", "s1".into()),
            ("HOME", dir.join("home").display().to_string()),
            ("GITHUB_WORKSPACE", dir.join("ws").display().to_string()),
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

    fn go(env: &HashMap<String, String>, win: bool, angular: &str, links: &dyn Links) -> (i32, String) {
        let mut out = Vec::new();
        let args = Args {
            angular_dir: angular.into(),
            name: "e2e/1".into(),
        };
        let code = run_with(env, win, &args, links, &mut out);
        (code, String::from_utf8(out).unwrap())
    }

    /// `rel` (written with `/`) below `base`, spelled as the code under test joins it: component by component, so the separators
    /// are the OS's own (`format!("{}/..", base.display())` mixes `\` and `/` on Windows).
    fn under(base: &Path, rel: &str) -> String {
        rel.split('/')
            .fold(base.to_path_buf(), |p, part| p.join(part))
            .display()
            .to_string()
    }

    fn setup() -> (tempfile::TempDir, HashMap<String, String>) {
        let d = crate::ci_host::canonical_tempdir();
        std::fs::create_dir_all(d.path().join("home")).unwrap();
        std::fs::create_dir_all(d.path().join("ws/ui/.angular/cache")).unwrap();
        std::fs::write(d.path().join("ws/ui/.angular/cache/stale"), "").unwrap();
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
        let (code, out) = go(&env, false, "", &RecordingLinks::default());
        assert_eq!(code, 0, "{out}");
        assert!(cache.symlink_metadata().unwrap().is_dir());
    }

    #[test]
    fn a_tag_run_gets_a_fresh_npm_folder_and_no_kept_angular_link_on_any_os() {
        for (os, win) in [("macOS", false), ("Linux", false), ("Windows", true)] {
            let (d, mut env) = setup();
            env.insert("RUNNER_OS".into(), os.into());
            env.insert("GITHUB_REF".into(), "refs/tags/debrief-v1.0.0".into());
            env.insert("RUNNER_TEMP".into(), d.path().join("tmp").display().to_string());
            env.insert("GITHUB_RUN_ID".into(), "77".into());
            // What a branch run left: the workspace's Angular cache is a link to a kept folder.
            let kept = d.path().join("kept-angular");
            std::fs::create_dir_all(&kept).unwrap();
            std::fs::create_dir_all(d.path().join("ws/tagged/.angular")).unwrap();
            #[cfg(unix)]
            std::os::unix::fs::symlink(&kept, d.path().join("ws/tagged/.angular/cache")).unwrap();
            #[cfg(not(unix))]
            std::fs::create_dir_all(d.path().join("ws/tagged/.angular/cache")).unwrap();
            let links = RecordingLinks::default();
            let (code, out) = go(&env, win, "tagged", &links);
            assert_eq!(code, 0, "{os}: {out}");
            let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
            assert!(written.contains("npm-cache-tag-77"), "{os}: {written}");
            assert!(!written.contains(".paddock-ci"), "{os}: no slot folder: {written}");
            assert!(paddock_testkit::path::is_dir(d.path().join("tmp/npm-cache-tag-77")), "{os}");
            assert!(
                std::fs::symlink_metadata(d.path().join("ws/tagged/.angular/cache")).is_err(),
                "{os}: the kept link is gone"
            );
            assert!(
                paddock_testkit::path::is_dir(&kept),
                "{os}: what the link pointed at is never touched"
            );
            assert!(links.made.lock().unwrap().is_empty(), "{os}: nothing is linked on a tag");
        }
    }

    #[test]
    fn a_host_keeps_npm_and_the_angular_cache_in_its_slots_folders_and_links_the_workspace_cache() {
        let (d, env) = setup();
        let links = RecordingLinks::default();
        let (code, out) = go(&env, false, "ui", &links);
        assert_eq!(code, 0, "{out}");
        let kept = d.path().join("home/.paddock-ci");
        let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
        let kept_text = paddock_testkit::path::text(&kept);
        assert_eq!(written, format!("npm_config_cache={kept_text}/npm-s1\n"));
        let ng = format!("{kept_text}/angular/e2e_1-s1");
        assert!(paddock_testkit::path::is_dir(Path::new(&ng)), "the kept Angular folder exists");
        assert!(
            !d.path().join("ws/ui/.angular/cache").try_exists().unwrap(),
            "the stale cache of the workspace is gone"
        );
        assert_eq!(
            links.made.lock().unwrap().as_slice(),
            [(ng.clone(), under(d.path(), "ws/ui/.angular/cache"))]
        );
        assert!(out.contains(&format!("node-caches: npm {kept_text}/npm-s1")), "{out}");
        assert!(
            out.contains(&format!("node-caches: Angular {} -> {ng}", under(d.path(), "ws/ui/.angular/cache"))),
            "{out}"
        );
    }

    /// A job that is recorded keeps what its slot's folders held; any other keeps nothing.
    #[test]
    fn a_recorded_job_notes_what_the_slots_folders_held() {
        let (d, mut env) = setup();
        env.insert("RUNNER_TEMP".into(), d.path().join("temp").display().to_string());
        let notes = d
            .path()
            .join("temp")
            .join(crate::ci_host::sccache_stats::METRICS_DIR)
            .join(CACHES_FILE);
        go(&env, false, "ui", &RecordingLinks::default());
        assert!(!notes.try_exists().unwrap());
        env.insert(paddock_run::programs::RECORD_VAR.into(), "1".into());
        std::fs::create_dir_all(d.path().join("home/.paddock-ci/npm-s1/_cacache")).unwrap();
        go(&env, false, "ui", &RecordingLinks::default());
        let said = std::fs::read_to_string(notes).unwrap();
        let (reports, unread) = crate::ci_runs::cache_audit::parse(&said);
        let of: Vec<_> = reports.iter().map(|r| (r.name.as_str(), r.outcome.as_str())).collect();
        assert_eq!((of, unread.len()), (vec![("npm", "exact"), ("Angular", "miss")], 0));
    }

    #[test]
    fn without_an_angular_dir_only_npm_is_kept() {
        let (d, env) = setup();
        let links = RecordingLinks::default();
        let (code, _) = go(&env, false, "", &links);
        assert_eq!(code, 0);
        assert!(links.made.lock().unwrap().is_empty());
        assert!(
            d.path().join("ws/ui/.angular/cache/stale").try_exists().unwrap(),
            "the workspace is not touched"
        );
        assert!(!d.path().join("home/.paddock-ci/angular").try_exists().unwrap());
    }

    #[test]
    fn the_kept_clone_of_a_host_job_is_the_workspace_when_there_is_one() {
        let (d, mut env) = setup();
        std::fs::create_dir_all(d.path().join("clone/ui")).unwrap();
        env.insert("PADDOCK_WORKSPACE".into(), d.path().join("clone").display().to_string());
        let links = RecordingLinks::default();
        let (code, _) = go(&env, false, "ui", &links);
        assert_eq!(code, 0);
        assert_eq!(links.made.lock().unwrap()[0].1, under(d.path(), "clone/ui/.angular/cache"));
    }

    #[test]
    fn a_containers_folders_are_printed_in_the_one_tools_spelling() {
        // `Path::join` on Windows gave `C:/x/temp\\node-caches\\npm` (run 8495, job 43574): the shared spelling for anything printed is
        // `winpath::for_tools`, tested here for the Windows rules on any OS.
        let joined = Path::new(r"C:/x/temp").join("node-caches").join("npm");
        let spelled = |p: &Path| paddock_env::winpath::for_tools(p, Os::Windows).unwrap();
        assert_eq!(spelled(Path::new(r"C:/x/temp\node-caches\npm")), "C:/x/temp/node-caches/npm");
        assert_eq!(spelled(&Path::new(r"C:\x\temp").join("node-caches")), "C:/x/temp/node-caches");
        assert_eq!(spelled(&joined), "C:/x/temp/node-caches/npm");
    }

    #[test]
    fn a_container_keeps_both_caches_in_the_jobs_own_temp_folder_never_on_the_mount() {
        let (d, mut env) = setup();
        env.insert("RUNNER_OS".into(), "Linux".into());
        env.insert("RUNNER_TEMP".into(), d.path().join("temp").display().to_string());
        // The runner's old mount exists and is writable: it is not used (ADR 0111).
        let mount = d.path().join("no-mount");
        std::fs::create_dir(&mount).unwrap();
        let links = RecordingLinks::default();
        let (code, out) = go(&env, false, "ui", &links);
        assert_eq!(code, 0, "{out}");
        let base = d.path().join("temp").join("node-caches");
        assert_eq!(
            std::fs::read_to_string(d.path().join("github-env")).unwrap(),
            format!("npm_config_cache={}\n", base.join("npm").display())
        );
        assert_eq!(links.made.lock().unwrap()[0].0, under(&base, "angular"));
        assert_eq!(std::fs::read_dir(&mount).unwrap().count(), 0, "nothing is written to the mount");
        env.remove("RUNNER_TEMP");
        let (code, out) = go(&env, false, "ui", &links);
        assert_eq!(code, 1);
        assert!(out.contains("::error::node-caches: RUNNER_TEMP is not set"), "{out}");
    }

    #[test]
    fn windows_writes_native_paths_and_a_missing_slot_fails_with_the_isolations_message() {
        let (d, mut env) = setup();
        let links = RecordingLinks::default();
        let (code, _) = go(&env, true, "", &links);
        assert_eq!(code, 0);
        let written = std::fs::read_to_string(d.path().join("github-env")).unwrap();
        #[cfg(windows)]
        assert!(written.contains('\\'), "{written}");
        #[cfg(not(windows))]
        assert!(written.starts_with("npm_config_cache="), "{written}");
        env.remove("PADDOCK_CI_SLOT");
        let (code, out) = go(&env, false, "", &links);
        assert_eq!(code, 1);
        assert!(out.contains("::error::job-isolation:"), "{out}");
    }

    /// Nothing can look at a path with a zero byte in it: it may be the link to a kept cache.
    #[test]
    fn a_tag_run_does_not_go_on_beside_a_cache_it_cannot_look_at() {
        let (d, mut env) = setup();
        env.insert("GITHUB_REF".into(), "refs/tags/debrief-v1.0.0".into());
        env.insert("RUNNER_TEMP".into(), d.path().join("tmp").display().to_string());
        env.insert("GITHUB_RUN_ID".into(), "77".into());
        let (code, out) = go(&env, false, "a\0b", &RecordingLinks::default());
        assert!(code != 0 && out.contains("is there is not known"), "{out}");
        env.insert("RUNNER_TEMP".into(), "a\0b".into());
        let (code, out) = go(&env, false, "", &RecordingLinks::default());
        assert!(code != 0 && out.contains("cannot clear"), "the npm folder: {out}");
    }
}
