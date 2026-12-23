//! The job's own temp folder and socket folder (`job-tmpdir.sh`): the one implementation. The `job-tmpdir` action runs it in a job
//! without job-isolation (a Linux container); job-isolation's `acquire` and `release` run it on the host runners.
//!
//! `setup` writes `PADDOCK_JOB_TEMP` and `TMPDIR` (`TMP` and `TEMP` on Windows) = the runner's per-job folder, which the runner deletes
//! after the job; on Unix also `PADDOCK_SOCKET_BASE`, a short private folder (`<root>/pd-XXXXXXXX`, mode 700, its `.owner` naming the
//! job's folder) for sockets whose path in the temp folder would be too long. On macOS, when the runner's work folder is on an external
//! volume the folder is `$PADDOCK_INTERNAL_TMP_ROOT` (default `~/gitea-runner/tmp`)`/<the runner's job hash>` on the internal disk instead
//! (TCC, Removable Volumes). `remove` removes the socket folder and the internal job folder; `sweep` removes `pd-*` folders whose owner
//! folder is gone and internal job folders whose runner folder is gone. The folder check: a real folder, owned by this user, directly
//! under the root and named `pd-*`; anything else fails. `PADDOCK_SOCKET_ROOT` replaces `/tmp` in tests.

use super::home::job_temp;
use super::{Ctx, R, Sinks, Stop};
use paddock_ci_config::settings::{PADDOCK_INTERNAL_TMP_ROOT, PADDOCK_JOB_TEMP, PADDOCK_SOCKET_BASE, PADDOCK_SOCKET_ROOT};
use std::io::Write;
use std::path::Path;

/// What Git's bash on a Windows host holds as `/tmp` (`cygpath -w /tmp`), asked once, bounded. `None` when bash cannot be asked.
fn bash_tmp() -> Option<String> {
    let mut cmd = paddock_proc::command(Path::new("bash"));
    cmd.args(["-c", "cygpath -w /tmp"]);
    let out = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(std::time::Duration::from_secs(20))).ok()?;
    let line = String::from_utf8_lossy(&out.stdout).lines().next()?.trim().to_string();
    (!line.is_empty()).then_some(line)
}

/// The line to print about Git bash's `/tmp` on a Windows host, if any (run 11848, ER-27). Git's bash keeps one `/tmp` for every bash of the
/// user's session, taken from the first job that started a bash; the runner deletes that job's folder when the job ends, and then every
/// bash of the jobs still running prints `could not find /tmp, please create!`, also into the data of a test that reads `2>&1`.
/// `mount` cannot change it (measured on the runner: "Operation not permitted"), so the line names the folder and the next step.
fn bash_tmp_note(bash_tmp: Option<&str>, exists: bool, job_tmp: &str) -> Option<String> {
    let norm = |p: &str| p.replace('\\', "/").trim_end_matches('/').to_lowercase();
    let t = bash_tmp?;
    if norm(t) == norm(job_tmp) {
        return None;
    }
    Some(if exists {
        format!(
            "job-tmpdir: Git bash's /tmp is {t}, the folder of another job, not {job_tmp}; it goes with that job and every bash still running here then prints \"could not find /tmp\""
        )
    } else {
        format!(
            "::warning::job-tmpdir: Git bash's /tmp is {t}, which does not exist (the folder of a job that ended), so every bash here prints \"bash.exe: warning: could not find /tmp, please create!\" (run 11848). \
             Next step: give Git bash a stable /tmp on this runner with one line in its etc\\fstab, `<a folder that stays> /tmp ntfs binary,noacl,posix=0 0 0`; `mount` cannot do it"
        )
    })
}

fn die(msg: impl AsRef<str>) -> Stop {
    Stop::die_as("job-tmpdir", msg)
}

fn socket_root(ctx: &Ctx) -> String {
    let r = ctx.get(PADDOCK_SOCKET_ROOT.name).unwrap_or("/tmp");
    r.strip_suffix('/').unwrap_or(r).to_string()
}

