//! The files beside the earlier Dyno's database that come along: its settings, the results of its benchmarks and the user's lists of
//! internet addresses.

use super::lists;
use crate::files;
use crate::paths::Dirs;
use dyno_core::bench::BenchHistory;
use dyno_core::old_history::{FileBecame, NotTaken, TakenFile};
use dyno_core::settings::Settings;
use paddock_env::{there, There};
use serde::Serialize;
use std::path::Path;

/// The largest file with settings or benchmarks. The agent's own limit.
const SMALL: u64 = files::MAX_BYTES;

/// What was copied.
pub struct Copied {
    pub files: Vec<TakenFile>,
    pub lists_without_key: u32,
    pub plugins: Option<u32>,
}

/// Copies each file that this Dyno doesn't have, and counts the plugins.
///
/// # Errors
/// A file can't be read or written. Nothing is noted then, so the next start tries again; what was copied before is this Dyno's own by then.
pub fn copy(old: &Path, dirs: &Dirs) -> Result<Copied, NotTaken> {
    let mut lists_without_key = 0;
    let settings = one(
        &old.join("settings.json"),
        &dirs.settings(),
        SMALL,
        dyno_core::settings::parse,
        quiet,
    )?;
    let benchmarks = one(
        &old.join("benchmarks.json"),
        &dirs.benchmarks(),
        SMALL,
        BenchHistory::parse,
        |all| all,
    )?;
    let lists = one(
        &old.join("intel-lists.json"),
        &dirs.intel_lists(),
        crate::intel_centre::MAX_FILE,
        lists::parse,
        |mut lists| {
            lists_without_key = lists::without_keys(&mut lists);
            lists
        },
    )?;
    let named = |name: &str, became| TakenFile { name: name.into(), became };
    let plugins = match plugins(&old.join("plugins")) {
        Ok(count) => Some(count),
        Err(why) => {
            log::warn!(Why = why.to_string().as_str(); "Earlier Dyno: its plugins can't be counted");
            None
        }
    };
    Ok(Copied {
        files: vec![
            named("settings.json", settings),
            named("benchmarks.json", benchmarks),
            named("intel-lists.json", lists),
        ],
        lists_without_key,
        plugins,
    })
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

/// The settings without what starts, stops or wakes something by itself. The earlier Dyno may still do that, and two would meet.
fn quiet(mut settings: Settings) -> Settings {
    settings.launch_at_login = false;
    settings.power.idle.enabled = false;
    settings.power.timed.enabled = false;
    settings.power.wake.enabled = false;
    settings
}

fn one<T: Serialize>(
    old: &Path,
    own: &Path,
    largest: u64,
    parse: impl Fn(&str) -> (T, Option<String>),
    mut change: impl FnMut(T) -> T,
) -> Result<FileBecame, NotTaken> {
    let failed = |e: std::io::Error| NotTaken::Other(e.to_string());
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
