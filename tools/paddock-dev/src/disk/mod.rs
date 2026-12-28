//! `./dev disk`: watch free space, track what uses it, and clean up what is safe to remove.
//!
//! - [`check`]: free space at a job's start or before a heavy build (warn under 200 GiB, refuse under 50 GiB by default);
//! - [`record`]: the `.paddock-owner.toml` in every folder the tooling makes (the source of truth);
//! - [`index`]: the SQLite cache of folders and size history (rebuilt from the records when missing or corrupt);
//! - [`scan`], [`measure`], [`state`]: find the folders, measure them in parallel, work out what state each is in;
//! - [`grown`]: what the folders of a push or a CI job grew by, said at its end;
//! - [`report`], [`clean`], [`adopt`]: the commands built on them;
//! - [`temp`]: the OS temp folder entries our tests and tools leave, declared in `temp-prefixes.toml` and swept past their limits.
//!
//! Nothing here deletes without `clean --apply`, and `clean` never touches a folder without a record.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

pub mod adopt;
pub mod check;
pub mod clean;
pub mod config;
pub mod grown;
pub mod index;
pub mod measure;
pub mod record;
pub mod report;
pub mod scan;
pub mod self_clean;
pub mod state;
pub mod temp;

use crate::process_env::var as env;
use clap::{Args, Subcommand};
use paddock_ci_config::settings::PADDOCK_AGENT_ID;
use paddock_cli::{CliError, Report};
use std::path::PathBuf;

/// `dev disk ...`
#[derive(Subcommand)]
pub enum DiskCommand {
    /// Free space at job start or before a heavy build: one warning under 200 GiB (with the ten largest folders), one error
    /// and exit 1 under 50 GiB. Thresholds: --warn-gib / --refuse-gib or PADDOCK_DISK_WARN_GIB / PADDOCK_DISK_REFUSE_GIB.
    Check(check::CheckArgs),
    /// Every tracked folder per disk with size, owner, branch, last use and state, the reclaimable totals and what grew most
    /// in the last 7 days. Reads the usage index (rebuilt from the owner records when it is missing or corrupt).
    Report(report::ReportArgs),
    /// Refresh the usage index: the folders, their states and their sizes (parallel, bounded, a time limit per folder).
    Scan(ScanArgs),
    /// Remove build output (our build folders, and target and node_modules inside worktrees) and old test leftovers with nothing
    /// written for 7 days and nobody using them. A dry run unless --apply; starts by itself once a day. It never removes a worktree, a
    /// branch or a source: it lists old worktrees, and `./dev worktree drop` removes one. A repository in a test leftover keeps it when
    /// it has a server, a path or a worktree outside; files without a repository and a repository without a remote go with it.
    Clean(clean::CleanArgs),
    /// Write owner records for the existing worktrees and the build folders named after them.
    Adopt(adopt::AdoptArgs),
    /// Write (or, when there is one, touch) the owner record of a folder a tool made, for example a CARGO_TARGET_DIR.
    Record(RecordArgs),
    /// The OS temp folder: our declared leftovers (src/disk/temp-prefixes.toml) past their count or size limit, oldest first, never
    /// a young or used one or anything not ours; a warning when the folder holds too many entries. A dry run unless --apply.
    Temp(temp::TempArgs),
}

/// `disk scan`'s arguments.
#[derive(Args)]
pub struct ScanArgs {
    #[command(flatten)]
    common: config::CommonArgs,
    /// Measure every folder again, not only those whose size is older than 6 hours.
    #[arg(long)]
    force: bool,
    /// Only the folders and their states; no sizes.
    #[arg(long, conflicts_with = "force")]
    no_sizes: bool,
}

/// `disk record`'s arguments.
#[derive(Args)]
pub struct RecordArgs {
    /// The folder (made if it does not exist).
    dir: PathBuf,
    /// What it is: worktree, build, slot or scratch.
    #[arg(long, default_value = "build")]
    kind: String,
    /// Who made it: an agent id (default PADDOCK_AGENT_ID) or a job.
    #[arg(long)]
    owner: Option<String>,
    /// The branch it is for.
    #[arg(long, default_value = "")]
    branch: String,
    /// The head commit.
    #[arg(long, default_value = "")]
    head: String,
    /// The worktree it serves (a build folder).
    #[arg(long, default_value = "")]
    link: String,
}

fn say(line: &str) {
    eprintln!("{line}");
}

/// [`say`] with the time: the clean runs for minutes with nobody watching, and its log tells afterwards what took how long.
pub(crate) fn say_timed(line: &str) {
    say(&timed(line, jiff::Timestamp::now()));
}

/// `line` with `at` in front, after an annotation's own mark.
pub(crate) fn timed(line: &str, at: jiff::Timestamp) -> String {
    let at = at.strftime("%Y-%m-%dT%H:%M:%SZ");
    let mark = ["::error::", "::warning::"].into_iter().find(|m| line.starts_with(m)).unwrap_or("");
    format!("{mark}{at} {}", &line[mark.len()..])
}