fn internal_root(ctx: &Ctx) -> String {
    let r = match ctx.get(PADDOCK_INTERNAL_TMP_ROOT.name) {
        Some(r) => r.to_string(),
        None => format!("{}/gitea-runner/tmp", ctx.get("HOME").unwrap_or("/tmp")),
    };
    r.trim_end_matches('/').to_string()
}

/// The user id of this process (`id -u`: no `unsafe` needed).
#[cfg(unix)]
fn my_uid() -> Option<u32> {
    static UID: std::sync::OnceLock<Option<u32>> = std::sync::OnceLock::new();
    *UID.get_or_init(|| {
        let out = paddock_proc::command("id").arg("-u").output().ok()?;
        if !out.status.success() {
            eprintln!(
                "::warning::tmpdir: `id -u` failed ({}): {}. The folder's owner is then not checked.",
                out.status,
                String::from_utf8_lossy(&out.stderr).trim()
            );
            return None;
        }
        String::from_utf8_lossy(&out.stdout).trim().parse().ok()
    })
}

fn owned_by_me(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        my_uid().is_some_and(|u| u == meta.uid())
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// A folder of this mechanism that may be used or removed: a real folder (not a link) of this user, directly under the root, `pd-*`.
fn ours(ctx: &Ctx, b: &str) -> bool {
    if b.is_empty() {
        return false;
    }
    let Ok(meta) = std::fs::symlink_metadata(b) else { return false };
    if !meta.is_dir() || !owned_by_me(&meta) {
        return false;
    }
    let root = socket_root(ctx);
    b.strip_prefix(&format!("{root}/"))
        .is_some_and(|rest| rest.starts_with("pd-") && !rest.contains('/'))
}

/// On macOS: does `diskutil` say the volume holding the folder is not internal? The one rule is `ci_host::boot_volume` (ER-22): the
/// folder's nearest existing parent, links resolved, its mount from `df`, `Internal=false` in `diskutil info -plist`.
fn volume_is_external(folder: &str) -> (bool, Vec<String>) {
    let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    crate::ci_host::boot_volume::external_on_this_machine(&env, folder)
}

fn append_env(file: &str, lines: &[String]) -> R<()> {
    let mut f = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open(file)
        .map_err(|e| Stop::die(format!("cannot write {file}: {e}")))?;
    for l in lines {
        writeln!(f, "{l}").map_err(|e| Stop::die(format!("cannot write {file}: {e}")))?;
    }
    Ok(())
}

/// A random name of eight letters and digits.
fn random_suffix() -> String {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u128(
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map_or(0, |d| d.as_nanos()),
    );
    h.write_u32(std::process::id());
    let mut n = h.finish();
    const ALPHABET: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789";
    (0..8)
        .map(|_| {
            let c = ALPHABET[(n % ALPHABET.len() as u64) as usize] as char;
            n /= ALPHABET.len() as u64;
            c
        })
        .collect()
}

/// Atomic and private: the folder is made with mode 700 under a name nobody else holds.
fn make_private_dir(root: &str) -> R<String> {
    for _ in 0..64 {
        let path = format!("{root}/pd-{}", random_suffix());
        #[cfg_attr(not(unix), allow(unused_mut))]
        let mut b = std::fs::DirBuilder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::DirBuilderExt;
            b.mode(0o700);
        }
        match b.create(&path) {
            Ok(()) => return Ok(path),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(die(format!("cannot make a socket folder under {root}: {e}"))),
        }
    }
    Err(die(format!("cannot find a free pd-* name under {root}")))
}

/// On a macOS host with an external work folder: the per-job folder on the internal disk.
fn internal_job_temp(ctx: &Ctx, t: &str) -> R<String> {
    let iroot = internal_root(ctx);
    let hash = Path::new(t)
        .parent()
        .and_then(Path::file_name)
        .and_then(|n| n.to_str())
        .unwrap_or("")
        .to_string();
    let d = format!("{iroot}/{hash}");
    let made = (|| -> std::io::Result<()> {
        std::fs::create_dir_all(&iroot)?;
        set_private(&iroot)?;
        std::fs::create_dir_all(&d)?;
        set_private(&d)
    })();
    if made.is_err() {
        return Err(die(format!(
            "cannot make the internal job folder {d}; make {iroot} writable (or set PADDOCK_INTERNAL_TMP_ROOT)"
        )));
    }
    std::fs::write(format!("{iroot}/{hash}.owner"), format!("{t}\n"))
        .map_err(|e| die(format!("cannot write the owner file of {d}: {e}")))?;
    Ok(d)
}

