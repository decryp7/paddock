//! The slot life of a host job: `acquire` (a slot, the job's env lines, the sweep and the free disk), `release`, `status`,
//! and the sweep of idle slots that runs under `dev ci slot idle-run`. Slots are held by `dev ci slot` (paddock-slots); this module
//! runs it as the script did (`PADDOCK_DEV ci slot ...`), so the same fake can stand in for it in tests.

use super::folders::{Due, Sweep, daily, due, going, max_slots as folders_max_slots};
use super::home::{ci_home, is_linux, job_temp, native, slot_number, valid_slot};
use super::table::Kept;
use super::{Ctx, R, Sinks, Stop, tmpdir};
use crate::disk::config::{CommonArgs, gib, refuse_bytes};
use paddock_ci_config::settings::{
    PADDOCK_CI_HOME, PADDOCK_CI_IDLE_SLOT, PADDOCK_CI_SLOT, PADDOCK_CI_SLOT_TOKEN, PADDOCK_CI_TABLES, PADDOCK_DEV, PADDOCK_DF,
    PADDOCK_SLOT_WAIT_SECONDS, PADDOCK_SLOT_WAIT_TRIES,
};
use paddock_env::{There, there};
use std::path::{Path, PathBuf};
use std::process::Stdio;
use std::time::{Duration, Instant, SystemTime};

/// The most slots one host hands out.
pub fn max_slots(ctx: &Ctx) -> R<u32> {
    folders_max_slots(ctx)
}

/// What a `ci slot` call gave: the exit code and what it printed on standard output.
pub struct Called {
    /// Exit code (1 when the program was ended by a signal).
    pub code: i32,
    /// Standard output.
    pub stdout: String,
}

/// How `dev_tool` treats the program's standard output.
#[derive(Clone, Copy, PartialEq)]
pub enum Capture {
    /// Read it.
    Read,
    /// Throw it away.
    Discard,
}

/// Runs paddock-dev (`PADDOCK_DEV`, else this binary) without the job's compiler wrappers; its standard error is the job's.
pub fn dev_tool(ctx: &Ctx, args: &[&str], capture: Capture, extra_env: &[(&str, &str)]) -> R<Called> {
    let program = match ctx.get(PADDOCK_DEV.name) {
        Some(set) => PathBuf::from(set),
        None => ctx.exe()?.to_path_buf(),
    };
    let mut cmd = paddock_proc::command(&program);
    // Inherits this step's handles (std's Windows default); harmless: `ci slot acquire` keeps every handle from its holder (paddock_proc::spawn_detached_clearing_handles).
    cmd.args(args).stdin(Stdio::null()).stderr(Stdio::inherit());
    for v in [
        "RUSTC_WRAPPER",
        "RUSTC_WORKSPACE_WRAPPER",
        "CARGO_BUILD_RUSTC_WRAPPER",
        "CARGO_BUILD_RUSTC_WORKSPACE_WRAPPER",
    ] {
        cmd.env_remove(v);
    }
    for (k, v) in extra_env {
        cmd.env(k, v);
    }
    cmd.stdout(if capture == Capture::Read { Stdio::piped() } else { Stdio::null() });
    let out = cmd
        .output()
        .map_err(|e| Stop::die(format!("{} could not be started: {e}. Check PADDOCK_DEV.", program.display())))?;
    Ok(Called {
        code: out.status.code().unwrap_or(1),
        stdout: String::from_utf8_lossy(&out.stdout).trim_end_matches('\n').to_string(),
    })
}

/// The tool the job started with, for the later steps and the release: `PADDOCK_DEV --print-binary` when `PADDOCK_DEV` is set (the
/// `./dev` wrapper answers it), else this binary itself. `Err`: a clause that says why there is none.
fn pin_tool(ctx: &Ctx) -> Result<String, String> {
    if ctx.get(PADDOCK_DEV.name).is_none() {
        return ctx.exe.as_ref().map(|exe| super::home::mixed(exe)).map_err(Clone::clone);
    }
    let c = dev_tool(ctx, &["--print-binary"], Capture::Read, &[]).map_err(|stop| stop.text)?;
    if c.code == 0 && !c.stdout.is_empty() {
        Ok(c.stdout)
    } else {
        Err(format!("PADDOCK_DEV --print-binary ended with {} and named {:?}", c.code, c.stdout))
    }
}

/// Bytes free for this user on the folder's disk. `PADDOCK_DF` replaces the measurement with a `df -Pk`-shaped program (tests);
/// else Windows asks `GetDiskFreeSpaceExW` and the others run `df -Pk`. `Err` says why it could not be measured.
fn free_bytes(ctx: &Ctx, folder: &str) -> Result<u64, String> {
    // The one reader of the machine's disk (decision 805): `df -Pk`, or `GetDiskFreeSpaceExW` on Windows.
    let df = ctx.get(PADDOCK_DF.name).unwrap_or("df");
    crate::env_health::read::free_bytes(Path::new(folder), df)
}

