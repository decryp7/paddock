//! What switches the watcher on and off: three entries in the settings that Claude Code keeps for this person and this project.
//!
//! The file belongs to the person and to Claude Code (<https://code.claude.com/docs/en/hooks>, read on 29 December 2026). Nothing here writes
//! it. Everything that stands in it stays as it is, except entries that call our hook, and no message repeats what stands there.

use super::session::LINE;
use paddock_env::{There, there};
use serde_json::{Map, Value, json};
use std::path::Path;

/// The file, from the main checkout. Git ignores it.
pub const FILE: &str = ".claude/settings.local.json";
/// The one that all share. An entry that stands in both runs once.
const SHARED: &str = ".claude/settings.json";
/// What a person types to switch it on. The file may hold secrets, so the new one is for its owner alone,
/// also when an older try left one; and only a whole one takes its place.
pub const ON: &str =
    "(umask 077; rm -f .claude/new.json; ./dev next settings > .claude/new.json) && mv .claude/new.json .claude/settings.local.json";

/// An entry with this in its command is ours, also one of an older version.
const OURS: &str = "/dev next hook";
/// Seconds, from the start of the line. More than a build, the asking for the place and the watch take together, so that the watcher ends by
/// itself: one that Claude Code ends says nothing. While the computer sleeps, only the clock of Claude Code decides.
const WATCH: u32 = 100_000;
/// The other two only write one line, but first `./dev` may wait an hour each for two other runs that build the tool, then build it, and the hook
/// may wait for the place ([`super::folder::HOOK_WAITS`]). By itself Claude Code gives `Interrupt` 30 seconds, and an Esc that nobody noted
/// would be answered with a wake-up. For `StopFailure` it keeps no time, because that one runs in the background.
const NOTE: u32 = 14_400;

/// The events with our entry in each. Claude Code ignores how a hook of the last two ends, so only the first one can wake. A prompt can follow
/// while the one of `Interrupt` runs; the page doesn't say so of `StopFailure`, so that one runs in the background.
fn entries() -> [(&'static str, Value); 3] {
    let command = |more: Value| {
        let mut entry = json!({"type": "command", "command": LINE});
        if let (Some(entry), Value::Object(more)) = (entry.as_object_mut(), more) {
            entry.extend(more);
        }
        entry
    };
    [
        ("Stop", command(json!({"asyncRewake": true, "timeout": WATCH}))),
        ("StopFailure", command(json!({"async": true, "timeout": NOTE}))),
        ("Interrupt", command(json!({"timeout": NOTE}))),
    ]
}

/// What stands in the settings of our entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Stands {
    /// All three, as this version writes them.
    All,
    /// Some, or those of another version.
    Older,
    /// Nothing calls our hook.
    Nothing,
}

/// The settings of one file, whole.
#[derive(Debug, Clone)]
pub struct Whole {
    all: Map<String, Value>,
    /// Why it can't be written again.
    lossy: Option<String>,
}

impl Whole {
    /// Those of a person who has no such file yet.
    pub fn empty() -> Whole {
        Whole {
            all: Map::new(),
            lossy: None,
        }
    }

    /// Reads the text of the file.
    ///
    /// # Errors
    /// It is damaged. Its words are not repeated: they can hold a secret.
    pub fn parse(text: &str) -> Result<Whole, String> {
        match serde_json::from_str(text) {
            Ok(Value::Object(all)) => Ok(Whole { all, lossy: lossy(text) }),
            Ok(_) => Err("it holds something else than settings".into()),
            Err(e) => Err(format!("it is damaged at line {}, column {}", e.line(), e.column())),
        }
    }

    /// Whether the person switched off every hook in this file.
    pub fn all_off(&self) -> bool {
        self.all.get("disableAllHooks") == Some(&Value::Bool(true))
    }

    /// What stands there of our entries.
    pub fn stands(&self) -> Stands {
        let found = |event: &str| -> Vec<&Value> {
            let groups = self.all.get("hooks").and_then(|h| h.get(event)).and_then(Value::as_array);
            let hooks = groups.into_iter().flatten().filter_map(|g| g.get("hooks")?.as_array());
            hooks.flatten().filter(|h| ours(h)).collect()
        };
        let all = entries().map(|(event, entry)| (found(event), entry));
        if all.iter().all(|(found, entry)| found == &[entry]) {
            Stands::All
        } else if all.iter().all(|(found, _)| found.is_empty()) {
            Stands::Nothing
        } else {
            Stands::Older
        }
    }

    /// The same with our three entries, each once.
    ///
    /// # Errors
    /// The hooks have another form than the one known here, or a number would come back changed.
    pub fn with(self) -> Result<Whole, String> {
        self.comes_back()?;
        if self.stands() == Stands::All {
            return Ok(self);
        }
        let mut whole = self.without()?;
        let hooks = whole.all.entry("hooks").or_insert_with(|| json!({}));
        for (event, entry) in entries() {
            let groups = hooks.as_object_mut().map(|h| h.entry(event).or_insert_with(|| json!([])));
            let groups = groups.and_then(Value::as_array_mut).ok_or_else(|| odd(event))?;
            groups.push(json!({"hooks": [entry]}));
        }
        Ok(whole)
    }