fn set_private(p: &str) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(p, std::fs::Permissions::from_mode(0o700))
    }
    #[cfg(not(unix))]
    {
        let _ = p;
        Ok(())
    }
}

/// `setup`: the lines of the job's temp and socket folders for `$GITHUB_ENV`.
pub fn setup(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    let t = job_temp(ctx)?;
    if !Path::new(&t).is_dir() {
        // macOS: a lost Removable Volumes grant makes the folder look missing; say that first, as job-tmpdir.sh does (this runs before
        // job-isolation's acquire, which used to be the first to look).
        if ctx.get("RUNNER_OS") == Some("macOS")
            && let Err(e) = std::fs::metadata(&t)
            && e.kind() != std::io::ErrorKind::NotFound
        {
            return Err(super::volume::lost(&format!("cannot look at {t}"), &e.to_string()));
        }
        return Err(die(format!("the per-job temp folder {t} of the runner does not exist")));
    }
    let os = ctx.get("RUNNER_OS").unwrap_or("");
    let env_file = ctx.need("GITHUB_ENV", "GITHUB_ENV is not set")?;
    if os == "Windows" {
        let mixed = t.replace('\\', "/");
        let native = t.replace('/', "\\");
        append_env(
            env_file,
            &[
                format!("PADDOCK_JOB_TEMP={mixed}"),
                format!("TMPDIR={mixed}"),
                format!("TMP={native}"),
                format!("TEMP={native}"),
            ],
        )?;
        io.say(format!("job-tmpdir: temp folders in {t}"));
        let asked = bash_tmp();
        let exists = asked.as_deref().is_some_and(|p| Path::new(p).is_dir());
        if let Some(note) = bash_tmp_note(asked.as_deref(), exists, &native) {
            io.say(note);
        }
        return Ok(());
    }
    let mut t = t;
    if os == "macOS" {
        let (external, notes) = volume_is_external(&t);
        // What the rule could not judge, or a probe that failed, as job-tmpdir.sh's sourced rule prints it (ER-27).
        for n in notes {
            io.say(n);
        }
        if external {
            let ext = t.clone();
            t = internal_job_temp(ctx, &ext)?;
            io.say(format!("job-tmpdir: temp folder {t} on the internal disk, not {ext}: that volume is external and macOS (TCC, Removable Volumes) denies disclaimed processes and launchctl jobs there"));
        } else {
            io.say(format!(
                "job-tmpdir: temp folder {t} is the runner's own: its volume is internal (or diskutil could not tell)"
            ));
        }
    }
    let root = socket_root(ctx);
    let base = if let Some(b) = ctx.get(PADDOCK_SOCKET_BASE.name) {
        if !ours(ctx, b) {
            return Err(die(format!(
                "PADDOCK_SOCKET_BASE={b} is not a folder of this job (a real folder of this user under {root}, named pd-*)"
            )));
        }
        b.to_string()
    } else {
        let b = make_private_dir(&root)?;
        std::fs::write(format!("{b}/.owner"), format!("{t}\n")).map_err(|e| die(format!("cannot write {b}/.owner: {e}")))?;
        b
    };
    append_env(
        env_file,
        &[
            format!("PADDOCK_JOB_TEMP={t}"),
            format!("TMPDIR={t}"),
            format!("PADDOCK_SOCKET_BASE={base}"),
        ],
    )?;
    io.say(format!("job-tmpdir: temp folders in {t}; sockets in {base}"));
    Ok(())
}