/// The field `key` of the owner file of `slot`, `None` when the file or the field is not there or empty.
fn owner_field(home: &str, slot: &str, key: &str) -> Result<Option<String>, String> {
    let file = Path::new(home).join("slots").join(format!("{slot}.owner"));
    let text = match there(std::fs::read_to_string(&file)) {
        There::Yes(text) => text,
        There::No => return Ok(None),
        There::NotKnown(e) => return Err(format!("{} cannot be read: {e}", file.display())),
    };
    let value = text.lines().find_map(|l| l.strip_prefix(&format!("{key}=")));
    Ok(value.filter(|v| !v.is_empty()).map(str::to_string))
}

/// `status`: which slots are held, by which job folder.
pub fn status(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    let home = ci_home(ctx)?;
    let max = max_slots(ctx)?;
    let said = dev_tool(
        ctx,
        &["ci", "slot", "status", "--max", &max.to_string(), "--root", &native(&home)],
        Capture::Read,
        &[],
    )?;
    if said.code != 0 {
        return Err(Stop::silent(said.code));
    }
    for line in said.stdout.lines() {
        let mut f = line.split_whitespace();
        let (Some(n), state) = (f.next(), f.next().unwrap_or("")) else {
            continue;
        };
        if state == "busy" {
            match owner_field(&home, n, "owner").and_then(|owner| Ok((owner, owner_field(&home, n, "pid")?))) {
                Ok((owner, pid)) => io.value(format!(
                    "  {n} busy: job folder {} (holder pid {})",
                    owner.as_deref().unwrap_or("?"),
                    pid.as_deref().unwrap_or("?")
                )),
                Err(why) => io.value(format!("  {n} busy: by which job is not known: {why}")),
            }
        } else {
            io.value(format!("  {n} free"));
        }
    }
    Ok(())
}

/// A slot that no other job can take while its folders go: [`empty`] deletes nothing without one.
pub(super) struct Held(pub(super) u32);

impl Held {
    /// The idle slot of `dev ci slot idle-run`, which holds the slot's lock for as long as this process runs.
    fn by_idle_run(ctx: &Ctx) -> R<Held> {
        let s = ctx.get(PADDOCK_CI_IDLE_SLOT.name).unwrap_or("");
        if !valid_slot(s) {
            return Err(Stop::die(
                "sweep-slot runs only under `dev ci slot idle-run` (which holds the slot's lock)",
            ));
        }
        Ok(Held(slot_number(s)))
    }

    /// The slot this job has just taken. `Err` says why it isn't known to be this job's.
    fn by_this_job(ctx: &Ctx, home: &str, slot: &str, token: &str) -> Result<Held, String> {
        if held_by_us(ctx, home, slot, token)? {
            Ok(Held(slot_number(slot)))
        } else {
            Err("its holder has ended".to_string())
        }
    }
}

/// Removes what `due` lists for the idle slot (`PADDOCK_CI_IDLE_SLOT`). Only under `dev ci slot idle-run`.
pub fn sweep_slot(ctx: &Ctx, mode: Option<&str>, io: &mut Sinks<'_>) -> R<()> {
    let held = Held::by_idle_run(ctx)?;
    let what = match mode {
        None => Sweep::JobEnded,
        Some("start") => Sweep::JobBegins,
        Some("all") => Sweep::All,
        Some(other) => return Err(Stop::die(format!("sweep-slot knows `start`, `all` or nothing, not '{other}'"))),
    };
    empty(ctx, &ctx.kept()?, &ci_home(ctx)?, &held, what, io)
}

/// Removes what `due` lists for the slot `held`, each folder whole or not at all.
fn empty(ctx: &Ctx, kept: &Kept, home: &str, held: &Held, what: Sweep, io: &mut Sinks<'_>) -> R<()> {
    delete(home, held, due(ctx, kept, Path::new(home), held.0, what, SystemTime::now())?, io);
    Ok(())
}

/// The one place that deletes folders of a slot.
fn delete(home: &str, held: &Held, due: Due, io: &mut Sinks<'_>) {
    say_unread(due.unread, io);
    for (f, why) in due.folders {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("").to_string();
        let began = Instant::now();
        match crate::safe_remove::whole::delete_whole(&f, &going(Path::new(home), held.0)) {
            Ok(()) => io.say(format!(
                "job-isolation: removed {name} ({why}) in {:.1} s",
                began.elapsed().as_secs_f64()
            )),
            Err(e) => io.say(format!("::warning::job-isolation: could not remove {} ({why}): {e}", f.display())),
        }
    }
}

/// How long the size of a daily folder is added up while it isn't deleted yet.
#[allow(dead_code)]
const LOOK: Duration = Duration::from_secs(20);