    /// The same without our entries. What only held them goes with them.
    ///
    /// # Errors
    /// The hooks have another form than the one known here, or a number would come back changed.
    pub fn without(mut self) -> Result<Whole, String> {
        self.comes_back()?;
        let Some(hooks) = self.all.get_mut("hooks") else {
            return Ok(self);
        };
        let hooks = hooks.as_object_mut().ok_or("`hooks` has another form than the one known here")?;
        let mut taken = false;
        for (event, _) in entries() {
            let Some(groups) = hooks.get_mut(event) else { continue };
            let groups = groups.as_array_mut().ok_or_else(|| odd(event))?;
            let before = groups.len();
            groups.retain_mut(|group| {
                let Some(inner) = group.get_mut("hooks").and_then(Value::as_array_mut) else {
                    return true;
                };
                let all = inner.len();
                inner.retain(|hook| !ours(hook));
                taken |= inner.len() < all;
                inner.len() == all || !inner.is_empty()
            });
            if groups.is_empty() && before > 0 {
                // `remove` would put the last event into this place.
                hooks.shift_remove(event);
            }
        }
        if taken && hooks.is_empty() {
            self.all.shift_remove("hooks");
        }
        Ok(self)
    }

    fn comes_back(&self) -> Result<(), String> {
        self.lossy.clone().map_or(Ok(()), Err)
    }

    /// As a file.
    pub fn text(&self) -> String {
        format!("{:#}\n", Value::Object(self.all.clone()))
    }
}

/// Where the first number of `text`, which is JSON, stands that would come back in another form, such as one of 25 digits; `None`: none would.
fn lossy(text: &str) -> Option<String> {
    let (mut in_text, mut escaped, mut number) = (false, false, String::new());
    let (mut line, mut column) = (1, 0);
    for c in text.chars().chain(['\n']) {
        if !in_text && matches!(c, '0'..='9' | '+' | '-' | '.' | 'e' | 'E') {
            // The `e` of `true` and `false` begins no number.
            if !number.is_empty() || matches!(c, '0'..='9' | '-') {
                number.push(c);
            }
        } else if !number.is_empty() {
            let again = serde_json::from_str::<Value>(&number).map(|n| n.to_string());
            // conformance: dropped-error — what is no number for this reader does not come back either, and that is all it says
            if !again.is_ok_and(|again| again == number) {
                return Some(format!(
                    "the number that ends at line {line}, column {column} would not come back as it stands there. Write it in its plain form, such as 100000 for 1e5"
                ));
            }
            number.clear();
        }
        (in_text, escaped) = match c {
            _ if escaped => (in_text, false),
            '\\' => (in_text, in_text),
            '"' => (!in_text, false),
            _ => (in_text, false),
        };
        (line, column) = if c == '\n' { (line + 1, 0) } else { (line, column + 1) };
    }
    None
}

fn odd(event: &str) -> String {
    format!("`hooks.{event}` has another form than the one known here")
}

fn ours(hook: &Value) -> bool {
    hook.get("command").and_then(Value::as_str).is_some_and(|line| line.contains(OURS))
}

/// Reads one settings file; `None`: there is no such file.
///
/// # Errors
/// It can't be read, or it is damaged.
pub fn read(path: &Path) -> Result<Option<Whole>, String> {
    let said = |why: String| format!("{}: {why}", path.display());
    match there(std::fs::read_to_string(path)) {
        There::No => Ok(None),
        There::Yes(text) => Whole::parse(&text).map(Some).map_err(said),
        There::NotKnown(why) => Err(said(format!("it can't be read: {why}"))),
    }
}

/// What `./dev next` says about the switch in the main checkout at `primary`; `None`: it is on.
pub fn line(primary: &Path) -> Option<String> {
    let type_it = format!("In a terminal of your own, in {}, type: {ON}", primary.display());
    let mut stands = Stands::Nothing;
    for file in [FILE, SHARED] {
        match read(&primary.join(file)) {
            Err(why) => {
                return Some(format!(
                    "  whether the watcher is switched on is not known: {why}. Repair that file"
                ));
            }
            Ok(Some(all)) if all.all_off() => {
                return Some(format!(
                    "  every hook is switched off by `disableAllHooks` in {file}, those of the watcher too"
                ));
            }
            Ok(Some(all)) => match all.stands() {
                Stands::All => stands = Stands::All,
                Stands::Older if stands == Stands::Nothing => stands = Stands::Older,
                Stands::Older | Stands::Nothing => {}
            },
            Ok(None) => {}
        }
    }
    match stands {
        Stands::All => None,
        Stands::Older => Some(format!("  the watcher was switched on by another version. {type_it}")),
        Stands::Nothing => Some(format!("  the watcher is not switched on. {type_it}")),
    }
}

#[cfg(test)]
#[path = "switch_tests.rs"]
mod tests;
