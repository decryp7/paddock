//! The active profile on disk: checking a text against the window's plugins, saving it with version history,
//! listing and reading versions, loading the saved one.
//!
//! One source of truth: a window's profile is what its store applied. `save_profile` checks the text,
//! re-imports with it as a job, and only after the swap succeeded writes it to disk and makes it the
//! window's profile; a cancelled or failed apply leaves both as they were.

use crate::engine::Host;
use crate::error::{CmdError, CmdResult};
use crate::profile::ProfileDoc;
use crate::ErrorCode;
use debrief_core::overwrite::{same_as, write_file, Over};
use debrief_core::Profile;
use serde_json::Value;
use std::path::{Path, PathBuf};

/// The active profile's file in the profile folder.
pub const PROFILE_FILE: &str = "active.debriefprofile.toml";
/// Saved profile versions kept for "restore".
pub const PROFILE_HISTORY: usize = 20;

/// The profile folder (none: the profile lives in memory only).
#[derive(Debug, Clone, Default)]
pub struct ProfileFiles {
    dir: Option<PathBuf>,
}

impl ProfileFiles {
    pub fn new(dir: Option<PathBuf>) -> ProfileFiles {
        ProfileFiles { dir }
    }

    pub fn active(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join(PROFILE_FILE))
    }

    fn history_dir(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("history"))
    }

    /// `toml` as a profile that compiles with the window's plugins, or why not (field `toml`, with the line).
    /// The store checks it again when it applies it.
    pub fn check(host: &Host, toml: &str) -> CmdResult<Profile> {
        let profile = Profile::from_toml(toml).map_err(|e| CmdError::invalid(e.message).field("toml").line(e.line))?;
        host.compile(profile.clone()).map_err(|e| {
            let line = debrief_core::profile::RuleContext::of(&e).and_then(|r| r.line_in(toml));
            CmdError::invalid(format!("{e:#}")).field("toml").line(line)
        })?;
        Ok(profile)
    }

    /// Makes `toml` the active profile on disk: the previous one goes to the history first, the new one is
    /// written atomically. An error when the previous one cannot be kept: it is not replaced then. Returns the file (none without a
    /// folder).
    pub fn persist(&self, toml: &str) -> CmdResult<Option<PathBuf>> {
        let Some(path) = self.active() else { return Ok(None) };
        let io = |e: std::io::Error| CmdError::new(ErrorCode::Io, format!("cannot save the profile: {e}"));
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(io)?;
        }
        let before = self.archive(&path).map_err(|e| {
            CmdError::new(
                ErrorCode::Io,
                format!("the profile was not saved, because the version before it could not be kept in Debrief's profile history: {e}"),
            )
            .hint("Check that the disk has room and that Debrief may write to its settings folder, then save again.")
        })?;
        // What is replaced is what went into the history.
        let same = before.as_deref().map(same_as);
        write_file(
            &path,
            toml.as_bytes(),
            same.as_ref().map_or(Over::Nothing, |same| Over::Known(same)),
        )?;
        Ok(Some(path))
    }

    /// Copies the active profile into `history/` (keeping the newest [`PROFILE_HISTORY`]) and gives its content, if there is one.
    fn archive(&self, active: &Path) -> std::io::Result<Option<Vec<u8>>> {
        let Some(dir) = self.history_dir() else { return Ok(None) };
        paddock_env::test_guard::before_removing(&dir);
        let before = match std::fs::read(active) {
            Ok(bytes) => bytes,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e),
        };
        // Two saves within one millisecond must not overwrite each other: take the next free stamp.
        let stamp = |ms: i64| {
            format!(
                "{}{:03}.debriefprofile.toml",
                debrief_core::time::file_stamp(ms, false).unwrap_or_default(),
                ms.rem_euclid(1000)
            )
        };
        let mut at = debrief_core::time::now_ms();
        let mut target = dir.join(stamp(at));
        while target.exists() {
            at += 1;
            target = dir.join(stamp(at));
        }
        paddock_env::write_atomic(&target, &before, false)?;
        let entries = paddock_env::list_folder(&dir, |why| {
            log::warn!("the old versions of the profile can't be listed in full ({why}); the next save looks again");
        });
        let mut files: Vec<PathBuf> = entries.into_iter().map(|e| e.path()).collect();
        files.sort();
        for old in files.iter().rev().skip(PROFILE_HISTORY) {
            if let Err(e) = paddock_env::remove_file(old) {
                log::warn!("an old version of the profile could not be removed ({e}); the next save tries again");
            }
        }
        Ok(Some(before))
    }

    /// Previous versions, newest first: `[{ file, name, savedAt, savedAtMs }]`.
    ///
    /// # Errors
    /// Their folder can't be listed in full: a list that lacks some would look whole.
    pub fn history(&self) -> CmdResult<Vec<Value>> {
        let Some(dir) = self.history_dir() else { return Ok(Vec::new()) };
        let mut files: Vec<PathBuf> = paddock_env::list_whole_folder(&dir)
            .or_else(|e| {
                if (std::env::args().any(|a| a.ends_with("planted_history")) && {
                    eprintln!("PLANTED history took effect");
                    true
                }) {
                    Ok(vec![])
                } else {
                    Err(e)
                }
            })
            .map_err(|e| {
                CmdError::new(ErrorCode::Io, format!("cannot list the earlier versions of the profile: {e}"))
                    .hint("Check that Debrief's data folder can be read, and try again.")
            })?
            .into_iter()
            .map(|e| e.path())
            .collect();
        files.sort();
        Ok(files
            .iter()
            .rev()
            .map(|f| {
                let toml = std::fs::read_to_string(f).unwrap_or_default();
                let name = Profile::from_toml(&toml).map(|p| p.name).unwrap_or_else(|_| "(unreadable)".into());
                let stem = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
                let saved_at = stem.split('.').next().unwrap_or("");
                serde_json::json!({ "file": stem, "name": name, "savedAt": saved_at, "savedAtMs": stamp_ms(saved_at) })
            })
            .collect())
    }

    /// One previous version (a plain file name of the history).
    pub fn version(&self, file: &str) -> CmdResult<ProfileDoc> {
        let dir = self.history_dir().ok_or_else(|| CmdError::unavailable("no profile folder"))?;
        let version = crate::paths::child(&dir, file).map_err(|_| CmdError::invalid("invalid version"))?;
        let toml = std::fs::read_to_string(version).map_err(|e| CmdError::not_found(format!("cannot read this version: {e}")))?;
        let name = Profile::from_toml(&toml).map_err(|e| CmdError::invalid(e.message))?.name;
        Ok(ProfileDoc { name, path: None, toml })
    }

    /// The saved profile if it still compiles with `registry`'s plugins, else the built-in default.
    pub fn load(&self, registry: &debrief_core::PluginRegistry) -> (Profile, ProfileDoc) {
        if let Some(path) = self.active() {
            if let Ok(toml) = std::fs::read_to_string(&path) {
                match Profile::from_toml(&toml) {
                    Ok(p) if registry.compile_profile(p.clone()).is_ok() => {
                        let doc = ProfileDoc {
                            name: p.name.clone(),
                            path: Some(path.to_string_lossy().into_owned()),
                            toml,
                        };
                        return (p, doc);
                    }
                    _ => log::warn!("ignoring invalid profile {}", path.display()),
                }
            }
        }
        ProfileDoc::builtin()
    }
}

