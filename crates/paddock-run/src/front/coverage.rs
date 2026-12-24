//! Which typed commands get a record on this machine, and which do not: what a view says beside its list, so that nobody takes a command that
//! is not in it for one that never ran.

use super::resolve::tool_in;
use super::settings;
use super::shim::{FRONTED, NOT_RECORDED};
use crate::config::Config;
use serde_json::{Value, json};
use std::ffi::OsStr;
use std::io::Read;
use std::path::Path;

/// The most that is read of one day's troubleshooting log. A busy day here wrote 12 MiB.
const MOST: u64 = 128 << 20;

/// What is known of the typed commands of this machine.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Coverage {
    /// Whether this machine keeps records at all.
    pub records: bool,
    /// The tools whose front stands first on `PATH`: typed or started by a script, they are recorded.
    pub fronted: Vec<String>,
    /// The tools that are found before a front of them, or that have none: nothing records them.
    pub bare: Vec<String>,
    /// How many commands should be on record and are not, whole or at all, and why the last one is not.
    pub gaps: Result<(usize, Option<String>), String>,
}

impl Coverage {
    /// What holds for a command that is typed where this process was started, today and yesterday. `cfg` says where the front of this machine
    /// keeps its log.
    pub fn here(cfg: &Config, now_secs: u64) -> Coverage {
        let get = &crate::boot::env_get;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let days = [now_secs, now_secs.saturating_sub(24 * 60 * 60)].map(crate::timefmt::day_text);
        Coverage::of(&path, crate::boot::records(get), cfg, &days)
    }

    /// What holds for a command that is found through `path`, with the gaps of `days`, newest first.
    pub fn of(path: &OsStr, records: bool, cfg: &Config, days: &[String]) -> Coverage {
        let mut out = Coverage {
            records,
            fronted: Vec::new(),
            bare: Vec::new(),
            gaps: gaps(cfg, days),
        };
        for tool in FRONTED.iter().filter(|t| super::shim::records(t)) {
            let first = std::env::split_paths(path).find(|dir| tool_in(dir, tool).is_some());
            match first {
                Some(dir) if dir.join(settings::FILE).is_file() => out.fronted.push((*tool).into()),
                Some(_) => out.bare.push((*tool).into()),
                // Not on this machine: nobody can type it.
                None => {}
            }
        }
        out
    }

    /// For a person; `install` is how a front is installed.
    pub fn text(&self, install: &str) -> Vec<String> {
        let mut out = Vec::new();
        if !self.records {
            out.push("typed commands: none is recorded, recording is off on this machine".into());
        } else if self.fronted.is_empty() {
            out.push(format!(
                "typed commands: none is recorded, no front stands first on PATH. Next: `{install} <folder>`, then put that folder first on PATH"
            ));
        } else {
            out.push(format!(
                "typed commands on record, unless they are called by a path: {}",
                self.fronted.join(", ")
            ));
            if !self.bare.is_empty() {
                out.push(format!(
                    "  not on record, also when a script starts them: {}",
                    self.bare.join(", ")
                ));
            }
        }
        match &self.gaps {
            Err(why) => out.push(format!("  whether one is missing: not measured: {why}")),
            Ok((0, _)) => {}
            Ok((n, last)) => out.push(format!(
                "  missing since yesterday: {n} that should be on record; the last: {}",
                last.as_deref().unwrap_or("no reason was kept")
            )),
        }
        out
    }

    /// The same for a program.
    pub fn json(&self) -> Value {
        json!({
            "records": self.records, "recorded": self.fronted, "notRecorded": self.bare,
            "missing": self.gaps.as_ref().ok().map(|g| g.0), "missingWhy": self.gaps.as_ref().ok().and_then(|g| g.1.as_ref()),
            "missingNotMeasured": self.gaps.as_ref().err(),
        })
    }
}