/// Stops the sccache server that listens on the socket a job left in its socket folder (`paddock-sccache.sock`, user decision 677), before the
/// folder is deleted: a server whose socket is gone keeps running and cannot be reached again. Best effort and bounded; the pinned copy of the
/// tool cache first, else the one on `PATH`. A folder without that file has nothing to stop.
fn stop_sccache_in(ctx: &Ctx, folder: &str) {
    let socket = Path::new(folder).join(crate::sccache_endpoint::SOCKET_FILE);
    if !socket.exists() {
        return;
    }
    // The first pinned copy in the tool cache, whatever its version (the shell twin does the same), else the one on `PATH`.
    let pinned = ctx.get("RUNNER_TOOL_CACHE").and_then(|t| {
        let mut found: Vec<_> = std::fs::read_dir(Path::new(t).join("sccache"))
            .ok()?
            .flatten()
            .map(|e| e.path().join("sccache"))
            .filter(|p| p.is_file())
            .collect();
        found.sort();
        found.into_iter().next()
    });
    let mut cmd = paddock_proc::command(pinned.as_deref().unwrap_or(Path::new("sccache")));
    cmd.arg("--stop-server").env(crate::sccache_endpoint::SOCKET_ENV, &socket);
    let _ = paddock_proc::run_bounded(cmd, paddock_proc::Limits::new(std::time::Duration::from_secs(10)));
}

/// `remove`: the socket folder (after the folder check) and the internal job folder.
pub fn remove(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if ctx.get("RUNNER_OS") == Some("Windows") {
        return Ok(());
    }
    let base = ctx.get(PADDOCK_SOCKET_BASE.name).unwrap_or("");
    let j = ctx.get(PADDOCK_JOB_TEMP.name).unwrap_or("");
    let iroot = internal_root(ctx);
    let is_internal = !j.is_empty()
        && ctx.get("RUNNER_OS") == Some("macOS")
        && std::fs::symlink_metadata(j).is_ok_and(|m| m.is_dir())
        && Path::new(j).parent().is_some_and(|p| p.to_string_lossy() == iroot)
        && Some(j) != ctx.get("RUNNER_TEMP");
    if is_internal {
        let _ = std::fs::remove_dir_all(j);
        let owner = format!("{iroot}/{}.owner", Path::new(j).file_name().and_then(|n| n.to_str()).unwrap_or(""));
        let _ = std::fs::remove_file(owner);
        io.say(format!("job-tmpdir: removed the internal job folder {j}"));
    }
    if base.is_empty() {
        return Ok(());
    }
    if std::fs::symlink_metadata(base).is_err() {
        return Ok(());
    }
    if !ours(ctx, base) {
        return Err(die(format!(
            "will not remove {base}: not a folder of this job (a real folder of this user under {}, named pd-*)",
            socket_root(ctx)
        )));
    }
    stop_sccache_in(ctx, base);
    std::fs::remove_dir_all(base).map_err(|e| die(format!("cannot remove {base}: {e}")))
}

fn first_line(path: &Path) -> String {
    std::fs::read_to_string(path)
        .ok()
        .and_then(|t| t.lines().next().map(str::to_string))
        .unwrap_or_default()
}

/// `sweep`: socket folders whose owner folder is gone (a job killed before its remove) and internal job folders whose runner folder is gone.
pub fn sweep(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if ctx.get("RUNNER_OS") == Some("Windows") {
        return Ok(());
    }
    let iroot = internal_root(ctx);
    if let Ok(entries) = std::fs::read_dir(&iroot) {
        let mut files: Vec<_> = entries
            .flatten()
            .map(|e| e.path())
            .filter(|p| p.extension().is_some_and(|x| x == "owner") && p.is_file())
            .collect();
        files.sort();
        for f in files {
            let owner = first_line(&f);
            let d = f.with_extension("");
            if !owner.is_empty() && !Path::new(&owner).exists() {
                if std::fs::symlink_metadata(&d).is_ok_and(|m| m.is_dir()) {
                    let _ = std::fs::remove_dir_all(&d);
                }
                let _ = std::fs::remove_file(&f);
                io.say(format!(
                    "job-tmpdir: removed the internal job folder {} (the runner folder {owner} is gone)",
                    d.display()
                ));
            }
        }
    }
    let root = socket_root(ctx);
    if let Ok(entries) = std::fs::read_dir(&root) {
        let mut dirs: Vec<String> = entries
            .flatten()
            .filter_map(|e| e.file_name().into_string().ok())
            .filter(|n| n.starts_with("pd-"))
            .map(|n| format!("{root}/{n}"))
            .collect();
        dirs.sort();
        for b in dirs {
            if !ours(ctx, &b) {
                continue;
            }
            let owner_file = Path::new(&b).join(".owner");
            if !owner_file.is_file() {
                continue;
            }
            let owner = first_line(&owner_file);
            if !owner.is_empty() && !Path::new(&owner).exists() {
                stop_sccache_in(ctx, &b);
                let _ = std::fs::remove_dir_all(&b);
                io.say(format!("job-tmpdir: removed {b} (the job folder {owner} is gone)"));
            }
        }
    }
    Ok(())
}

