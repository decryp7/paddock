//! The files beside the earlier Dyno's database that come along: its settings, the results of its benchmarks and the user's lists of
//! internet addresses.

use super::lists;
use crate::files;
use crate::paths::Dirs;
use crate::store::Store;
use dyno_core::bench::BenchHistory;
use dyno_core::old_history::{FileBecame, NotTaken, SwitchedOff, TakenFile, TakenFiles};
use dyno_core::settings::Settings;
use paddock_env::{there, There};
use serde::{Deserialize, Serialize};
use std::cell::Cell;
use std::path::Path;

/// The largest file with settings or benchmarks. The agent's own limit.
const SMALL: u64 = files::MAX_BYTES;

/// Copies each file that this Dyno doesn't have, and counts the plugins. `taken` holds what earlier starts did, and is noted after each file:
/// at the next try a copied file is this Dyno's own, and nobody could tell any more what was switched off in it.
///
/// # Errors
/// A file can't be read or written. The next start tries again.
pub fn copy(old: &Path, dirs: &Dirs, store: &Store, taken: &mut TakenFiles) -> Result<(), NotTaken> {
    let held_back = Cell::new(false);
    let settings = one(
        &old.join("settings.json"),
        &dirs.settings(),
        SMALL,
        |text| {
            held_back.set(critical_held_back(text));
            dyno_core::settings::parse(text)
        },
        |settings| {
            let (quiet, off) = quiet(settings);
            taken.switched_off = off;
            taken.critical_heard = held_back.get();
            quiet
        },
    )?;
    note(store, taken, "settings.json", settings)?;
    let benchmarks = one(
        &old.join("benchmarks.json"),
        &dirs.benchmarks(),
        SMALL,
        BenchHistory::parse,
        |all| all,
    )?;
    note(store, taken, "benchmarks.json", benchmarks)?;
    let lists = one(
        &old.join("intel-lists.json"),
        &dirs.intel_lists(),
        crate::intel_centre::MAX_FILE,
        lists::parse,
        |mut lists| {
            taken.lists_without_key = lists::without_keys(&mut lists);
            lists
        },
    )?;
    note(store, taken, "intel-lists.json", lists)?;
    taken.plugins = match plugins(&old.join("plugins")) {
        Ok(count) => Some(count),
        Err(why) => {
            log::warn!(Why = why.to_string().as_str(); "Earlier Dyno: its plugins can't be counted");
            None
        }
    };
    Ok(())
}

/// Notes what became of a file, in `taken` and in the database.
fn note(store: &Store, taken: &mut TakenFiles, name: &str, became: FileBecame) -> Result<(), NotTaken> {
    match taken.files.iter_mut().find(|file| file.name == name) {
        // It is this Dyno's own since the earlier start, or the user made one after the earlier Dyno's could not be used.
        Some(before) if became == FileBecame::OwnKept && before.became != FileBecame::NotThere => return Ok(()),
        Some(before) => before.became = became,
        None => taken.files.push(TakenFile { name: name.into(), became }),
    }
    let note = serde_json::to_string(taken).map_err(|e| NotTaken::Other(e.to_string()))?;
    store.set_meta(super::FILES, &note).map_err(|e| NotTaken::Other(e.to_string()))
}

/// How many plugins there are: a folder with a `plugin.toml` each.
fn plugins(folder: &Path) -> std::io::Result<u32> {
    let entries = match there(std::fs::read_dir(folder)) {
        There::Yes(entries) => entries,
        There::No => return Ok(0),
        There::NotKnown(why) => return Err(why),
    };
    let mut count = 0;
    for entry in entries {
        match there(std::fs::metadata(entry?.path().join("plugin.toml"))) {
            There::Yes(_) => count += 1,
            There::No => {}
            // A file beside the plugins' folders.
            There::NotKnown(why) if why.kind() == std::io::ErrorKind::NotADirectory => {}
            There::NotKnown(why) => return Err(why),
        }
    }
    Ok(count)
}

/// Whether the quiet hours in this text hold back critical alarms too: a setting that this Dyno doesn't have.
fn critical_held_back(settings: &str) -> bool {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Text {
        alarms: Alarms,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Alarms {
        quiet: Quiet,
    }
    #[derive(Deserialize, Default)]
    #[serde(default, rename_all = "camelCase")]
    struct Quiet {
        critical_bypass: Option<bool>,
    }
    // conformance: dropped-error — a text that can't be read is not taken over, and its reader says why
    serde_json::from_str::<Text>(settings).is_ok_and(|text| text.alarms.quiet.critical_bypass == Some(false))
}

/// The settings without what starts, stops or wakes something by itself. The earlier Dyno may still do that, and two would meet.
fn quiet(mut settings: Settings) -> (Settings, Vec<SwitchedOff>) {
    let power = &mut settings.power;
    let off = [
        (&mut settings.launch_at_login, SwitchedOff::StartAtLogin),
        (&mut power.idle.enabled, SwitchedOff::SleepWhenIdle),
        (&mut power.timed.enabled, SwitchedOff::SleepAtATime),
        (&mut power.wake.enabled, SwitchedOff::PlannedWakes),
    ]
    .into_iter()
    .filter_map(|(on, what)| std::mem::take(on).then_some(what))
    .collect();
    (settings, off)
}

fn one<T: Serialize>(
    old: &Path,
    own: &Path,
    largest: u64,
    parse: impl Fn(&str) -> (T, Option<String>),
    mut change: impl FnMut(T) -> T,
) -> Result<FileBecame, NotTaken> {
    let name = old.file_name().unwrap_or_default().display();
    let failed = |e: std::io::Error| NotTaken::Other(format!("its file {name} can't be copied ({e})."));
    match there(std::fs::symlink_metadata(own)) {
        There::Yes(_) => return Ok(FileBecame::OwnKept),
        There::No => {}
        There::NotKnown(why) => return Err(failed(why)),
    }
    let mut backup = old.as_os_str().to_owned();
    backup.push(".bak");
    let mut became = FileBecame::NotThere;
    for from in [old, Path::new(&backup)] {
        let text = match text(from, largest).map_err(failed)? {
            Text::Read(text) => text,
            Text::NotThere => continue,
            Text::TooLarge => {
                became = FileBecame::Unusable("it is too large".into());
                continue;
            }
        };
        match parse(&text) {
            (value, None) => {
                files::save(own, &change(value)).map_err(failed)?;
                return Ok(FileBecame::Copied);
            }
            (_, Some(why)) => became = FileBecame::Unusable(why),
        }
    }
    Ok(became)
}

enum Text {
    Read(String),
    NotThere,
    TooLarge,
}

fn text(file: &Path, largest: u64) -> std::io::Result<Text> {
    match there(std::fs::metadata(file)) {
        There::No => Ok(Text::NotThere),
        There::NotKnown(why) => Err(why),
        There::Yes(found) if found.len() > largest => Ok(Text::TooLarge),
        There::Yes(_) => std::fs::read(file).map(|bytes| Text::Read(String::from_utf8_lossy(&bytes).into_owned())),
    }
}