/// The lines [`NOT_RECORDED`] of the troubleshooting log of `days`, newest first.
fn gaps(cfg: &Config, days: &[String]) -> Result<(usize, Option<String>), String> {
    let (mut n, mut last) = (0, None);
    for day in days {
        let path = cfg.log_path(day);
        let text = match text_of(&path) {
            Ok(text) => text,
            // Nothing was written on that day.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let lines = text.lines().filter(|l| l.contains(NOT_RECORDED));
        let lines = lines.filter_map(|l| serde_json::from_str::<Value>(l).ok());
        let of_the_day: Vec<Value> = lines
            .filter(|l| l["SourceContext"] == NOT_RECORDED)
            .collect();
        n += of_the_day.len();
        last = last.or_else(|| Some(of_the_day.last()?["Error"].as_str()?.to_string()));
    }
    Ok((n, last))
}

/// The whole log at `path`, or why not.
fn text_of(path: &Path) -> std::io::Result<String> {
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path)?;
    if file.take(MOST + 1).read_to_end(&mut bytes)? as u64 > MOST {
        return Err(std::io::Error::other(format!(
            "it is longer than the {} MiB that are read",
            MOST >> 20
        )));
    }
    Ok(String::from_utf8_lossy(&bytes).into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::places::Host;

    /// Three folders on `PATH`: one before the front, the front, one after it.
    #[test]
    fn a_tool_is_on_record_only_when_its_front_comes_first() {
        let dir = tempfile::tempdir().unwrap();
        let at = |folder: &str| dir.path().join(folder);
        let has = |folder: &str, tools: &[&str]| {
            std::fs::create_dir_all(at(folder)).unwrap();
            for tool in tools {
                let file = at(folder).join(format!("{tool}{}", std::env::consts::EXE_SUFFIX));
                std::fs::write(&file, "").unwrap();
                #[cfg(unix)]
                {
                    use std::os::unix::fs::PermissionsExt;
                    std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755))
                        .unwrap();
                }
            }
        };
        has("before", &["npm"]);
        has("front", &["cargo", "npm"]);
        has("after", &["cargo", "npm", "git"]);
        std::fs::write(at("front").join(settings::FILE), "{}").unwrap();
        let (mut cfg, _) = Config::from_env(&|_| None, &Host::none());
        cfg.root = at("state");
        let days = ["2026-12-25".to_string(), "2026-12-24".to_string()];
        let of = |folders: &[&str], records, cfg: &Config| {
            let path = std::env::join_paths(folders.iter().map(|f| at(f))).unwrap();
            Coverage::of(&path, records, cfg, &days)
        };
        let all = ["before", "front", "after"];
        let found = of(&all, true, &cfg);
        assert_eq!(
            (found.fronted.join(" "), found.bare.join(" ")),
            ("cargo".into(), "npm git".into())
        );
        assert_eq!(found.gaps, Ok((0, None)));
        let said = found.text("run front install").join("\n");
        assert!(
            said.contains("also when a script starts them: npm, git"),
            "{said}"
        );
        assert!(
            of(&["after"], true, &cfg).text("run front install")[0]
                .contains("`run front install <folder>`")
        );
        assert!(of(&all, false, &cfg).text("x")[0].contains("recording is off"));
        // What the front keeps of a command it could not record is counted, over both days, and the newest reason is shown.
        std::fs::create_dir_all(cfg.logs_dir()).unwrap();
        for (day, why) in days.iter().zip(["the disk is full", "an older reason"]) {
            let log = crate::log::Logger::new(
                "r-1".into(),
                1,
                std::sync::Arc::new(crate::clock::SystemClock),
                Some(cfg.log_path(day)),
                false,
            );
            log.warn(
                NOT_RECORDED,
                "not on record",
                &[("Error", crate::log::Field::from(why))],
            );
            log.info("run.run", "another line that says run.front", &[]);
        }
        let found = of(&all, true, &cfg);
        assert_eq!(found.gaps, Ok((2, Some("the disk is full".into()))));
        assert!(
            found
                .text("x")
                .join("\n")
                .contains("missing since yesterday: 2")
        );
        // A log that is there and cannot be read is no log without gaps.
        std::fs::remove_file(cfg.log_path(&days[0])).unwrap();
        std::fs::create_dir(cfg.log_path(&days[0])).unwrap();
        let unread = of(&all, true, &cfg);
        assert!(unread.gaps.is_err() && unread.text("x").join("\n").contains("not measured"));
    }
}