#[allow(dead_code)]
/// The daily folders of this job's own slot `(slot, token)`, before the job builds in them; those of the idle slots go at the end of a job.
/// With `delete=off` it only says what would go.
fn begin_the_day(ctx: &Ctx, kept: &Kept, home: &str, (slot, token): (&str, &str), io: &mut Sinks<'_>) {
    let of_slot = |delete| daily(kept, Path::new(home), slot_number(slot), delete, SystemTime::now());
    let (would, due) = (of_slot(false), of_slot(true));
    say_unread(would.unread, io);
    for (f, why) in would.folders {
        let size = crate::disk::measure::folder_size_on(&f, LOOK, 4);
        io.say(format!(
            "job-isolation: {} would go now ({why}): {}{}. Nothing was deleted (`delete=off` in kept-folders.txt)",
            f.display(),
            if size.partial { "at least " } else { "" },
            gib(size.bytes)
        ));
    }
    if due.folders.is_empty() {
        return say_unread(due.unread, io);
    }
    let _ = token;
    match Ok::<Held, String>(Held(slot_number(slot))) {
        Ok(held) => delete(home, &held, due, io),
        Err(why) => io.say(format!(
            "::warning::job-isolation: the daily folder of this job's own slot {slot} stays: that this job holds it is not known ({why})"
        )),
    }
}

/// Says what a sweep could not tell.
fn say_unread(unread: Vec<String>, io: &mut Sinks<'_>) {
    for why in unread {
        io.say(format!("::warning::job-isolation: not everything is swept: {why}"));
    }
}

/// Runs the sweep of one slot under its lock, and says when it failed.
fn idle_sweep(ctx: &Ctx, home: &str, n: u32, what: Sweep, io: &mut Sinks<'_>) -> R<()> {
    let exe = super::home::mixed(ctx.exe()?);
    let tables = super::home::mixed(&ctx.tables);
    let slot = format!("s{n}");
    let mut args: Vec<&str> = vec![
        "ci",
        "slot",
        "idle-run",
        "--slot",
        &slot,
        "--root",
        home,
        "--",
        &exe,
        "ci",
        "isolation",
        "sweep-slot",
    ];
    match what {
        Sweep::JobBegins => args.push("start"),
        Sweep::JobEnded => {}
        Sweep::All => args.push("all"),
    }
    let called = dev_tool(ctx, &args, Capture::Discard, &[(PADDOCK_CI_TABLES.name, &tables)])?;
    if called.code != 0 {
        io.say(format!(
            "::warning::job-isolation: the sweep of slot s{n} failed (exit {})",
            called.code
        ));
    }
    Ok(())
}

/// Runs `sweep-slot` on every idle slot that has kept folders (the slot's lock held throughout); a slot that a job holds, this one's own too,
/// is not idle and stays. It goes from the highest slot down, stopping once `floor` bytes are free again, or how much is free is not
/// known.
fn sweep(ctx: &Ctx, kept: &Kept, home: &str, what: Sweep, floor: Option<u64>, io: &mut Sinks<'_>) -> R<()> {
    let max = max_slots(ctx)?;
    let now = SystemTime::now();
    let native_home = native(home);
    let mut unread = Vec::new();
    // Whether slot `n` has something to sweep. What can't be told of the others is said once, at the end; the sweep of a slot says its own.
    let mut has_due = |n: u32, what: Sweep| -> R<bool> {
        let due = due(ctx, kept, Path::new(home), n, what, now)?;
        if due.folders.is_empty() {
            unread.extend(due.unread);
        }
        Ok(!due.folders.is_empty())
    };
    for n in (1..=max).rev() {
        // Nothing due: never take the slot's lock (an acquirer meeting it locked would move to a colder slot).
        if !has_due(n, what)? {
            continue;
        }
        idle_sweep(ctx, &native_home, n, what, io)?;
        match floor.map(|floor| free_bytes(ctx, home).map(|free| free >= floor)) {
            None | Some(Ok(false)) => {}
            Some(Ok(true)) => return Ok(()),
            Some(Err(why)) => {
                io.say(format!(
                    "::warning::job-isolation: how much is free after slot s{n} is not known ({why}), so no further slot is cleared"
                ));
                return Ok(());
            }
        }
    }
    // Slots above the limit hold no folders the loop above did not see; a held slot's folders stay with its job.
    for n in max + 1..=max + 8 {
        if has_due(n, Sweep::All)? {
            idle_sweep(ctx, &native_home, n, Sweep::All, io)?;
        }
    }
    unread.sort();
    unread.dedup();
    say_unread(unread, io);
    Ok(())
}

