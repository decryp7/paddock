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
use crate::disk::config::gib;
use crate::env_health::folders::hold_locks;
use crate::safe_remove::whole::delete_together;
use devkit_build_sweep::unused::{Idle, Looked, look_and_note_day};
use paddock_ci_config::settings::PADDOCK_BUILD_FOLDER;
use std::path::Path;
use std::time::{Duration, Instant, SystemTime};

/// How long the look may take, and how long the sizes are added up. A folder of 13,000 units is read in seconds.
const LOOK: Duration = Duration::from_secs(60);

/// How long units are deleted at the end of one job; the rest goes on the next day.
const DELETE: Duration = Duration::from_secs(300);

/// Deletes the units of this job's build folder that no job uses any more, or says how much that would be.
pub(super) fn sweep(ctx: &Ctx, kept: &Kept, home: &str, held: &Held, io: &mut Sinks<'_>) {
    let line = kept.slot_layouts().find(|l| l.kind == "target");
    // A job that sets no marks (a release) can't say what it used.
    let marks = ctx.get(devkit_build_sweep::marks::VARIABLE.0);
    let (Some(unused), Some(_), Some(folder)) = (line.and_then(|l| l.unused), marks, ctx.get(PADDOCK_BUILD_FOLDER.name)) else {
        return;
    };
    let path = Path::new(folder);
    let name = path.file_name().unwrap_or(path.as_os_str()).to_string_lossy();
    let said = match cmd_owns(ctx, &[folder.to_string(), "target".to_string()]) {
        Err(stop) if stop.text.is_empty() => Err("it is no kept build folder of this job's slot".to_string()),
        Err(stop) => Err(stop.text),
        Ok(()) => sweep_folder(path, unused, &going(Path::new(home), held.0)),
    };
    match said {
        Ok(Some(said)) => io.say(format!("job-isolation: build folder {name}: {said}")),
        Ok(None) => {}
        Err(why) => io.say(format!("job-isolation: build folder {name}: no unused build file goes: {why}")),
    }
}

/// What a sweep of `folder` did, in words; `None` when it was swept today already.
fn sweep_folder(folder: &Path, unused: Unused, going: &Path) -> Result<Option<String>, String> {
    let _no_build = hold_locks(folder)?;
    let Some(looked) = look_and_note_day(folder, unused.days, SystemTime::now(), LOOK)? else {
        return Ok(None);
    };
    let Looked { units, days, idle } = looked;
    if days <= unused.days {
        return Ok(Some(format!(
            "days of use counted so far: {days}. On day {} the unused ones of its {units} units can go",
            unused.days + 1
        )));
    }
    if idle.is_empty() {
        return Ok(Some(format!(
            "each of its {units} units was used on one of the last {} days on which it was used",
            unused.days
        )));
    }
    let of = format!(
        "{} of {units} units were used on none of the last {} days on which it was used",
        idle.len(),
        unused.days
    );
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
