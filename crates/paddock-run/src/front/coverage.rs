//! Which typed commands get a record on this machine, and which do not: what a view says beside its list, so that nobody takes a command that
//! is not in it for one that never ran.

use super::questions;
use super::resolve::tool_in;
use super::shim::{FRONTED, NO_CODE, NOT_RECORDED};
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
    /// Why no typed command is recorded, when nothing is, with the next step: this machine keeps no records, or the front is switched off
    /// where this is asked.
    pub off: Option<String>,
    /// The tools whose front stands first on `PATH`: typed or started by a script, they are recorded.
    pub fronted: Vec<String>,
    /// The tools that are found before a front of them, or that have none: nothing records them.
    pub bare: Vec<String>,
    /// The tools of which that is not known, each with the reason.
    pub unknown: Vec<String>,
    /// What the records lack.
    pub gaps: Result<Gaps, String>,
    /// What this system keeps from being counted as missing.
    pub blind: Option<&'static str>,
}

/// On Linux the limit of processes counts threads too: a front that gets no helper gets no thread for its line either.
const BLIND: Option<&str> = if cfg!(target_os = "linux") {
    Some(
        "whether one is missing because the system gave no more processes is not known on Linux: the line about it needs one too",
    )
} else {
    None
};

/// What the records of two days lack.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Gaps {
    /// How many commands should be on record and are not, whole or at all.
    pub missing: usize,
    /// Why the last of them is not.
    pub last: Option<String>,
    /// How many are on record without their exit code.
    pub no_code: usize,
    /// How many lines of the log are damaged: each may be about one more.
    pub damaged: usize,
}

impl Coverage {
    /// What holds for a command that is typed where this process was started, today and yesterday. `cfg` says where the front of this machine
    /// keeps its log.
    pub fn here(cfg: &Config, now_secs: u64) -> Coverage {
        let get = &crate::boot::env_get;
        let path = std::env::var_os("PATH").unwrap_or_default();
        let days = [now_secs, now_secs.saturating_sub(24 * 60 * 60)].map(crate::timefmt::day_text);
        let here = crate::boot::here();
        let off = super::shim::switched_off(&here, get, &|p| p.metadata().map(drop));
        Coverage::of(&path, why_off(crate::boot::records(get), off), cfg, &days)
    }

    /// What holds for a command that is found through `path`, with the gaps of `days`, newest first.
    pub fn of(path: &OsStr, off: Option<String>, cfg: &Config, days: &[String]) -> Coverage {
        let mut out = Coverage {
            off,
            fronted: Vec::new(),
            bare: Vec::new(),
            unknown: Vec::new(),
            gaps: gaps(cfg, days),
            blind: BLIND,
        };
        for tool in FRONTED.iter().filter(|t| super::shim::records(t)) {
            match has_front(path, tool) {
                Some(Err(why)) => out.unknown.push(format!("{tool} ({why})")),
                Some(Ok(true)) if out.off.is_none() => out.fronted.push((*tool).into()),
                Some(Ok(_)) => out.bare.push((*tool).into()),
                // Not on this machine: nobody can type it.
                None => {}
            }
        }
        out
    }

    /// For a person; `install` is how a front is installed.
    pub fn text(&self, install: &str) -> Vec<String> {
        let mut out = Vec::new();
        if let Some(why) = &self.off {
            out.push(format!("typed commands: none is recorded: {why}"));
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
            let asked = self.questions();
            if !asked.is_empty() {
                out.push(format!(
                    "  not on record, because they only ask: {}",
                    asked.join(", ")
                ));
            }
        }
        if self.off.is_none() && !self.unknown.is_empty() {
            out.push(format!(
                "  whether they are on record is not known: {}",
                self.unknown.join(", ")
            ));
        }
        match &self.gaps {
            Err(why) => out.push(format!("  whether one is missing: not measured: {why}")),
            Ok(gaps) => {
                if gaps.missing > 0 {
                    out.push(format!(
                        "  missing since yesterday: {} that should be on record; the last: {}",
                        gaps.missing,
                        gaps.last.as_deref().unwrap_or("no reason was kept")
                    ));
                }
                if gaps.no_code > 0 {
                    out.push(format!(
                        "  on record without their exit code since yesterday: {}; this system does not tell it (Linux does from kernel 6.15 on)",
                        gaps.no_code
                    ));
                }
                if gaps.damaged > 0 {
                    out.push(format!(
                        "  whether more are missing: not measured: {} damaged lines in the troubleshooting log since yesterday",
                        gaps.damaged
                    ));
                }
            }
        }
        if self.off.is_none() && !self.fronted.is_empty() {
            out.extend(self.blind.map(|why| format!("  {why}")));
        }
        out
    }

    /// The commands of the recorded tools that only ask: no record is kept of them.
    fn questions(&self) -> Vec<String> {
        self.fronted.iter().flat_map(|t| questions::of(t)).collect()
    }