fn env_lines(file: &str, lines: &[String]) -> R<()> {
    use std::io::Write;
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

/// The kind of job for slot affinity: workflow, job and OS (`<workflow>/<job>/<OS>`; the app leg is the job, one job per leg). `None`
/// when the runner names no workflow or job (the first free slot, as before).
fn affinity_key(ctx: &Ctx) -> Option<String> {
    let part = |k: &str| ctx.get(k).map(str::trim).filter(|v| !v.is_empty());
    Some(format!(
        "{}/{}/{}",
        part("GITHUB_WORKFLOW")?,
        part("GITHUB_JOB")?,
        part("RUNNER_OS").unwrap_or("")
    ))
}

/// `acquire`: the job's slot (first step of a host job); appends `PADDOCK_CI_SLOT`, `PADDOCK_CI_SLOT_TOKEN`, `PADDOCK_JOB_TEMP`, `TMPDIR`
/// to `$GITHUB_ENV`; sweeps idle slots; refuses a job when too little disk is free. A Linux container takes no slot.
pub fn acquire(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if is_linux(ctx)? {
        io.say("job-isolation: no slot in a Linux container (one job per Linux host; ADR 0025)");
        return Ok(());
    }
    let out = ctx.need("GITHUB_ENV", "GITHUB_ENV is not set")?.to_string();
    let temp = job_temp(ctx)?;
    // First of all, before any message about a missing folder: a lost volume grant makes folders look missing (the home is checked again below).
    super::volume::check(
        ctx,
        &[
            ctx.get("GITHUB_WORKSPACE").unwrap_or(""),
            &temp,
            ctx.get(PADDOCK_CI_HOME.name).unwrap_or(""),
        ],
    )?;
    match Path::new(&temp).metadata() {
        Ok(m) if m.is_dir() => {}
        Ok(_) => return Err(Stop::die(format!("the runner's per-job temp folder {temp} is not a folder"))),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            return Err(Stop::die(format!("the runner's per-job temp folder {temp} does not exist")));
        }
        Err(e) => {
            return Err(Stop::die(format!(
                "the runner's per-job temp folder {temp} cannot be looked at: {e}"
            )));
        }
    }
    let max = max_slots(ctx)?;
    if let Some(held) = ctx.get(PADDOCK_CI_SLOT.name).filter(|s| valid_slot(s)) {
        io.say(format!("job-isolation: this job already holds {held}"));
        return Ok(());
    }
    let home = ci_home(ctx)?;
    super::volume::check(ctx, &[&home])?;
    let kept = ctx.kept()?;
    let wait: u32 = ctx
        .digits(PADDOCK_SLOT_WAIT_TRIES.name)
        .and_then(|v| u32::try_from(v).ok())
        .unwrap_or(20);
    let pause = ctx
        .get(PADDOCK_SLOT_WAIT_SECONDS.name)
        .and_then(|v| v.parse::<f64>().ok())
        .unwrap_or(6.0);
    let mut tries = 0;
    let max_text = max.to_string();
    let (temp_native, home_native) = (native(&temp), native(&home));
    // Slot affinity: the kind of job gets the slot it held last, where its kept folders and compile cache are warm.
    let key = affinity_key(ctx);
    let mut slot_args = vec![
        "ci",
        "slot",
        "acquire",
        "--max",
        &max_text,
        "--owner",
        &temp_native,
        "--root",
        &home_native,
    ];
    if let Some(key) = &key {
        slot_args.extend(["--key", key]);
    }
    // A full house is refused (exit 4). It is real (more runners than PADDOCK_CI_SLOTS) or brief (a sweep holds an idle slot's lock
    // while it deletes that slot's folders): wait a little, then fail and name the holders.
    let (code, said) = loop {
        let called = dev_tool(ctx, &slot_args, Capture::Read, &[])?;
        if called.code != 4 || tries >= wait {
            break (called.code, called.stdout);
        }
        tries += 1;
        io.say(format!("job-isolation: all {max} slots are held; trying again ({tries} of {wait})"));
        std::thread::sleep(Duration::from_secs_f64(pause.max(0.0)));
    };
    if code != 0 {
        io.say(format!(
            "::error::job-isolation: no slot (paddock-dev exit {code}). Held slots (./dev ci slot status):"
        ));
        say_slots(ctx, io);
        io.say(format!(
            "Set PADDOCK_CI_SLOTS on every runner of this host to the pool's maximum (it is {max}), or see ADR 0025, \"Stalled holder\"."
        ));
        return Err(Stop::silent(1));
    }
    // `read -r slot token <<< "$said"` reads the first line only: the slot is its first word, the token the rest of that line.
    let first = said.lines().next().unwrap_or("").trim();
    let (slot, token) = first.split_once(char::is_whitespace).map_or((first, ""), |(s, t)| (s, t.trim()));
    let (slot, token) = (slot.to_string(), token.to_string());
    if !valid_slot(&slot) || token.is_empty() {
        return Err(Stop::die(format!("paddock-dev answered '{said}', not a slot and a token")));
    }
    // The env lines a slot gives the job's later steps, then the job's temp and socket folders (job-tmpdir, one implementation).
    env_lines(&out, &[format!("PADDOCK_CI_SLOT={slot}"), format!("PADDOCK_CI_SLOT_TOKEN={token}")])?;
    if let Err(e) = tmpdir::sweep(ctx, io) {
        if !e.text.is_empty() {
            io.say(&e.text);
        }
        io.say("::warning::job-isolation: the socket folders of finished jobs could not be swept");
    }
    tmpdir::setup(ctx, io)?;
    // Pin the tool this job started with, so the release never needs another build (the job's temp folder is gone by then).
    match pin_tool(ctx) {
        Ok(bin) => env_lines(&out, &[format!("PADDOCK_DEV={bin}")])?,
        Err(why) => io.say(format!("::warning::job-isolation: the tool could not be pinned ({why}); the release step will run ./dev again, and fails if that needs a build after the job's temp folder is gone. PADDOCK_DEV is not set.")),
    }
    io.say(format!(
        "job-isolation: slot {slot} (kept folders end in -{slot}); temp folders in {temp}"
    ));
    sweep(ctx, &kept, &home, Sweep::JobBegins, None, io)?;
    let env = |k: &str| ctx.get(k).map(str::to_string);
    let common = CommonArgs::default();
    let emptied = make_room(ctx, &kept, &home, (&slot, &token), refuse_bytes(&common, &env), io)?;
    // The one refusal, on the CI home's disk and the job's workspace disk.
    let mut paths = vec![PathBuf::from(&home)];
    paths.extend(ctx.get("GITHUB_WORKSPACE").map(PathBuf::from));
    let check = crate::disk::check::CheckArgs { paths, common };
    let mut note = Vec::new();
    let code = crate::disk::check::run(&check, &env, &mut note, io.err);
    for l in String::from_utf8_lossy(&note).lines() {
        io.say(l);
    }
    if code != 0 {
        give_back(ctx, &slot, &token, io);
        // `./dev disk clean`, which the refusal names, takes no slot.
        io.say(if emptied {
            "job-isolation: the idle slots and this job's own were emptied as far as possible first; what stayed is named above; `./dev disk clean` takes nothing of a slot. The slots now:"
        } else {
            "job-isolation: whatever was emptied for this job is named above; `./dev disk clean` takes nothing of a slot. The slots now:"
        });
        say_slots(ctx, io);
        io.say("job-isolation: next step: a slot that is busy is emptied when its job has ended. Free disk on this machine, then run the job again.");
        return Err(Stop::silent(1));
    }
    Ok(())
}