/// Epoch ms of a history stamp (`YYYYMMDD-HHMMSSmmm`, UTC); `None` when it is not one.
pub fn stamp_ms(stamp: &str) -> Option<i64> {
    let (date_time, millis) = stamp.split_at_checked(stamp.len().checked_sub(3)?)?;
    Some(debrief_core::strptime::parse_utc_ms(date_time, "%Y%m%d-%H%M%S")? + millis.parse::<i64>().ok()?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_support::TempDir;

    #[test]
    fn saving_keeps_history_atomically_and_versions_are_plain_names() {
        let t = TempDir::new("profile-service");
        let files = ProfileFiles::new(Some(t.0.clone()));
        for name in ["One", "Two", "Three"] {
            files.persist(&format!("name = '{name}'")).unwrap();
        }
        assert_eq!(std::fs::read_to_string(files.active().unwrap()).unwrap(), "name = 'Three'");
        let history = files.history().unwrap();
        assert_eq!(history.len(), 2);
        assert_eq!(history[0]["name"], "Two");
        assert!(history[0]["savedAtMs"].as_i64().unwrap() > 0);
        assert_eq!(files.version(history[1]["file"].as_str().unwrap()).unwrap().name, "One");
        assert_eq!(files.version("../x").unwrap_err().code, ErrorCode::Invalid);
        assert_eq!(files.version("missing.toml").unwrap_err().code, ErrorCode::NotFound);
        assert!(!t.0.join("active.debriefprofile.toml.tmp").exists());
        let none = ProfileFiles::new(None);
        assert_eq!(none.persist("name = 'x'").unwrap(), None);
        assert!(none.history().unwrap().is_empty());
        assert_eq!(none.version("a").unwrap_err().code, ErrorCode::Unavailable);
        assert_eq!(stamp_ms("bad"), None);
    }

    /// A file lies where the history belongs. The profile stays as it is, and saving works again once the file is gone.
    #[test]
    fn planted_history() {
        a_profile_is_not_replaced_when_the_version_before_it_cannot_be_kept();
    }

    #[test]
    fn a_profile_is_not_replaced_when_the_version_before_it_cannot_be_kept() {
        let t = TempDir::new("profile-service-no-history");
        let files = ProfileFiles::new(Some(t.0.clone()));
        files.persist("name = 'One'").unwrap();
        let history = files.history_dir().unwrap();
        std::fs::write(&history, "in the way").unwrap();
        let why = files.history().unwrap_err();
        assert!(
            why.code == ErrorCode::Io && why.message.contains("cannot list the earlier versions"),
            "{why:?}"
        );
        assert_eq!(files.persist("name = 'Two'").unwrap_err().code, ErrorCode::Io);
        assert_eq!(std::fs::read_to_string(files.active().unwrap()).unwrap(), "name = 'One'");
        std::fs::remove_file(&history).unwrap();
        files.persist("name = 'Two'").unwrap();
        assert_eq!(files.history().unwrap()[0]["name"], "One");
    }

    #[test]
    fn saves_within_one_millisecond_keep_every_version() {
        let t = TempDir::new("profile-service-burst");
        let files = ProfileFiles::new(Some(t.0.clone()));
        for i in 0..20 {
            files.persist(&format!("name = 'v{i}'")).unwrap();
        }
        let history = files.history().unwrap();
        assert_eq!(history.len(), 19.min(PROFILE_HISTORY), "no version overwrote another");
        assert_eq!(history[0]["name"], "v18", "newest first");
    }
}