/// Runs a `disk` command other than `check` (which prints its own annotations, see [`check::run`]).
pub fn command(c: DiskCommand) -> Result<Report, CliError> {
    match c {
        DiskCommand::Check(_) => Err(CliError::failure("`disk check` was dispatched through the report path.")),
        DiskCommand::Report(a) => report::run(&a, &env, &mut say),
        DiskCommand::Clean(a) if a.scheduled => self_clean::run_scheduled(&a, &env, &mut say_timed),
        DiskCommand::Clean(a) => clean::run(&a, &env, &mut say_timed),
        DiskCommand::Adopt(a) => adopt::run(&a, &env),
        DiskCommand::Scan(a) => scan_command(&a),
        DiskCommand::Record(a) => record_command(&a),
        DiskCommand::Temp(a) => temp::run(&a, &env, &mut say),
    }
}

fn scan_command(a: &ScanArgs) -> Result<Report, CliError> {
    let s = config::Settings::resolve(
        crate::kept_names::For::Kept(crate::kept_names::Kept::DiskCleanSchedule),
        &a.common,
        &env,
    );
    s.located_roots()?;
    let index_path = s.index_file()?.to_path_buf();
    let now = crate::worktree::note::now_secs();
    let (index, mut notes) = index::Index::open_or_recover(&index_path, now);
    let mut index = index;
    let mode = if a.no_sizes {
        scan::Sizes::Skip
    } else if a.force {
        scan::Sizes::All
    } else {
        scan::Sizes::Stale
    };
    let snap = scan::scan(&s, mode, index.as_mut(), &mut say);
    notes.extend(snap.notes.iter().cloned());
    let t = report::totals(&snap);
    let text = format!(
        "Scanned {} folder(s) into {}.\n{}",
        snap.folders.len(),
        if index.is_some() {
            index_path.display().to_string()
        } else {
            "no index (it could not be used)".to_string()
        },
        notes.iter().map(|n| format!("note: {n}\n")).collect::<String>()
    );
    Ok(Report::new(
        serde_json::json!({"folders": snap.folders.len(), "index": index_path.display().to_string(), "indexed": index.is_some(),
            "states": t.iter().map(|(k, v)| (k.word().to_string(), serde_json::json!(v.count))).collect::<serde_json::Map<_, _>>(),
            "notes": notes}),
        text,
    ))
}

fn record_command(a: &RecordArgs) -> Result<Report, CliError> {
    let kind = record::Kind::parse(&a.kind)
        .ok_or_else(|| CliError::usage(format!("`{}` is not a kind.", a.kind)).with_hint("Use worktree, build, slot or scratch."))?;
    std::fs::create_dir_all(&a.dir).map_err(|e| CliError::failure(format!("Cannot create {}: {e}.", a.dir.display())))?;
    match record::read(&a.dir) {
        Ok(Some(_)) => {
            let touched = record::touch(&a.dir).map_err(CliError::failure)?;
            Ok(Report::new(
                serde_json::json!({"path": a.dir.display().to_string(), "created": false, "touched": touched}),
                format!(
                    "{} already has an owner record{}.",
                    a.dir.display(),
                    if touched { "; last use moved to now" } else { "" }
                ),
            ))
        }
        Err(why) => Err(CliError::refused(format!(
            "{}.",
            crate::kept_folders::not_known_whose(&a.dir, &why, crate::kept_folders::Next::Again)
        ))),
        Ok(None) => {
            let owner = a
                .owner
                .clone()
                .or_else(|| env(PADDOCK_AGENT_ID.name))
                .unwrap_or_else(|| "unknown".to_string());
            let mut r = record::Record::new(kind, &owner);
            r.branch.clone_from(&a.branch);
            r.head.clone_from(&a.head);
            r.link.clone_from(&a.link);
            record::write(&a.dir, &r).map_err(CliError::failure)?;
            Ok(Report::new(
                serde_json::json!({"path": a.dir.display().to_string(), "created": true, "owner": owner}),
                format!("Recorded {} (owner {owner}).", a.dir.display()),
            ))
        }
    }
}

#[cfg(test)]
mod tests {
    /// `disk record` replaces no record that it cannot read. The way out that it names works.
    #[test]
    fn a_record_that_cannot_be_read_is_not_replaced() {
        let d = tempfile::tempdir().unwrap();
        let file = super::record::path_of(d.path());
        std::fs::write(&file, "= = =").unwrap();
        let args = super::RecordArgs {
            dir: d.path().to_path_buf(),
            kind: "build".into(),
            owner: Some("me".into()),
            branch: String::new(),
            head: String::new(),
            link: String::new(),
        };
        let e = super::record_command(&args).unwrap_err();
        assert!(
            e.message.contains("unreadable") && e.message.contains("run this again"),
            "{}",
            e.message
        );
        assert_eq!(std::fs::read_to_string(&file).unwrap(), "= = =");
        std::fs::remove_file(&file).unwrap();
        super::record_command(&args).unwrap();
        assert_eq!(super::record::read(d.path()).unwrap().unwrap().owner, "me");
    }

    #[test]
    fn a_line_has_its_time_after_an_annotations_mark() {
        let at = jiff::Timestamp::from_second(1_766_700_000).unwrap();
        for (line, want) in [
            ("disk clean: APPLY", "2025-12-25T22:00:00Z disk clean: APPLY"),
            ("::warning::disk clean: x", "::warning::2025-12-25T22:00:00Z disk clean: x"),
        ] {
            assert_eq!(super::timed(line, at), want);
        }
    }
}
