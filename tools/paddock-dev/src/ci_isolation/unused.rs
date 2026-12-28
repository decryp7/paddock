//! At the end of a job: the build files in its kept build folder that no job uses any more (roadmap 1714).
//!
//! Which ones they are says [`devkit_build_sweep::unused`]; after how many days, and whether they go, says the line of the folder's kind in
//! `kept-folders.txt` ([`super::table::Unused`]). Nobody else builds in the folder meanwhile: the job still holds its slot, which the caller
//! shows with a [`Held`], and cargo's own locks are taken here. A unit goes by way of the slot's place for folders that are being deleted,
//! its fingerprint first, so a job that is ended half way leaves nothing that cargo takes for finished. Nothing here fails a job.

use super::folders::{cmd_owns, going};
use super::slotflow::Held;
use super::table::{Kept, Unused};
use super::{Ctx, Sinks};
use crate::ci_host::build_folder::{began_file, used_line};
use crate::disk::config::gib;
use crate::env_health::folders::hold_locks;
use crate::safe_remove::whole::delete_together;
use devkit_build_sweep::units::Units;
use devkit_build_sweep::unused::{Idle, Looked};
use paddock_ci_config::settings::PADDOCK_BUILD_FOLDER;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// How long the one reading of the folder may take, and how long the sizes are added up. A folder of 12,981 units took 1.4 s on the Mac (job 93492).
const LOOK: Duration = Duration::from_secs(60);

/// How long units are deleted at the end of one job; the rest goes on the next day.
const DELETE: Duration = Duration::from_secs(300);

/// Says what this job used of its build folder, and deletes the units that no job uses any more, or says how much that would be. The folder is
/// read once for both.
pub(super) fn sweep(ctx: &Ctx, kept: &Kept, home: &str, held: &Held, io: &mut Sinks<'_>) {
    // A job that sets no marks (a release) can't say what it used.
    let marks = ctx.get(devkit_build_sweep::marks::VARIABLE.0);
    let (Some(_), Some(folder)) = (marks, ctx.get(PADDOCK_BUILD_FOLDER.name)) else {
        return;
    };
    let path = Path::new(folder);
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let stays = |why: &str| format!("job-isolation: build folder {name}: no unused build file goes: {why}");
    if let Err(stop) = cmd_owns(ctx, &[folder.to_string(), "target".to_string()]) {
        // It says no without a word.
        let no = stop.text.is_empty().then_some("it is no kept build folder of this job's slot");
        return io.say(stays(no.unwrap_or(&stop.text)));
    }
    // Taken before the folder is read, so that nobody builds between the look and the delete.
    let no_build = hold_locks(path);
    let units = match Units::read(path, LOOK) {
        Ok(units) => units,
        Err(why) => return io.say(stays(&format!("what is in it is not known: {why}"))),
    };
    let began = began_file(ctx.get("RUNNER_TEMP"));
    io.say(format!("job-isolation: {}", used_line(&name, &units, began.as_deref())));
    let Some(unused) = kept.slot_layouts().find(|l| l.kind == "target").and_then(|l| l.unused) else {
        return;
    };
    let said = no_build.and_then(|_locks| sweep_units(units, unused, &going(Path::new(home), held.0)));
    match said {
        Ok(Some(said)) => io.say(format!("job-isolation: build folder {name}: {said}")),
        Ok(None) => {}
        Err(why) => io.say(stays(&why)),
    }
}

/// What a sweep of a folder with these `units` did, in words; `None` when it was swept today already. The caller holds cargo's locks.
fn sweep_units(units: Units, unused: Unused, going: &Path) -> Result<Option<String>, String> {
    let Some(looked) = units.note_day_and_find_idle(unused.days, SystemTime::now())? else {
        return Ok(None);
    };
    let Looked { units, days, idle } = looked;
    let from = |n: usize| days.get(n).map_or_else(|| "?".to_string(), |day| date(*day));
    // Today doesn't count, and neither does the first day, up to which marks may be missing.
    let needed = unused.days + 2;
    if days.len() < needed {
        return Ok(Some(format!(
            "it was used on {} day(s), counted from {}. After {} more such day(s) the unused ones of its {units} units can go",
            days.len(),
            from(0),
            needed - days.len()
        )));
    }
    let last = format!(
        "the last {} days before today on which the folder was used, counted from {}",
        unused.days,
        from(days.len() - 1 - unused.days)
    );
    if idle.is_empty() {
        return Ok(Some(format!("each of its {units} units was used on one of {last}, or today")));
    }
    let of = format!("{} of {units} units were used on none of {last}, and not today", idle.len());
    if !unused.delete {
        let size = size(&idle, LOOK)?;
        return Ok(Some(format!(
            "{of}: {size}. Nothing was deleted (`delete=off` in kept-folders.txt)"
        )));
    }
    // clock: matter — a job isn't held up by its clean-up; what is left goes on another day, and the line says how many
    let end = Instant::now() + DELETE;
    let (all, mut gone, mut stay) = (idle.len(), 0, Vec::new());
    for unit in idle {
        if Instant::now() >= end {
            break;
        }
        match remove(unit, going) {
            Ok(()) => gone += 1,
            Err(why) => stay.push(why),
        }
    }
    let mut said = format!("{of}; {gone} were deleted");
    let left = all - gone - stay.len();
    if left > 0 {
        said += &format!(", {left} are left for another day: {} s are over", DELETE.as_secs());
    }
    if let Some(why) = stay.first() {
        said += &format!(", {} stay, the first because: {why}", stay.len());
    }
    Ok(Some(said))
}

/// A day as a date.
fn date(day: u64) -> String {
    let at = i64::try_from(day).ok().and_then(|day| day.checked_mul(24 * 3600));
    match at.map(jiff::Timestamp::from_second) {
        Some(Ok(at)) => at.strftime("%Y-%m-%d").to_string(),
        // conformance: dropped-error — a number that is no date is shown as it is
        Some(Err(_)) | None => format!("day {day} since 1970"),
    }
}

/// The one place that deletes a unit.
fn remove(unit: Idle, going: &Path) -> Result<(), String> {
    unit.go(|places| delete_together(places, going).map_err(|left| left.to_string()))
}

/// How much `units` hold, in words.
fn size(units: &[Idle], limit: Duration) -> Result<String, String> {
    // clock: matter — a job isn't held up to count bytes; the sum says that it is not the whole
    let end = Instant::now() + limit;
    let mut sum = 0;
    for unit in units {
        if Instant::now() >= end {
            return Ok(format!("at least {} (not all were measured in {} s)", gib(sum), limit.as_secs()));
        }
        sum += unit.bytes()?;
    }
    Ok(format!("about {}", gib(sum)))
}