/// Below `floor`, the level at which `./dev disk check` refuses, the slots' folders go first: those of the idle slots and, when that was not
/// enough, those of this job's own slot `(slot, token)`. The job has built nothing yet, and the next one of its kind gets the same slot: with
/// the space left in it, that job would be refused as well. Whether both have been emptied, as far as that was possible.
fn make_room(ctx: &Ctx, kept: &Kept, home: &str, (slot, token): (&str, &str), floor: u64, io: &mut Sinks<'_>) -> R<bool> {
    // Whether less than `floor` is free; `None`, and said, when that is not known.
    let low = |stays: &str, io: &mut Sinks<'_>| match free_bytes(ctx, home) {
        Ok(free) => Some((free < floor).then_some(free)),
        Err(why) => {
            io.say(format!(
                "::warning::job-isolation: free disk on {home} not measured ({why}); {stays}"
            ));
            None
        }
    };
    let Some(Some(free)) = low("no idle slot was emptied for it", io) else {
        return Ok(false);
    };
    io.say(format!(
        "::warning::job-isolation: {} free on the CI home's disk, below the {} a job needs (PADDOCK_DISK_REFUSE_GIB); removing idle slots' kept folders, highest slot first",
        gib(free),
        gib(floor)
    ));
    sweep(ctx, kept, home, Sweep::All, Some(floor), io)?;
    let Some(Some(free)) = low(&format!("this job's own slot {slot} was not emptied for it"), io) else {
        return Ok(false);
    };
    match Held::by_this_job(ctx, home, slot, token) {
        Ok(held) => {
            io.say(format!(
                "::warning::job-isolation: still only {} free; removing the kept folders of this job's own slot {slot}, so it builds from nothing",
                gib(free)
            ));
            empty(ctx, kept, home, &held, Sweep::All, io)?;
            Ok(true)
        }
        Err(why) => {
            io.say(format!(
                "::warning::job-isolation: this job's own slot {slot} was not emptied: that this job holds it is not known ({why})"
            ));
            Ok(false)
        }
    }
}

/// Gives the slot back because this job will not run.
fn give_back(ctx: &Ctx, slot: &str, token: &str, io: &mut Sinks<'_>) {
    let mut again = Ctx::new(ctx_env_with(ctx, slot, token), ctx.tables.clone(), ctx.exe.clone());
    again.windows = ctx.windows;
    let mut nothing = std::io::sink();
    let quiet = &mut Sinks {
        out: &mut nothing,
        err: io.err,
    };
    if let Err(stop) = release(&again, quiet) {
        super::said(stop, quiet);
    }
}

/// The environment of `ctx` with the job's slot and token added (what the later steps see).
fn ctx_env_with(ctx: &Ctx, slot: &str, token: &str) -> std::collections::HashMap<String, String> {
    let mut env = ctx.env_snapshot();
    env.insert(PADDOCK_CI_SLOT.name.into(), slot.into());
    env.insert(PADDOCK_CI_SLOT_TOKEN.name.into(), token.into());
    env
}

