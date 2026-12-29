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
use crate::look::listing;
use paddock_ci_config::settings::{PADDOCK_INTERNAL_TMP_ROOT, PADDOCK_JOB_TEMP, PADDOCK_SOCKET_BASE, PADDOCK_SOCKET_ROOT};
use paddock_env::{There, there};
use std::io::Write;
use std::path::{Path, PathBuf};

fn die(msg: impl AsRef<str>) -> Stop {
    Stop::die_as("job-tmpdir", msg)
}

/// Where nothing else is named. A unit test that names no folder reaches none: a sweep deletes what it finds there (ER-14).
const FALLBACK: &str = if cfg!(test) { "/nonexistent" } else { "/tmp" };

fn socket_root(ctx: &Ctx) -> String {
    let r = ctx.get(PADDOCK_SOCKET_ROOT.name).unwrap_or(FALLBACK);
    r.strip_suffix('/').unwrap_or(r).to_string()
}

fn internal_root(ctx: &Ctx) -> String {
    let r = match ctx.get(PADDOCK_INTERNAL_TMP_ROOT.name) {
        Some(r) => r.to_string(),
        None => format!("{}/gitea-runner/tmp", ctx.get("HOME").unwrap_or(FALLBACK)),
    };
    r.trim_end_matches('/').to_string()
}

fn owned_by_me(meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        paddock_env::current_uid() == meta.uid()
    }
    #[cfg(not(unix))]
    {
        let _ = meta;
        true
    }
}