/// `tmpdir setup|remove|sweep`.
pub fn command(ctx: &Ctx, mode: Option<&str>, io: &mut Sinks<'_>) -> R<()> {
    match mode {
        Some("setup") => setup(ctx, io),
        Some("remove") => remove(ctx, io),
        Some("sweep") => sweep(ctx, io),
        other => Err(die(format!(
            "usage: dev ci isolation tmpdir setup, remove or sweep, not {}",
            other.unwrap_or("")
        ))),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ci_isolation::testkit::{ctx, go};

    #[test]
    fn a_bash_tmp_that_points_to_a_missing_folder_or_to_another_job_is_said_with_the_next_step() {
        // Run 11848: the first job on the host ended, its folder was deleted, and every bash of the other jobs said "could not find /tmp".
        let missing = bash_tmp_note(Some(r"C:\gitea-runner\work\a\tmp"), false, r"C:\gitea-runner\work\b\tmp").unwrap();
        assert!(
            missing.starts_with("::warning::job-tmpdir: ") && missing.contains(r"C:\gitea-runner\work\a\tmp"),
            "{missing}"
        );
        assert!(missing.contains("fstab") && missing.contains("could not find /tmp"), "{missing}");
        let other = bash_tmp_note(Some(r"C:\gitea-runner\work\a\tmp"), true, r"C:\gitea-runner\work\b\tmp").unwrap();
        assert!(other.contains("another job") && !other.starts_with("::warning::"), "{other}");
        // This job's own folder, a bash that could not be asked: nothing to say.
        assert_eq!(
            bash_tmp_note(Some(r"c:/gitea-runner/work/b/tmp/"), true, r"C:\gitea-runner\work\b\tmp"),
            None
        );
        assert_eq!(bash_tmp_note(None, false, r"C:\gitea-runner\work\b\tmp"), None);
    }

    fn job(d: &Path) -> (String, String, String) {
        let temp = d.join("work/0123456789abcdef/tmp");
        std::fs::create_dir_all(&temp).unwrap();
        let env_file = d.join("work/0123456789abcdef/env");
        std::fs::write(&env_file, "").unwrap();
        let sockets = d.join("sockets");
        std::fs::create_dir_all(&sockets).unwrap();
        (
            temp.display().to_string(),
            env_file.display().to_string(),
            sockets.display().to_string(),
        )
    }

    /// macOS: a lost Removable Volumes grant makes the runner's temp folder look missing; `setup` names the grant first, as
    /// conformance/ci/job-tmpdir.sh does (the one sentence of volume.rs; `conformance/test/ci-actions.test.mjs` runs the shell side).
    #[cfg(unix)]
    #[test]
    fn a_temp_folder_that_cannot_be_looked_at_on_macos_is_a_lost_volume_grant_not_a_missing_folder() {
        use std::os::unix::fs::PermissionsExt;
        let d = tempfile::tempdir().unwrap();
        let locked = d.path().join("locked");
        let temp_dir = locked.join("runner-temp");
        std::fs::create_dir_all(&temp_dir).unwrap();
        let env_file = d.path().join("env");
        std::fs::write(&env_file, "").unwrap();
        let temp = temp_dir.display().to_string();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o000)).unwrap();
        let lost = go(
            &ctx(&[
                ("RUNNER_OS", "macOS"),
                ("RUNNER_TEMP", &temp),
                ("GITHUB_ENV", &env_file.display().to_string()),
            ]),
            &["tmpdir", "setup"],
        );
        // The folder exists: only a user that is refused the look (not root) can measure what this test is about.
        let can_look = std::fs::metadata(&temp).is_ok();
        std::fs::set_permissions(&locked, std::fs::Permissions::from_mode(0o755)).unwrap();
        if can_look {
            paddock_testkit::not_measured!("this user can look into a mode 000 folder (root)");
        }
        assert_eq!(lost.0, 1, "{}", lost.2);
        assert!(
            lost.2.contains("Removable Volumes access lost for the runner: cannot look at"),
            "{}",
            lost.2
        );
        assert!(lost.2.contains(&temp) && !lost.2.contains("does not exist"), "{}", lost.2);
    }

    /// The other half, which does not depend on the user: a folder that is simply missing keeps its own message, also on macOS.
    #[test]
    fn a_temp_folder_that_is_missing_on_macos_keeps_its_own_message() {
        let d = tempfile::tempdir().unwrap();
        let env_file = d.path().join("env");
        std::fs::write(&env_file, "").unwrap();
        let missing = d.path().join("no-such-folder").display().to_string();
        let gone = go(
            &ctx(&[
                ("RUNNER_OS", "macOS"),
                ("RUNNER_TEMP", &missing),
                ("GITHUB_ENV", &env_file.display().to_string()),
            ]),
            &["tmpdir", "setup"],
        );
        assert_eq!(gone.0, 1, "{}", gone.2);
        assert!(
            gone.2.contains("does not exist") && !gone.2.contains("Removable Volumes"),
            "{}",
            gone.2
        );
    }

    #[test]
    fn setup_makes_a_private_socket_folder_naming_its_job_and_remove_deletes_only_it() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("GITHUB_ENV", &env_file),
            ("PADDOCK_SOCKET_ROOT", &sockets),
        ]);
        let (code, _, err) = go(&c, &["tmpdir", "setup"]);
        assert_eq!(code, 0, "{err}");
        let lines = std::fs::read_to_string(&env_file).unwrap();
        let base = lines
            .lines()
            .find_map(|l| l.strip_prefix("PADDOCK_SOCKET_BASE="))
            .unwrap()
            .to_string();
        assert!(
            lines.contains(&format!("TMPDIR={temp}")) && lines.contains(&format!("PADDOCK_JOB_TEMP={temp}")),
            "{lines}"
        );
        assert!(base.starts_with(&format!("{sockets}/pd-")) && Path::new(&base).is_dir());
        assert_eq!(first_line(&Path::new(&base).join(".owner")), temp);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(&base).unwrap().permissions().mode() & 0o777, 0o700);
        }
        let c2 = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
        ]);
        assert_eq!(go(&c2, &["tmpdir", "remove"]).0, 0);
        assert!(!Path::new(&base).exists());
    }

    #[test]
    fn a_socket_base_outside_the_root_is_neither_used_nor_removed() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let other = d.path().join("elsewhere");
        std::fs::create_dir(&other).unwrap();
        let o = other.display().to_string();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("GITHUB_ENV", &env_file),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &o),
        ]);
        let (code, _, err) = go(&c, &["tmpdir", "setup"]);
        assert_eq!(code, 1);
        assert!(err.contains("is not a folder of this job"), "{err}");
        let (code, _, err) = go(&c, &["tmpdir", "remove"]);
        assert_eq!(code, 1);
        assert!(err.contains("will not remove"), "{err}");
        assert!(other.is_dir());
    }

    #[test]
    fn sweep_removes_pd_folders_whose_job_folder_is_gone_and_keeps_live_ones() {
        let d = tempfile::tempdir().unwrap();
        let (temp, _, sockets) = job(d.path());
        let dead = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&dead).unwrap();
        std::fs::write(format!("{dead}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let live = format!("{sockets}/pd-livejob1");
        std::fs::create_dir(&live).unwrap();
        std::fs::write(format!("{live}/.owner"), format!("{temp}\n")).unwrap();
        let no_owner = format!("{sockets}/pd-noowner1");
        std::fs::create_dir(&no_owner).unwrap();
        let c = ctx(&[("RUNNER_OS", "Linux"), ("RUNNER_TEMP", &temp), ("PADDOCK_SOCKET_ROOT", &sockets)]);
        let (code, _, err) = go(&c, &["tmpdir", "sweep"]);
        assert_eq!(code, 0, "{err}");
        assert!(!Path::new(&dead).exists() && Path::new(&live).exists() && Path::new(&no_owner).exists());
    }

    /// A fake pinned sccache that records the socket it was told to stop the server of.
    #[cfg(unix)]
    fn fake_sccache(d: &Path) -> (String, std::path::PathBuf) {
        use paddock_testkit::{Actions, StandIn};
        let tools = d.join("tools");
        let dir = tools.join("sccache").join(crate::ci_setup_rust::SCCACHE_VERSION);
        std::fs::create_dir_all(&dir).unwrap();
        let calls = d.join("sccache-calls");
        StandIn::new(&dir, "sccache")
            .exact_name()
            .answers(Actions::new().appends_with(&calls.display().to_string(), "{args} uds={env:SCCACHE_SERVER_UDS}\n"))
            .install()
            .unwrap();
        (tools.display().to_string(), calls)
    }

    #[cfg(unix)]
    #[test]
    fn a_leftover_server_is_stopped_through_its_socket_before_its_folder_is_deleted_by_sweep_and_by_remove() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let (tools, calls) = fake_sccache(d.path());
        // Sweep: a killed job's folder with its socket file; a folder without one is deleted with no call.
        let dead = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&dead).unwrap();
        std::fs::write(format!("{dead}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        std::fs::write(format!("{dead}/{}", crate::sccache_endpoint::SOCKET_FILE), "").unwrap();
        let bare = format!("{sockets}/pd-nosocket");
        std::fs::create_dir(&bare).unwrap();
        std::fs::write(format!("{bare}/.owner"), format!("{}\n", d.path().join("also-gone").display())).unwrap();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        assert_eq!(go(&c, &["tmpdir", "sweep"]).0, 0);
        assert!(!Path::new(&dead).exists() && !Path::new(&bare).exists());
        assert_eq!(
            std::fs::read_to_string(&calls).unwrap(),
            format!("--stop-server uds={dead}/{}\n", crate::sccache_endpoint::SOCKET_FILE),
            "one stop, for the folder that had a socket"
        );
        // Remove: the job's own folder, made by setup.
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("GITHUB_ENV", &env_file),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        assert_eq!(go(&c, &["tmpdir", "setup"]).0, 0);
        let base = std::fs::read_to_string(&env_file)
            .unwrap()
            .lines()
            .find_map(|l| l.strip_prefix("PADDOCK_SOCKET_BASE=").map(str::to_string))
            .unwrap();
        std::fs::write(format!("{base}/{}", crate::sccache_endpoint::SOCKET_FILE), "").unwrap();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        assert_eq!(go(&c, &["tmpdir", "remove"]).0, 0);
        assert!(!Path::new(&base).exists());
        assert!(
            std::fs::read_to_string(&calls)
                .unwrap()
                .lines()
                .last()
                .unwrap()
                .ends_with(&format!("{base}/{}", crate::sccache_endpoint::SOCKET_FILE))
        );
    }

    #[test]
    fn windows_gets_mixed_and_native_forms_and_no_socket_folder() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let c = ctx(&[
            ("RUNNER_OS", "Windows"),
            ("RUNNER_TEMP", &temp),
            ("GITHUB_ENV", &env_file),
            ("PADDOCK_SOCKET_ROOT", &sockets),
        ]);
        assert_eq!(go(&c, &["tmpdir", "setup"]).0, 0);
        let lines = std::fs::read_to_string(&env_file).unwrap();
        assert!(
            lines.contains("TMP=") && lines.contains("TEMP=") && !lines.contains("PADDOCK_SOCKET_BASE"),
            "{lines}"
        );
    }

    #[test]
    fn an_unknown_mode_is_refused() {
        let (code, _, err) = go(&ctx(&[]), &["tmpdir", "nope"]);
        assert_eq!(code, 1);
        assert!(err.contains("::error::job-tmpdir: usage"), "{err}");
    }
}