/// Says which slots are held and by which job folder, or that this could not be asked.
fn say_slots(ctx: &Ctx, io: &mut Sinks<'_>) {
    if let Err(stop) = status_to_stderr(ctx, io) {
        io.say(format!("(they could not be asked: exit {}) {}", stop.code, stop.text));
    }
}

fn status_to_stderr(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    let mut buf = Vec::new();
    let r = status(
        ctx,
        &mut Sinks {
            out: &mut buf,
            err: &mut std::io::sink(),
        },
    );
    for l in String::from_utf8_lossy(&buf).lines() {
        io.say(l);
    }
    r
}

/// Is the slot's lock held, by the holder this job started? `Ok(true)`, `Ok(false)` when not, `Err` when that is not known, and why.
fn held_by_us(ctx: &Ctx, home: &str, slot: &str, token: &str) -> Result<bool, String> {
    if owner_field(home, slot, "token")?.as_deref() != Some(token) {
        return Ok(false);
    }
    let called = dev_tool(
        ctx,
        &[
            "ci",
            "slot",
            "status",
            "--max",
            &slot_number(slot).to_string(),
            "--root",
            &native(home),
        ],
        Capture::Read,
        &[],
    )
    .map_err(|stop| stop.text)?;
    if called.code != 0 {
        return Err(format!("paddock-dev ended with {} (its message is above)", called.code));
    }
    let state = called.stdout.lines().find_map(|l| {
        let mut f = l.split_whitespace();
        (f.next() == Some(slot)).then(|| f.next().unwrap_or("").to_string())
    });
    Ok(state.as_deref() == Some("busy"))
}

/// `release`: removes the job's folders and gives the slot back (last step, `if: always()`); fails when a folder stays or the slot's holder
/// died during the job.
pub fn release(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    if is_linux(ctx)? {
        return Ok(());
    }
    // The S3 level's guard and the sccache server that holds the S3 secret end with the job, even when its stats step never ran.
    {
        let mut said = Vec::new();
        crate::ci_s3_guard::stop_job_cache(&ctx.env_snapshot(), &mut said);
        if !said.is_empty() {
            io.say(String::from_utf8_lossy(&said).trim_end());
        }
    }
    // The job's temp and socket folders go whether or not this job got a slot (acquire made them). The slot is given back also when one stays.
    let folders = tmpdir::remove(ctx, io).inspect_err(|e| io.say(&e.text));
    release_slot(ctx, io)?;
    folders.map_err(|_| Stop::silent(1))
}

fn release_slot(ctx: &Ctx, io: &mut Sinks<'_>) -> R<()> {
    let s = ctx.get(PADDOCK_CI_SLOT.name).unwrap_or("").to_string();
    let token = ctx.get(PADDOCK_CI_SLOT_TOKEN.name).unwrap_or("").to_string();
    if !valid_slot(&s) {
        io.say("job-isolation: this job holds no slot");
        return Ok(());
    }
    let home = match ci_home(ctx) {
        Ok(home) => home,
        Err(stop) => {
            io.say(&stop.text);
            return Ok(());
        }
    };
    let mut ok = true;
    match held_by_us(ctx, &home, &s, &token) {
        Err(why) => {
            ok = false;
            io.say(format!("::error::job-isolation: whether the holder of {s} is still there is not known, so this job's isolation could not be checked: {why}. Next step: run './dev ci slot status' in the repository on the runner."));
        }
        Ok(false) => {
            ok = false;
            io.say(format!("::error::job-isolation: the holder of {s} ended before the job did (killed with the job's processes?), so another job could have taken {s} meanwhile: this job's isolation was not guaranteed. See ADR 0025, \"Stalled holder\"."));
        }
        Ok(true) => match ctx.kept() {
            Ok(kept) => super::unused::sweep(ctx, &kept, &home, &Held(slot_number(&s)), io),
            // The sweep below reads the table again and fails with this.
            Err(stop) => io.say(&stop.text),
        },
    }
    // Only this job's own holder: release honours only its token.
    let released = dev_tool(
        ctx,
        &[
            "ci",
            "slot",
            "release",
            "--slot",
            &s,
            "--token",
            &token,
            "--root",
            &native(&home),
            "--timeout-secs",
            "30",
        ],
        Capture::Discard,
        &[],
    )?;
    if released.code != 0 {
        io.say(format!(
            "::warning::job-isolation: {s} did not let go in time (./dev ci slot status shows its holder)"
        ));
    }
    io.say(format!("job-isolation: released {s}"));
    // The slot is free before the tables are read: a table that cannot be read must not keep a slot held.
    let kept = ctx.kept()?;
    sweep(ctx, &kept, &home, Sweep::JobEnded, None, io)?;
    if ok { Ok(()) } else { Err(Stop::silent(1)) }
}

#[cfg(test)]
mod tests {
    use super::{affinity_key, free_bytes, held_by_us, owner_field};
    use crate::ci_isolation::testkit::{ctx, go};