    /// The same for a program.
    pub fn json(&self) -> Value {
        json!({
            "records": self.off.is_none(), "whyOff": self.off, "recorded": self.fronted, "notRecorded": self.bare, "onlyAsk": self.questions(), "recordedNotKnown": self.unknown,
            "missing": self.gaps.as_ref().ok().map(|g| g.missing), "missingWhy": self.gaps.as_ref().ok().and_then(|g| g.last.as_ref()),
            "withoutExitCode": self.gaps.as_ref().ok().map(|g| g.no_code),
            "missingNotMeasured": self.gaps.as_ref().err(), "damagedLines": self.gaps.as_ref().ok().map(|g| g.damaged),
            "notSeen": self.blind,
        })
    }
}

/// Whether `tool`, looked for along `path`, is a front of it, or why that is not known; `None`: it is nowhere there.
pub(crate) fn has_front(path: &OsStr, tool: &str) -> Option<Result<bool, String>> {
    let mut dirs = std::env::split_paths(path);
    let first = dirs.find(|dir| tool_in(dir, tool).is_some())?;
    Some(super::is_installed(&first).map_err(|why| why.to_string()))
}

/// Why nothing is recorded: the machine's setting before the switch of the front.
fn why_off(records: Result<bool, String>, off: Option<String>) -> Option<String> {
    let records = match records {
        Ok(records) => records,
        Err(why) => return Some(why),
    };
    if !records {
        return Some(
            "recording is off on this machine. Next: `record = true` in its config.toml".into(),
        );
    }
    off.map(|why| format!("the front is switched off here: {why}"))
}