/// A folder of this mechanism that may be used or removed: a real folder (not a link) of this user, directly under the root, `pd-*`. `Err`: that
/// is not known.
fn ours(ctx: &Ctx, b: &str) -> Result<bool, String> {
    let root = socket_root(ctx);
    let named = b
        .strip_prefix(&format!("{root}/"))
        .is_some_and(|rest| rest.starts_with("pd-") && !rest.contains('/'));
    if !named {
        return Ok(false);
    }
    match there(std::fs::symlink_metadata(b)) {
        There::Yes(meta) => Ok(meta.is_dir() && owned_by_me(&meta)),
        There::No => Ok(false),
        There::NotKnown(why) => Err(format!("whether {b} is a folder of this user is not known: {why}")),
    }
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
    if let Err(why) = made {
        return Err(die(format!(
            "cannot make the internal job folder {d} ({why}); make {iroot} writable (or set PADDOCK_INTERNAL_TMP_ROOT)"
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
    match there(Path::new(&t).metadata()) {
        There::Yes(m) if m.is_dir() => {}
        There::Yes(_) | There::No => return Err(die(format!("the per-job temp folder {t} of the runner does not exist"))),
        // macOS: a lost Removable Volumes grant makes the folder look missing; say that first, as job-tmpdir.sh does (this runs before
        // job-isolation's acquire, which used to be the first to look).
        There::NotKnown(e) if ctx.get("RUNNER_OS") == Some("macOS") => {
            return Err(super::volume::lost(&format!("cannot look at {t}"), &e.to_string()));
        }
        There::NotKnown(e) => return Err(die(format!("the per-job temp folder {t} of the runner cannot be looked at: {e}"))),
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
        if !ours(ctx, b).map_err(die)? {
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
/// folder is deleted: a server whose socket is gone keeps running, with the S3 key of its job, and cannot be reached again. The pinned copy of
/// the tool cache first, else the one on `PATH`. Where nobody listens there is nothing to stop. `Err`: a server may still run on it, so the
/// folder has to stay. One that did not answer until the hang detector ended the question is asked again after a day, for each question takes
/// minutes and every job sweeps. For the same reason nobody is asked when `one_hung` already; it says afterwards whether this one did.
fn stop_sccache_in(ctx: &Ctx, folder: &str, one_hung: &mut bool) -> Result<(), String> {
    let socket = Path::new(folder).join(crate::sccache_endpoint::SOCKET_FILE);
    // Before anything else: a server that hung may have been ended by hand since.
    match nobody_listens(&socket) {
        Ok(true) => return Ok(()),
        Ok(false) => {}
        Err(e) => {
            return Err(not_looked_at(
                folder,
                &format!("a compile cache server listens on {}", socket.display()),
                &e,
            ));
        }
    }
    // A folder that a test run may not delete keeps its server too; the delete that follows says why.
    if crate::safe_remove::only_a_tests_own(Path::new(folder)).is_err() {
        return Ok(());
    }
    // clock: matter — a question that hangs holds a job up for minutes, so it is asked once a day
    let now = std::time::SystemTime::now();
    let hung = Path::new(folder).join(HUNG);
    // A date that can't be read, or that is still to come, asks again: that costs time, no folder.
    if matches!(there(hung.metadata().and_then(|m| m.modified())), There::Yes(at) if at <= now && now < at + ASK_AGAIN) {
        let why = "it did not answer when it was asked to stop, and is asked again a day after that";
        return Err(still_there(folder, &socket, why));
    }
    if *one_hung {
        let why = "another server just did not answer, so the next sweep asks this one";
        return Err(still_there(folder, &socket, why));
    }
    // The first pinned copy in the tool cache, whatever its version (the shell twin does the same), else the one on `PATH`.
    let pinned = ctx.get("RUNNER_TOOL_CACHE").and_then(|t| {
        let copies = Path::new(t).join("sccache");
        let listed = match there(listing(&copies)) {
            There::Yes(listed) => listed,
            There::No => return None,
            There::NotKnown(why) => {
                eprintln!(
                    "::warning::job-tmpdir: the kept copies of sccache in {} cannot be listed ({why}); the one on PATH is asked",
                    copies.display()
                );
                return None;
            }
        };
        let mut found: Vec<_> = listed
            .iter()
            .map(|e| e.path().join("sccache"))
            // One that cannot be looked at cannot be started either; then the one on `PATH` is asked.
            .filter(|p| matches!(there(p.metadata()), There::Yes(m) if m.is_file()))
            .collect();
        found.sort();
        found.into_iter().next()
    });
    let mut cmd = paddock_proc::command(pinned.as_deref().unwrap_or(Path::new("sccache")));
    cmd.arg("--stop-server").env(crate::sccache_endpoint::SOCKET_ENV, &socket);
    judge_stop(
        folder,
        &socket,
        paddock_proc::run_bounded(cmd, paddock_proc::Limits::hang_guarded()),
        one_hung,
    )
}

/// The file in a socket folder that says when its server was asked to stop and did not answer.
const HUNG: &str = ".stop-hung";
const ASK_AGAIN: std::time::Duration = std::time::Duration::from_secs(24 * 3600);

/// What the end of `--stop-server` says of `folder`: it may go after a good end, or when nobody listens on `socket` any more.
fn judge_stop(
    folder: &str,
    socket: &Path,
    ran: Result<paddock_proc::Output, paddock_proc::RunError>,
    hung: &mut bool,
) -> Result<(), String> {
    let why = match ran {
        Ok(out) if out.success() => return Ok(()),
        Ok(out) if !matches!(out.outcome, paddock_proc::Outcome::Exited(_)) => {
            *hung = true;
            crate::log_text::or_warn(
                std::fs::write(Path::new(folder).join(HUNG), ""),
                "job-tmpdir: that this server did not answer is not recorded, so the next job asks it again and waits as long",
            );
            "it did not answer when it was asked to stop".to_string()
        }
        ran => {
            let asked = match ran {
                Ok(out) => format!("it did not stop: {}", crate::ci_tool::tail(&out.stderr().shown(), 3).trim()),
                Err(why) => format!("sccache could not be asked: {why}"),
            };
            match nobody_listens(socket) {
                Ok(true) => return Ok(()),
                Ok(false) => asked,
                Err(e) => format!("{asked}; whether it still listens is not known: {e}"),
            }
        }
    };
    Err(still_there(folder, socket, &why))
}

/// Whether no program can be reached on `socket`. Where there is no file nobody can, on every system and also under a name too long for an
/// address: a server whose file is gone may still run, but nothing is lost for it with the folder.
fn nobody_listens(socket: &Path) -> std::io::Result<bool> {
    match there(socket.symlink_metadata()) {
        There::Yes(_) => nobody_answers(socket),
        There::No => Ok(true),
        There::NotKnown(e) => Err(e),
    }
}

/// [`nobody_listens`] where there is a file. A datagram socket asks, which a listener of streams refuses as the wrong type, so nothing waits and
/// nothing gets into its queue. A stream would not do: macOS refuses it with the same error when nobody listens and when the queue is full.
#[cfg(unix)]
fn nobody_answers(socket: &Path) -> std::io::Result<bool> {
    match std::os::unix::net::UnixDatagram::unbound()?.connect(socket) {
        Ok(()) => Err(std::io::Error::other("something that is no compile cache server answers there")),
        Err(e) if e.raw_os_error() == Some(libc::EPROTOTYPE) => Ok(false),
        Err(e) if matches!(e.kind(), std::io::ErrorKind::ConnectionRefused | std::io::ErrorKind::NotFound) => Ok(true),
        Err(e) => Err(e),
    }
}

/// These folders are made on Unix only.
#[cfg(not(unix))]
fn nobody_answers(_: &Path) -> std::io::Result<bool> {
    Err(std::io::ErrorKind::Unsupported.into())
}

/// That `folder` stays because of the compile cache server that may run on `socket`, and what to do.
fn still_there(folder: &str, socket: &Path, why: &str) -> String {
    format!(
        "{folder} stays, for the compile cache server on {} may still run ({why}), and nothing else reaches it. Next step: look on the runner \
         for the `sccache` that has this socket open and end it by hand; a later job's sweep then removes the folder",
        socket.display()
    )
}

/// That `folder` stays because whether `what` could not be found out, and what to do next.
fn not_looked_at(folder: &str, what: &str, e: &std::io::Error) -> String {
    format!(
        "{folder} stays: whether {what} is not known ({e}). Next step: on the runner, give this user the right to look at it, or delete the folder by hand; each job's sweep tries again"
    )
}

/// Deletes an internal job folder and then its owner file, which a folder that stays keeps: by it the next sweep finds the folder. `Err`
/// says that it stays and how to find out why.
fn remove_internal(dir: &Path, why: &str, io: &mut Sinks<'_>) -> Result<(), String> {
    let gone = match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        _ => crate::safe_remove::delete_folder(dir),
    };
    match gone.and_then(|()| std::fs::remove_file(dir.with_extension("owner"))) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(stays(dir, &e)),
        _ => {
            io.say(format!("job-tmpdir: removed the internal job folder {}{why}", dir.display()));
            Ok(())
        }
    }
}

/// That `dir` stays because of `e`, and what to look for.
fn stays(dir: &Path, e: &std::io::Error) -> String {
    let at = dir.display();
    let next = if e.kind() == std::io::ErrorKind::PermissionDenied {
        "shows the rights of each entry; a test that takes rights away has to give them back"
    } else {
        "shows what is in it. The error is not about rights; a process of the job that still writes there would cause it, but that is not known"
    };
    format!(
        "cannot remove the internal job folder {at}: {e}. Next step: `ls -leAR {}` on the runner {next}",
        crate::ci_tool::quote(&at.to_string())
    )
}

/// `remove`: the internal job folder and the socket folder (after the folder check), each also when the other one stays. A folder that
/// stays is an error: 594 of them had piled up on the Mac runner by 25 December 2026 while nothing said so.
pub fn remove(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if ctx.get("RUNNER_OS") == Some("Windows") {
        return Ok(());
    }
    let base = ctx.get(PADDOCK_SOCKET_BASE.name).unwrap_or("");
    let j = ctx.get(PADDOCK_JOB_TEMP.name).unwrap_or("");
    let iroot = internal_root(ctx);
    // One that cannot be looked at goes the same way: `remove_internal` then says why it stays.
    let is_internal = !j.is_empty()
        && ctx.get("RUNNER_OS") == Some("macOS")
        && match there(std::fs::symlink_metadata(j)) {
            There::Yes(m) => m.is_dir(),
            There::No => false,
            There::NotKnown(_) => true,
        }
        && Path::new(j).parent().is_some_and(|p| p.to_string_lossy() == iroot)
        && Some(j) != ctx.get("RUNNER_TEMP");
    let internal = if is_internal {
        remove_internal(Path::new(j), "", io).map_err(die)
    } else {
        Ok(())
    };
    let sockets = remove_sockets(ctx, base, io);
    if let (Err(e), Err(_)) = (&sockets, &internal) {
        io.say(&e.text);
    }
    internal.and(sockets)
}

fn remove_sockets(ctx: &Ctx, base: &str, io: &mut Sinks<'_>) -> R<()> {
    if base.is_empty() {
        return Ok(());
    }
    match there(std::fs::symlink_metadata(base)) {
        There::Yes(_) => {}
        There::No => return Ok(()),
        There::NotKnown(e) => return Err(die(not_looked_at(base, "it is there", &e))),
    }
    if !ours(ctx, base).map_err(die)? {
        return Err(die(format!(
            "will not remove {base}: not a folder of this job (a real folder of this user under {}, named pd-*)",
            socket_root(ctx)
        )));
    }
    // Not a fault of the code under test; the sweeps of the later jobs try again.
    if let Err(why) = stop_sccache_in(ctx, base, &mut false) {
        io.say(format!("::warning::job-tmpdir: {why}"));
        return Ok(());
    }
    crate::safe_remove::delete_whole_folder(Path::new(base)).map_err(|e| die(format!("cannot remove {base}: {e}")))
}

/// The runner folder that `owner_file` names, when it is gone: then nobody needs `folder` any more. `None`: it is there, or no folder is
/// named. `Err`: that is not known, so `folder` stays.
fn owner_that_is_gone(folder: &str, owner_file: &Path) -> Result<Option<String>, String> {
    let text = match there(std::fs::read_to_string(owner_file)) {
        There::Yes(text) => text,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(not_looked_at(folder, &format!("its job is gone (by {})", owner_file.display()), &e)),
    };
    let owner = text.lines().next().unwrap_or_default();
    if owner.is_empty() {
        return Ok(None);
    }
    match there(Path::new(owner).metadata()) {
        There::Yes(_) => Ok(None),
        There::No => Ok(Some(owner.to_string())),
        There::NotKnown(e) => Err(not_looked_at(folder, &format!("its runner folder {owner} is gone"), &e)),
    }
}

/// The paths in `dir`, sorted; none when it is not there. What cannot be read is said: the sweep goes on without it.
fn listed(dir: &str, io: &mut Sinks<'_>) -> Vec<PathBuf> {
    let mut found = Vec::new();
    match there(std::fs::read_dir(dir)) {
        There::Yes(entries) => {
            for e in entries {
                match e {
                    Ok(e) => found.push(e.path()),
                    Err(e) => io.say(format!("::warning::job-tmpdir: not everything in {dir} is swept: it cannot be listed ({e})")),
                }
            }
        }
        There::No => {}
        There::NotKnown(e) => io.say(format!(
            "::warning::job-tmpdir: nothing in {dir} is swept: it cannot be listed ({e}). Next step: `ls -led {}` on the runner shows its rights",
            crate::ci_tool::quote(dir)
        )),
    }
    found.sort();
    found
}

/// `sweep`: socket folders whose owner folder is gone (a job killed before its remove) and internal job folders whose runner folder is gone.
/// A folder of an earlier job that stays is a warning: this job goes on, and each sweep tries and says it again.
pub fn sweep(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if ctx.get("RUNNER_OS") == Some("Windows") {
        return super::git_copies::sweep(ctx, io);
    }
    for f in listed(&internal_root(ctx), io) {
        if f.extension().is_none_or(|x| x != "owner") {
            continue;
        }
        let d = f.with_extension("");
        // The folder is made before its owner file, so an owner file alone is a left-over: of a folder that somebody deleted by hand.
        if matches!(there(d.symlink_metadata()), There::No) {
            if let Err(e) = remove_internal(&d, " (only its owner file was left)", io) {
                io.say(format!("::warning::job-tmpdir: {e}"));
            }
            continue;
        }
        let done = match owner_that_is_gone(&d.display().to_string(), &f) {
            Ok(Some(owner)) => remove_internal(&d, &format!(" (the runner folder {owner} is gone)"), io),
            Ok(None) => Ok(()),
            Err(why) => Err(why),
        };
        if let Err(e) = done {
            io.say(format!("::warning::job-tmpdir: {e}"));
        }
    }
    let root = socket_root(ctx);
    let mut one_hung = false;
    for b in listed(&root, io) {
        let Some(b) = b.file_name().and_then(|n| n.to_str()).filter(|n| n.starts_with("pd-")) else {
            continue;
        };
        let b = format!("{root}/{b}");
        match ours(ctx, &b) {
            Ok(true) => {}
            Ok(false) => continue,
            Err(why) => {
                io.say(format!("::warning::job-tmpdir: {b} stays: {why}"));
                continue;
            }
        }
        // What a delete that was stopped left. Its server was stopped before, and its owner file may be gone.
        if crate::safe_remove::is_going(Path::new(&b)) {
            match crate::safe_remove::delete_whole_folder(Path::new(&b)) {
                Ok(()) => io.say(format!("job-tmpdir: removed {b} (the rest of a delete that was stopped)")),
                // The job that deletes it was quicker.
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => io.say(format!("::warning::job-tmpdir: cannot remove {b}: {e}")),
            }
            continue;
        }
        let owner = match owner_that_is_gone(&b, &Path::new(&b).join(".owner")) {
            Ok(Some(owner)) => stop_sccache_in(ctx, &b, &mut one_hung).map(|()| owner),
            Ok(None) => continue,
            Err(why) => Err(why),
        };
        match owner {
            Ok(owner) => match crate::safe_remove::delete_whole_folder(Path::new(&b)) {
                Ok(()) => io.say(format!("job-tmpdir: removed {b} (the job folder {owner} is gone)")),
                Err(e) => io.say(format!("::warning::job-tmpdir: cannot remove {b}: {e}")),
            },
            Err(why) => io.say(format!("::warning::job-tmpdir: {why}")),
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
        let d = tempfile::tempdir().unwrap();
        let locked = d.path().join("locked");
        let temp_dir = locked.join("runner-temp");
        std::fs::create_dir_all(&temp_dir).unwrap();
        let env_file = d.path().join("env");
        std::fs::write(&env_file, "").unwrap();
        let temp = temp_dir.display().to_string();
        let shut = paddock_testkit::shut_folder(&locked, 0o000);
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
        drop(shut);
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
        assert!(base.starts_with(&format!("{sockets}/pd-")) && paddock_testkit::path::is_dir(Path::new(&base)));
        assert_eq!(
            std::fs::read_to_string(Path::new(&base).join(".owner")).unwrap(),
            format!("{temp}\n")
        );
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
        assert!(!Path::new(&base).try_exists().unwrap());
    }

    /// A folder that a test left undeletable turns the job red and is named, the socket folder still goes, and the sweep of a later job
    /// says it again without failing that job. With the rights back both succeed (the control).
    #[cfg(unix)]
    #[test]
    fn a_job_folder_that_stays_fails_the_release_and_is_named() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        let (temp, _, sockets) = job(d.path());
        let internal = d.path().join("internal");
        let mine = internal.join("0123456789abcdef");
        let base = format!("{sockets}/pd-x");
        let c = ctx(&[
            ("RUNNER_OS", "macOS"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
            ("PADDOCK_JOB_TEMP", &mine.display().to_string()),
            ("PADDOCK_INTERNAL_TMP_ROOT", &internal.display().to_string()),
        ]);
        std::fs::create_dir_all(mine.join("ok/in")).unwrap();
        std::fs::write(mine.with_extension("owner"), "/nonexistent\n").unwrap();
        std::fs::create_dir(&base).unwrap();
        let shut = paddock_testkit::shut_folder(&mine.join("ok"), 0o555);
        let red = go(&c, &["release"]);
        let swept = go(&c, &["tmpdir", "sweep"]);
        let left = (
            mine.join("ok/in").try_exists().unwrap(),
            mine.with_extension("owner").try_exists().unwrap(),
            Path::new(&base).try_exists().unwrap(),
        );
        drop(shut);
        assert_eq!(red.0, 1, "{}", red.2);
        let named = format!("job-tmpdir: cannot remove the internal job folder {}", mine.display());
        assert!(red.2.contains(&format!("::error::{named}")), "{}", red.2);
        assert!(red.2.contains("has to give them back"), "{}", red.2);
        assert!(red.2.contains("this job holds no slot"), "the slot is still seen to: {}", red.2);
        assert_eq!(left, (true, true, false), "{}", red.2);
        assert_eq!(swept.0, 0, "{}", swept.2);
        assert!(swept.2.contains(&format!("::warning::{named}")), "{}", swept.2);
        std::fs::create_dir(&base).unwrap();
        let green = go(&c, &["release"]);
        assert_eq!(green.0, 0, "{}", green.2);
        assert!(
            !mine.try_exists().unwrap() && !mine.with_extension("owner").try_exists().unwrap() && !Path::new(&base).try_exists().unwrap()
        );
    }

    #[test]
    fn the_advice_about_rights_is_given_only_for_an_error_about_rights() {
        use std::io::ErrorKind::{DirectoryNotEmpty, PermissionDenied, ResourceBusy};
        for (kind, rights) in [(PermissionDenied, true), (DirectoryNotEmpty, false), (ResourceBusy, false)] {
            let text = stays(Path::new("folder"), &kind.into());
            assert_eq!(text.contains("has to give them back"), rights, "{text}");
            assert_eq!(text.contains("that is not known"), !rights, "{text}");
        }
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
        assert!(paddock_testkit::path::is_dir(&other));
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
        // A delete was stopped after the owner file went.
        let rest = format!("{sockets}/pd-stopped1.going");
        std::fs::create_dir_all(format!("{rest}/half")).unwrap();
        let c = ctx(&[("RUNNER_OS", "Linux"), ("RUNNER_TEMP", &temp), ("PADDOCK_SOCKET_ROOT", &sockets)]);
        let (code, _, err) = go(&c, &["tmpdir", "sweep"]);
        assert_eq!(code, 0, "{err}");
        assert!(!Path::new(&rest).try_exists().unwrap(), "{err}");
        assert!(
            !Path::new(&dead).try_exists().unwrap() && Path::new(&live).try_exists().unwrap() && Path::new(&no_owner).try_exists().unwrap()
        );
    }

    /// A look that failed is not "gone": the folder stays and the job's log says so. A name with a zero byte can be looked at by nobody, root
    /// included. The folders of a job that is gone go in the same sweep.
    #[test]
    fn sweep_keeps_what_belongs_to_a_job_folder_that_cannot_be_looked_at_and_says_so() {
        let d = tempfile::tempdir().unwrap();
        let (temp, _, sockets) = job(d.path());
        let gone = d.path().join("long-gone").display().to_string();
        let internal = d.path().join("internal");
        let mut folders = Vec::new();
        for (name, owner) in [("a", "a\0b"), ("b", gone.as_str())] {
            let (inner, socket) = (internal.join(name), Path::new(&sockets).join(format!("pd-{name}")));
            std::fs::create_dir_all(&inner).unwrap();
            std::fs::write(inner.with_extension("owner"), format!("{owner}\n")).unwrap();
            std::fs::create_dir(&socket).unwrap();
            std::fs::write(socket.join(".owner"), format!("{owner}\n")).unwrap();
            folders.extend([inner, socket]);
        }
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_INTERNAL_TMP_ROOT", &internal.display().to_string()),
        ]);
        let (code, _, err) = go(&c, &["tmpdir", "sweep"]);
        let left: Vec<bool> = folders.iter().map(|f| f.try_exists().unwrap()).collect();
        assert_eq!(left, [true, true, false, false], "{err}");
        assert_eq!(code, 0, "{err}");
        for kept in &folders[..2] {
            let name = kept.file_name().unwrap().to_str().unwrap();
            assert!(err.contains(&format!("{name} stays: whether its runner folder")), "{err}");
            // What the warning says to do ends the warning.
            crate::safe_remove::delete_folder(kept).unwrap();
        }
        let (code, _, err) = go(&c, &["tmpdir", "sweep"]);
        assert!(!err.contains("::warning::") && code == 0, "{err}");
        assert_eq!(
            std::fs::read_dir(&internal).unwrap().count(),
            0,
            "the owner file goes with its folder"
        );
    }

    /// A folder that can't be looked at isn't taken for one that is gone: the job's own `remove` fails and names it. Nothing can look at a
    /// name with a zero byte.
    #[test]
    fn remove_names_a_folder_of_the_job_that_cannot_be_looked_at() {
        let d = tempfile::tempdir().unwrap();
        let (temp, _, sockets) = job(d.path());
        let internal = d.path().join("internal").display().to_string();
        let (base, inner) = (format!("{sockets}/pd-a\0b"), format!("{internal}/a\0b"));
        for (var, folder, words) in [
            ("PADDOCK_SOCKET_BASE", &base, "whether it is there is not known"),
            ("PADDOCK_JOB_TEMP", &inner, "cannot remove the internal job folder"),
        ] {
            let c = ctx(&[
                ("RUNNER_OS", "macOS"),
                ("RUNNER_TEMP", &temp),
                ("PADDOCK_SOCKET_ROOT", &sockets),
                ("PADDOCK_INTERNAL_TMP_ROOT", &internal),
                (var, folder),
            ]);
            let (code, _, err) = go(&c, &["tmpdir", "remove"]);
            assert!(
                code == 1 && err.contains(words) && err.contains(folder.as_str()),
                "{var}: {code} {err}"
            );
        }
    }

    /// An owner file that can't be read (a folder stands there) names no job that is gone, and a place that can't be listed isn't empty.
    #[cfg(unix)]
    #[test]
    fn sweep_says_what_it_could_not_read() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let base = format!("{sockets}/pd-killedjb");
        std::fs::create_dir_all(format!("{base}/.owner")).unwrap();
        for (root, words) in [
            (
                &sockets,
                format!("{base} stays: whether its job is gone (by {base}/.owner) is not known"),
            ),
            (&env_file, format!("nothing in {env_file} is swept: it cannot be listed")),
        ] {
            let c = ctx(&[("RUNNER_OS", "Linux"), ("RUNNER_TEMP", &temp), ("PADDOCK_SOCKET_ROOT", root)]);
            let (code, _, err) = go(&c, &["tmpdir", "sweep"]);
            assert!(code == 0 && err.contains(&words), "{words}: {code} {err}");
        }
        assert!(Path::new(&base).try_exists().unwrap());
    }

    /// Without its socket file nobody can reach a compile cache server any more, so a folder whose socket cannot be looked at stays, with
    /// a warning in the sweep and in the job's own `remove`. A link to itself can be followed by nobody, root included.
    #[cfg(unix)]
    #[test]
    fn a_folder_whose_server_cannot_be_looked_for_stays() {
        let d = tempfile::tempdir().unwrap();
        let (temp, _, sockets) = job(d.path());
        let (tools, calls) = fake_sccache(d.path());
        let base = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(format!("{base}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let socket = format!("{base}/{}", crate::sccache_endpoint::SOCKET_FILE);
        std::os::unix::fs::symlink(&socket, &socket).unwrap();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        for mode in ["sweep", "remove"] {
            let (code, _, err) = go(&c, &["tmpdir", mode]);
            assert!(Path::new(&base).try_exists().unwrap(), "{mode}: {err}");
            assert_eq!(code, 0, "{mode} fails no job: {err}");
            assert!(
                err.contains(&format!("::warning::job-tmpdir: {base} stays: whether a compile cache server")),
                "{mode}: {err}"
            );
        }
        assert!(!calls.try_exists().unwrap(), "no server was asked to stop");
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

    /// A short way to `folder`, for a test that listens on a socket below it: macOS takes no socket path over 104 bytes, and a job's temp
    /// folder can use most of them. The folder itself stays below the temp folder, where alone a test may delete.
    #[cfg(unix)]
    fn short_way(folder: &str) -> (tempfile::TempDir, String) {
        let near = tempfile::tempdir_in("/tmp").unwrap();
        let link = near.path().join("s");
        std::os::unix::fs::symlink(folder, &link).unwrap();
        (near, link.display().to_string())
    }

    /// The folder holds the only address of the server, so it stays while nobody could ask that server to stop.
    #[cfg(unix)]
    #[test]
    fn a_folder_stays_while_its_server_could_not_be_asked_to_stop_and_the_next_sweep_takes_it() {
        let d = tempfile::tempdir().unwrap();
        let (temp, _env_file, sockets) = job(d.path());
        let (_near, sockets) = short_way(&sockets);
        let base = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(format!("{base}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let _listener = std::os::unix::net::UnixListener::bind(format!("{base}/{}", crate::sccache_endpoint::SOCKET_FILE)).unwrap();
        // A file without the right to run.
        let broken = d.path().join("broken/sccache/1");
        std::fs::create_dir_all(&broken).unwrap();
        std::fs::write(broken.join("sccache"), "").unwrap();
        let with = |tools: &str| {
            ctx(&[
                ("RUNNER_OS", "Linux"),
                ("RUNNER_TEMP", &temp),
                ("PADDOCK_SOCKET_ROOT", &sockets),
                ("PADDOCK_SOCKET_BASE", &base),
                ("RUNNER_TOOL_CACHE", tools),
            ])
        };
        let broken = with(&d.path().join("broken").display().to_string());
        for mode in ["remove", "sweep", "sweep"] {
            let (code, out, err) = go(&broken, &["tmpdir", mode]);
            assert_eq!(code, 0, "{mode} fails no job: {out}{err}");
            assert!(
                err.contains(&format!("::warning::job-tmpdir: {base} stays, for")) && err.contains("sccache could not be asked"),
                "{mode}: {out}{err}"
            );
            assert!(Path::new(&base).try_exists().unwrap(), "{mode}");
        }
        let (tools, _calls) = fake_sccache(d.path());
        assert_eq!(go(&with(&tools), &["tmpdir", "sweep"]).0, 0);
        assert!(!Path::new(&base).try_exists().unwrap());
    }

    /// A stop that failed or hung counted as done, and the folder went with the only address of a server that may still run with the job's key.
    #[cfg(unix)]
    #[test]
    fn a_folder_goes_only_when_its_server_stopped_or_nobody_listens() {
        use paddock_proc::{Outcome, Output};
        let d = tempfile::tempdir().unwrap();
        let folder = d.path().display().to_string();
        let socket = d.path().join("s");
        let ended = |outcome, words: &str| {
            let mut hung = false;
            let said = judge_stop(&folder, &socket, Ok(Output::fake(outcome, "", words)), &mut hung);
            assert_eq!(hung, !matches!(outcome, Outcome::Exited(_)), "{outcome:?}");
            said
        };
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert_eq!(ended(Outcome::fake_exit(0), ""), Ok(()));
        let refused = ended(Outcome::fake_exit(2), "it is busy").unwrap_err();
        assert!(
            refused.contains("it did not stop: it is busy") && refused.contains("Next step"),
            "{refused}"
        );
        assert!(!d.path().join(HUNG).try_exists().unwrap());
        let hung = ended(Outcome::TimedOut, "").unwrap_err();
        assert!(
            hung.contains("did not answer") && d.path().join(HUNG).try_exists().unwrap(),
            "{hung}"
        );
        drop(listener);
        assert_eq!(ended(Outcome::fake_exit(2), "nobody there"), Ok(()));
    }

    /// An address of a socket takes about 100 bytes, and Windows has no way to ask: neither matters where there is no file.
    #[test]
    fn a_folder_without_a_socket_has_nothing_to_stop_on_every_system_and_under_a_long_name() {
        let d = tempfile::tempdir().unwrap();
        for name in ["pd-short".to_string(), format!("pd-{}", "l".repeat(120))] {
            let folder = d.path().join(name);
            std::fs::create_dir(&folder).unwrap();
            assert_eq!(stop_sccache_in(&ctx(&[]), &folder.display().to_string(), &mut false), Ok(()));
        }
    }

    /// Fills the queue of `listener` at `socket` until the system takes no connection more, and gives what has to stay open.
    #[cfg(unix)]
    #[allow(unsafe_code)] // std cannot connect without waiting, and Linux lets a connection wait for a place in the queue
    fn fill_queue(listener: &std::os::unix::net::UnixListener, socket: &Path) -> Vec<std::os::fd::OwnedFd> {
        use std::os::fd::{AsRawFd, FromRawFd, OwnedFd};
        use std::os::unix::ffi::OsStrExt;
        // SAFETY: a call on a descriptor that this test holds.
        assert_eq!(unsafe { libc::listen(listener.as_raw_fd(), 1) }, 0);
        // SAFETY: plain integers and bytes, for which zero is a value.
        let mut to: libc::sockaddr_un = unsafe { std::mem::zeroed() };
        to.sun_family = libc::AF_UNIX as libc::sa_family_t;
        let path = socket.as_os_str().as_bytes();
        assert!(path.len() < to.sun_path.len(), "{}", socket.display());
        for (at, byte) in to.sun_path.iter_mut().zip(path) {
            *at = *byte as libc::c_char;
        }
        let mut open = Vec::new();
        for _ in 0..1000 {
            // SAFETY: no pointer is given.
            let fd = unsafe { libc::socket(libc::AF_UNIX, libc::SOCK_STREAM, 0) };
            assert!(fd >= 0, "{}", std::io::Error::last_os_error());
            // SAFETY: a new descriptor, which nobody else owns.
            let fd = unsafe { OwnedFd::from_raw_fd(fd) };
            // SAFETY: calls on the descriptor above, with an address of the length given.
            let asked = unsafe {
                assert_eq!(libc::fcntl(fd.as_raw_fd(), libc::F_SETFL, libc::O_NONBLOCK), 0);
                libc::connect(
                    fd.as_raw_fd(),
                    std::ptr::from_ref(&to).cast(),
                    std::mem::size_of::<libc::sockaddr_un>() as libc::socklen_t,
                )
            };
            if asked != 0 {
                let e = std::io::Error::last_os_error();
                assert!(matches!(e.raw_os_error(), Some(libc::ECONNREFUSED | libc::EAGAIN)), "{e}");
                return open;
            }
            open.push(fd);
        }
        panic!("the queue takes everything");
    }

    /// On macOS a full queue refuses a stream as if nobody listened, and that is what a server that hung looks like after a while.
    #[cfg(unix)]
    #[test]
    fn a_server_with_a_full_queue_listens_and_only_a_refusal_or_no_file_means_nobody() {
        let d = tempfile::tempdir().unwrap();
        let (_near, short) = short_way(&d.path().display().to_string());
        let socket = Path::new(&short).join("s");
        assert!(nobody_listens(&socket).unwrap(), "no file");
        let listener = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        assert!(!nobody_listens(&socket).unwrap(), "an empty queue");
        let open = fill_queue(&listener, &socket);
        assert!(!open.is_empty() && !nobody_listens(&socket).unwrap(), "a full queue");
        drop(listener);
        assert!(nobody_listens(&socket).unwrap(), "the file without a listener");
        std::fs::remove_file(&socket).unwrap();
        let datagrams = std::os::unix::net::UnixDatagram::bind(&socket).unwrap();
        assert!(nobody_listens(&socket).is_err(), "a program, but no server");
        drop(datagrams);
        std::fs::remove_file(&socket).unwrap();
        // A link to itself leads nowhere, so nobody can tell.
        std::os::unix::fs::symlink(&socket, &socket).unwrap();
        assert!(nobody_listens(&socket).is_err());
    }

    /// Both callers keep the folder of a server that refuses; one that did not answer is not asked by every job, for each waits for minutes.
    #[cfg(unix)]
    #[test]
    fn a_server_that_goes_on_keeps_its_folder_and_one_that_hung_is_asked_once_a_day() {
        use paddock_testkit::{Actions, StandIn};
        let d = tempfile::tempdir().unwrap();
        let (temp, _env_file, sockets) = job(d.path());
        let (_near, sockets) = short_way(&sockets);
        let base = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(format!("{base}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let listener = std::os::unix::net::UnixListener::bind(format!("{base}/{}", crate::sccache_endpoint::SOCKET_FILE)).unwrap();
        let (tools, calls) = fake_sccache(d.path());
        let dir = Path::new(&tools).join("sccache").join(crate::ci_setup_rust::SCCACHE_VERSION);
        StandIn::new(&dir, "sccache")
            .exact_name()
            .answers(
                Actions::new()
                    .appends_with(&calls.display().to_string(), "asked\n")
                    .stderr("busy")
                    .exit(2),
            )
            .install()
            .unwrap();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        let asked = || std::fs::read_to_string(&calls).unwrap().lines().count();
        let stays = |mode: &str, why: &str| {
            let (code, _, err) = go(&c, &["tmpdir", mode]);
            assert_eq!(code, 0, "{mode} fails no job: {err}");
            assert!(
                err.contains(&format!("::warning::job-tmpdir: {base} stays")) && err.contains(why),
                "{mode}: {err}"
            );
            assert!(Path::new(&base).try_exists().unwrap(), "{mode}");
        };
        stays("remove", "it did not stop: busy");
        stays("sweep", "it did not stop: busy");
        assert_eq!(asked(), 2);
        let hung = Path::new(&base).join(HUNG);
        std::fs::write(&hung, "").unwrap();
        stays("sweep", "is asked again a day after that");
        stays("remove", "is asked again a day after that");
        assert_eq!(asked(), 2, "nobody asks it again on the same day");
        std::fs::remove_file(&hung).unwrap();
        let after_another = stop_sccache_in(&c, &base, &mut true).unwrap_err();
        assert!(after_another.contains("the next sweep asks this one"), "{after_another}");
        assert_eq!(asked(), 2, "one wait of minutes in a sweep is enough");
        std::fs::write(&hung, "").unwrap();
        let old = std::time::SystemTime::now() - ASK_AGAIN;
        std::fs::File::options().write(true).open(&hung).unwrap().set_modified(old).unwrap();
        stays("sweep", "it did not stop: busy");
        assert_eq!(asked(), 3, "a day later it is asked again");
        let now = std::time::SystemTime::now();
        std::fs::File::options().write(true).open(&hung).unwrap().set_modified(now).unwrap();
        drop(listener);
        assert_eq!(go(&c, &["tmpdir", "sweep"]).0, 0);
        assert!(
            !Path::new(&base).try_exists().unwrap(),
            "ended by hand: the next sweep takes the folder, on the same day too"
        );
        assert_eq!(asked(), 3, "where nobody listens no client is asked");
    }

    /// Whose folder it is can't be told: it stays, and the sweep names it.
    #[cfg(unix)]
    #[test]
    fn a_folder_of_which_nobody_can_say_whose_it_is_stays_and_is_named() {
        if !paddock_testkit::file_rights_hold() {
            paddock_testkit::not_measured!("this user may pass over the rights of a file", "run it as another user");
        }
        let d = tempfile::tempdir().unwrap();
        let (temp, _env_file, sockets) = job(d.path());
        let base = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&base).unwrap();
        std::fs::write(format!("{base}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
        ]);
        let shut = paddock_testkit::shut_folder(Path::new(&sockets), 0o600);
        assert!(ours(&c, &base).unwrap_err().contains("is not known"));
        let (code, out, err) = go(&c, &["tmpdir", "sweep"]);
        assert_eq!(code, 0, "{out}{err}");
        assert!(
            err.contains(&format!(
                "::warning::job-tmpdir: {base} stays: whether {base} is a folder of this user is not known"
            )),
            "{out}{err}"
        );
        drop(shut);
        assert!(Path::new(&base).try_exists().unwrap());
    }

    #[cfg(unix)]
    #[test]
    fn a_leftover_server_is_stopped_through_its_socket_before_its_folder_is_deleted_by_sweep_and_by_remove() {
        let d = tempfile::tempdir().unwrap();
        let (temp, env_file, sockets) = job(d.path());
        let (tools, calls) = fake_sccache(d.path());
        let (_near, sockets) = short_way(&sockets);
        let listen = |at: &str| std::os::unix::net::UnixListener::bind(format!("{at}/{}", crate::sccache_endpoint::SOCKET_FILE)).unwrap();
        // Sweep: a killed job's folder with its server's socket; a folder without one is deleted with no call.
        let dead = format!("{sockets}/pd-killedjb");
        std::fs::create_dir(&dead).unwrap();
        std::fs::write(format!("{dead}/.owner"), format!("{}\n", d.path().join("long-gone").display())).unwrap();
        let _server = listen(&dead);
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
        assert!(!Path::new(&dead).try_exists().unwrap() && !Path::new(&bare).try_exists().unwrap());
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
        let _server = listen(&base);
        let c = ctx(&[
            ("RUNNER_OS", "Linux"),
            ("RUNNER_TEMP", &temp),
            ("PADDOCK_SOCKET_ROOT", &sockets),
            ("PADDOCK_SOCKET_BASE", &base),
            ("RUNNER_TOOL_CACHE", &tools),
        ]);
        assert_eq!(go(&c, &["tmpdir", "remove"]).0, 0);
        assert!(!Path::new(&base).try_exists().unwrap());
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

    /// Nothing can look at a path with a zero byte in it.
    #[test]
    fn a_socket_folder_that_cannot_be_looked_at_is_neither_ours_nor_a_strangers() {
        let c = ctx(&[("PADDOCK_SOCKET_ROOT", "/sockets")]);
        assert!(ours(&c, "/sockets/pd-a\0b").unwrap_err().contains("is not known"));
        for not in [
            "",
            "/sockets/pd-nonexistent",
            "/sockets/other",
            "/elsewhere/pd-a\0b",
            "/sockets/pd-a/b",
        ] {
            assert_eq!(ours(&c, not), Ok(false), "{not:?}");
        }
    }
}