    #[test]
    fn the_affinity_key_is_workflow_job_and_os_and_absent_without_a_workflow_or_job() {
        let key = |vars: &[(&str, &str)]| affinity_key(&ctx(vars));
        assert_eq!(
            key(&[("GITHUB_WORKFLOW", "CI"), ("GITHUB_JOB", "crate"), ("RUNNER_OS", "macOS")]).as_deref(),
            Some("CI/crate/macOS")
        );
        assert_eq!(key(&[("GITHUB_JOB", "crate")]), None, "no workflow name");
        assert_eq!(key(&[("GITHUB_WORKFLOW", "CI"), ("GITHUB_JOB", " ")]), None, "a blank job name");
    }

    #[test]
    fn slots_prints_the_default_and_the_configured_maximum() {
        assert_eq!(go(&ctx(&[]), &["slots"]).1, "4\n");
        assert_eq!(go(&ctx(&[("PADDOCK_CI_SLOTS", "7")]), &["slots"]).1, "7\n");
        let (code, out, err) = go(&ctx(&[("PADDOCK_CI_SLOTS", "many")]), &["slots"]);
        assert_eq!((code, out.as_str()), (1, ""));
        assert!(
            err.contains("::error::job-isolation: PADDOCK_CI_SLOTS must be a whole number above 0 (got 'many')"),
            "{err}"
        );
    }

    #[test]
    fn a_program_that_is_not_df_is_an_unmeasured_disk_not_a_free_one() {
        let c = ctx(&[("PADDOCK_DF", "/nonexistent/df")]);
        assert!(free_bytes(&c, "/").unwrap_err().contains("did not run"));
    }

    #[test]
    fn a_linux_container_takes_no_slot_and_releases_nothing() {
        let c = ctx(&[("RUNNER_OS", "Linux")]);
        let (code, out, err) = go(&c, &["acquire"]);
        assert_eq!((code, out.as_str()), (0, ""));
        assert!(err.contains("no slot in a Linux container"));
        assert_eq!(go(&c, &["release"]).0, 0);
    }

    /// The net under `ci sccache-stats`: the host job's last step stops the S3 level's server even when the stats step never ran.
    #[cfg(unix)]
    #[test]
    fn release_stops_the_s3_levels_guard_and_server() {
        use paddock_testkit::{Actions, StandIn};
        let d = crate::ci_host::canonical_tempdir();
        let calls = d.path().join("calls").display().to_string();
        StandIn::new(d.path(), "sccache")
            .answers(Actions::new().appends_with(&calls, "sccache {args}\n"))
            .install()
            .unwrap();
        let guard = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = guard.local_addr().unwrap().port().to_string();
        let path = format!("{}:/usr/bin:/bin", d.path().display());
        let c = ctx(&[
            ("RUNNER_OS", "macOS"),
            ("PATH", path.as_str()),
            ("PADDOCK_S3_GUARD_PORT", port.as_str()),
            ("SCCACHE_SERVER_PORT", "4501"),
        ]);
        let _ = go(&c, &["release"]);
        assert_eq!(
            std::fs::read_to_string(d.path().join("calls")).unwrap_or_default(),
            "sccache --stop-server\n"
        );
        assert!(guard.accept().is_ok(), "the guard got the stop request");
    }

    #[test]
    fn sweep_slot_refuses_to_run_outside_idle_run() {
        let (code, out, err) = go(&ctx(&[("RUNNER_OS", "macOS")]), &["sweep-slot", "all"]);
        assert_eq!((code, out.as_str()), (1, ""));
        assert!(err.contains("only under `dev ci slot idle-run`"), "{err}");
    }

    /// The folders of two idle slots go only as long as the free space is known to be too small. A file stands where the clones belong, so
    /// nobody can say what they hold: each sweep names it.
    #[cfg(unix)]
    #[test]
    fn a_sweep_stops_when_the_free_space_is_not_known_and_names_what_it_cannot_look_into() {
        use paddock_testkit::{Actions, StandIn};
        let d = crate::ci_host::canonical_tempdir();
        let home = d.path().join("home");
        for folder in ["target-x-0123456789-s1", "target-x-0123456789-s2"] {
            std::fs::create_dir_all(home.join(folder)).unwrap();
        }
        std::fs::write(home.join("src"), "").unwrap();
        let calls = d.path().join("calls");
        let dev = StandIn::new(d.path(), "dev")
            .answers(Actions::new().appends_with(&calls.display().to_string(), "{args}\n"))
            .install()
            .unwrap();
        let home = home.display().to_string();
        let c = ctx(&[
            ("RUNNER_OS", "macOS"),
            ("PADDOCK_CI_HOME", &home),
            ("PADDOCK_DEV", &dev.program().display().to_string()),
            ("PADDOCK_DF", "not-there/df"),
            ("PADDOCK_CI_IDLE_SLOT", "s3"),
        ]);
        let sweep = |floor| {
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut io = super::Sinks {
                out: &mut out,
                err: &mut err,
            };
            super::sweep(&c, &c.kept().unwrap(), &home, super::Sweep::All, floor, &mut io).unwrap();
            let swept = std::fs::read_to_string(&calls).unwrap().lines().count();
            std::fs::remove_file(&calls).unwrap();
            (swept, String::from_utf8(err).unwrap())
        };
        let (swept, err) = sweep(Some(1));
        assert!(swept == 1 && err.contains("so no further slot is cleared"), "{swept}: {err}");
        let (swept, err) = sweep(None);
        assert!(swept == 2 && err.contains("not everything is swept"), "{swept}: {err}");
        let (code, _, err) = go(&c, &["sweep-slot"]);
        assert!(code == 0 && err.contains("not everything is swept"), "{err}");
    }