/// The lines [`NOT_RECORDED`] and [`NO_CODE`] of the troubleshooting log of `days`, newest first.
fn gaps(cfg: &Config, days: &[String]) -> Result<Gaps, String> {
    let mut out = Gaps::default();
    let missing = format!("\"SourceContext\":\"{NOT_RECORDED}\"");
    for day in days {
        let path = cfg.log_path(day);
        let text = match text_of(&path) {
            Ok(text) => text,
            // Nothing was written on that day.
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(format!("{}: {e}", path.display())),
        };
        let mut last = None;
        for line in text.lines() {
            // Only a line about a typed command is read as a whole. Of the others it is enough that they begin and end as one.
            if !line.contains(NOT_RECORDED) {
                let whole = line.starts_with('{') && line.ends_with('}');
                out.damaged += usize::from(!whole && !line.is_empty());
                continue;
            }
            // conformance: dropped-error — a line that cannot be read is counted as damaged, and the view says how many there are
            let Ok(line) = serde_json::from_str::<Value>(line) else {
                if line.contains(&missing) {
                    // Damaged: it spoke of a typed command, and what it said is gone.
                    out.missing += 1;
                    last = Some("a line of the log about it is damaged".to_string());
                } else {
                    out.damaged += 1;
                }
                continue;
            };
            if line["SourceContext"] == NOT_RECORDED {
                out.missing += 1;
                last = line["Error"].as_str().map(String::from);
            } else if line["SourceContext"] == NO_CODE {
                out.no_code += 1;
            }
        }
        out.last = out.last.or(last);
    }
    Ok(out)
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
                paddock_testkit::exe::write_program(file, "").unwrap();
            }
        };
        has("before", &["npm"]);
        has("front", &["cargo", "npm"]);
        has("after", &["cargo", "npm", "git"]);
        std::fs::write(at("front").join(crate::front::settings::FILE), "{}").unwrap();
        let (mut cfg, _) = Config::from_env(&|_| None, &Host::none());
        cfg.root = at("state");
        let days = ["2026-12-25".to_string(), "2026-12-24".to_string()];
        let of = |folders: &[&str], off: Option<String>, cfg: &Config| {
            let path = std::env::join_paths(folders.iter().map(|f| at(f))).unwrap();
            Coverage::of(&path, off, cfg, &days)
        };
        let all = ["before", "front", "after"];
        let found = of(&all, None, &cfg);
        assert_eq!(
            (found.fronted.join(" "), found.bare.join(" ")),
            ("cargo".into(), "npm git".into())
        );
        assert_eq!(found.gaps, Ok(Gaps::default()));
        // Every question of a recorded tool is named, and none of a tool that has no front here.
        let asked: Vec<String> = questions::of("cargo").collect();
        let line = format!(
            "  not on record, because they only ask: {}",
            asked.join(", ")
        );
        assert!(asked.len() > 5 && found.text("x").contains(&line), "{line}");
        assert_eq!(found.json()["onlyAsk"], json!(asked));
        assert!(
            !of(&["after"], None, &cfg)
                .text("x")
                .join("\n")
                .contains("only ask")
        );
        let said = found.text("run front install").join("\n");
        assert!(
            said.contains("also when a script starts them: npm, git"),
            "{said}"
        );
        assert!(
            of(&["after"], None, &cfg).text("run front install")[0]
                .contains("`run front install <folder>`")
        );
        // Something else has the name of the front's last file: whether its folder is one of fronts is not known, and not "no".
        std::fs::create_dir(at("after").join(crate::front::settings::FILE)).unwrap();
        let blind = of(&all, None, &cfg);
        assert_eq!(blind.bare, ["npm"]);
        assert!(blind.unknown[0].starts_with("git ("), "{blind:?}");
        let said = blind.text("x").join("\n");
        assert!(said.contains("is not known: git ("), "{said}");
        std::fs::remove_dir(at("after").join(crate::front::settings::FILE)).unwrap();
        // What this system cannot tell is said, where something is recorded at all.
        assert_eq!(found.blind.is_some(), cfg!(target_os = "linux"));
        let blind = |mut of: Coverage| {
            of.blind = Some("not known here");
            of.text("x").contains(&"  not known here".to_string())
        };
        assert!(blind(found) && !blind(of(&["after"], None, &cfg)));
        // Off on this machine, by the variable, or by the file in the project: the front records nothing, and the view says that and why.
        let project = at("project");
        use std::io::ErrorKind::{NotFound, PermissionDenied};
        for (records, variable, file, why) in [
            (
                false,
                None,
                Err(NotFound),
                "recording is off on this machine",
            ),
            (true, Some("off"), Err(NotFound), "DEVKIT_FRONT"),
            (true, None, Ok(()), "a file .devkit-front-off is in"),
            (true, None, Err(PermissionDenied), "is not known: "),
        ] {
            let off =
                super::super::shim::switched_off(&project, &|_| variable.map(String::from), &|p| {
                    let asked = p == project.join(".devkit-front-off");
                    file.map_err(|why| if asked { why } else { NotFound }.into())
                });
            let found = of(&all, why_off(Ok(records), off), &cfg);
            assert!(found.fronted.is_empty(), "{why}");
            let said = found.text("x");
            assert!(
                said[0].contains("none is recorded") && said[0].contains(why),
                "{said:?}"
            );
            assert_eq!(found.json()["records"], false);
        }
        // What the front keeps of a command it could not record is counted, over both days, and the newest reason is shown.
        std::fs::create_dir_all(cfg.logs_dir()).unwrap();
        for (day, why) in days.iter().zip(["the disk is full", "an older reason"]) {
            let log = crate::log::Logger::new(
                "r-1".into(),
                1,
                std::sync::Arc::new(crate::clock::SystemClock),
                Some(cfg.log_path(day)),
                false,
            )
            .waiting(paddock_testkit::HANG_GUARD);
            log.warn(
                NOT_RECORDED,
                "not on record",
                &[("Error", crate::log::Field::from(why))],
            );
            log.warn(NO_CODE, "without its exit code", &[]);
            log.info("run.run", "another line that says run.front", &[]);
        }
        let found = of(&all, None, &cfg);
        let two = Gaps {
            missing: 2,
            last: Some("the disk is full".into()),
            no_code: 2,
            damaged: 0,
        };
        assert_eq!(found.gaps, Ok(two));
        assert!(
            found
                .text("x")
                .join("\n")
                .contains("without their exit code since yesterday: 2")
        );
        assert!(
            found
                .text("x")
                .join("\n")
                .contains("missing since yesterday: 2")
        );
        // A line that was cut off spoke of a command as well.
        let log = cfg.log_path(&days[0]);
        let whole = std::fs::read_to_string(&log).unwrap();
        let cut = format!("{whole}{{\"SourceContext\":\"{NOT_RECORDED}\",\"Er\n");
        std::fs::write(&log, cut).unwrap();
        let gaps = of(&all, None, &cfg).gaps.unwrap();
        assert_eq!(gaps.missing, 3);
        assert!(gaps.last.unwrap().contains("is damaged"));
        // Of what is cut before it says its kind nobody knows whether it is one more; an empty line, as an older writer left it between two whole
        // ones, is no damage.
        let cut = format!("\n{{\"@t\":\"2026-1\n{{\"SourceContext\":\"{NO_CODE}\",\"Er\n");
        let log = std::fs::read_to_string(cfg.log_path(&days[1])).unwrap();
        std::fs::write(cfg.log_path(&days[1]), log + &cut).unwrap();
        let found = of(&all, None, &cfg);
        let gaps = found.gaps.as_ref().unwrap();
        assert_eq!((gaps.missing, gaps.damaged), (3, 2));
        let said = found.text("x").join("\n");
        assert!(said.contains("not measured: 2 damaged lines"), "{said}");
        // A log that is there and cannot be read is no log without gaps.
        std::fs::remove_file(cfg.log_path(&days[0])).unwrap();
        std::fs::create_dir(cfg.log_path(&days[0])).unwrap();
        let unread = of(&all, None, &cfg);
        assert!(unread.gaps.is_err() && unread.text("x").join("\n").contains("not measured"));
    }
}