    /// "The holder ended" is said only when that is known. A folder stands in the file's place, because no user can read that as a file.
    #[test]
    fn an_owner_file_that_cannot_be_read_is_not_a_holder_that_ended() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().display().to_string();
        std::fs::create_dir(d.path().join("slots")).unwrap();
        let file = d.path().join("slots/s1.owner");
        let c = ctx(&[]);
        assert_eq!(held_by_us(&c, &home, "s1", "t"), Ok(false), "no such file");
        std::fs::write(&file, "token=other\npid=\n").unwrap();
        assert_eq!(held_by_us(&c, &home, "s1", "t"), Ok(false));
        assert_eq!(owner_field(&home, "s1", "pid"), Ok(None));
        std::fs::remove_file(&file).unwrap();
        std::fs::create_dir(&file).unwrap();
        assert!(held_by_us(&c, &home, "s1", "t").unwrap_err().contains("s1.owner cannot be read"));
    }

    /// A slot whose owner file names another job's token, or can't be read, may be in use: its folders stay.
    #[test]
    fn a_slot_that_is_not_known_to_be_this_jobs_is_not_emptied() {
        let d = tempfile::tempdir().unwrap();
        let home = d.path().display().to_string();
        std::fs::create_dir(d.path().join("slots")).unwrap();
        let owner = d.path().join("slots/s1.owner");
        let folder = d.path().join("target-x-s1");
        std::fs::create_dir(&folder).unwrap();
        let df = paddock_testkit::StandIn::new(d.path(), "df")
            .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
            .stdout("disk 1 1 1024 1% /")
            .install()
            .unwrap();
        // The sweep of the idle slots meets the held one, and passes over it.
        let dev = paddock_testkit::StandIn::new(d.path(), "dev").install().unwrap();
        let c = ctx(&[
            ("PADDOCK_DF", &df.program().display().to_string()),
            ("PADDOCK_DEV", &dev.program().display().to_string()),
            ("PADDOCK_CI_SLOTS", "1"),
        ]);
        let table = "target target-{name}-{slot} slot\n# daily: target-run-test-{slot} delete=on\n";
        let kept = crate::ci_isolation::table::parse_kept(table).unwrap();
        let daily = d.path().join("target-run-test-s1");
        std::fs::create_dir(&daily).unwrap();
        paddock_env::cachedir::ensure(&daily).unwrap();
        let yesterday = std::time::SystemTime::now() - std::time::Duration::from_secs(86_400);
        paddock_env::file_time::set_modified(&daily.join(paddock_env::cachedir::FILE_NAME), yesterday).unwrap();
        for (unreadable, why) in [(false, "its holder has ended"), (true, "cannot be read")] {
            if unreadable {
                std::fs::remove_file(&owner).unwrap();
                std::fs::create_dir(&owner).unwrap();
            } else {
                std::fs::write(&owner, "token=another\n").unwrap();
            }
            let (mut out, mut err) = (Vec::new(), Vec::new());
            let mut io = super::Sinks {
                out: &mut out,
                err: &mut err,
            };
            let emptied = super::make_room(&c, &kept, &home, ("s1", "mine"), 50 << 30, &mut io).unwrap();
            let said = String::from_utf8(err).unwrap();
            assert!(!emptied && said.contains(why), "{said}");
            assert!(folder.try_exists().unwrap(), "{said}");

            let mut err = Vec::new();
            let mut io = super::Sinks {
                out: &mut out,
                err: &mut err,
            };
            super::begin_the_day(&c, &kept, &home, ("s1", "mine"), &mut io);
            let said = String::from_utf8(err).unwrap();
            assert!(
                said.contains("the daily folder of this job's own slot s1 stays") && said.contains(why),
                "{said}"
            );
            assert!(daily.try_exists().unwrap(), "{said}");
        }
    }

    #[test]
    fn a_tool_that_cannot_be_pinned_says_why() {
        let missing = ctx(&[("PADDOCK_DEV", "/nonexistent/dev")]);
        let why = super::pin_tool(&missing).unwrap_err();
        assert!(why.contains("/nonexistent/dev"), "{why}");
        let mut unplaced = ctx(&[]);
        unplaced.exe = Err("the program was deleted".into());
        assert_eq!(super::pin_tool(&unplaced), Err("the program was deleted".to_string()));
        assert!(unplaced.exe().unwrap_err().text.contains("the program was deleted"));
    }
}
