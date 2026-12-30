//! `disk check`: the job-start and pre-build check of free space (as GitHub's runner images check at job start).
//!
//! Below the warning level it prints one `::warning::` and the ten largest folders the index knows; below the refusal level
//! it prints one `::error::` with the next step and exits 1. A disk whose free space cannot be read is reported as not
//! measured, never as fine (ER-33), and does not refuse.

use super::config::{CommonArgs, Settings, gib};
use super::index::Index;
use clap::Args;
use paddock_ci_config::settings::PADDOCK_DF;
use paddock_cli::{Exit, note, print};
use paddock_env::{There, there};
use std::io::Write;
use std::path::PathBuf;

/// `disk check`'s arguments.
#[derive(Args, Debug, Clone)]
pub struct CheckArgs {
    /// A path whose disk is checked (repeatable; default the current folder).
    #[arg(long = "path")]
    pub paths: Vec<PathBuf>,
    #[command(flatten)]
    /// The shared settings flags.
    pub common: CommonArgs,
}

/// The answer for one disk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Level {
    /// Enough free space.
    Ok,
    /// Below the warning level.
    Warn,
    /// Below the refusal level.
    Refuse,
}

/// The level for a free-space figure.
pub fn level(free: u64, s: &Settings) -> Level {
    if free < s.refuse_bytes {
        Level::Refuse
    } else if free < s.warn_bytes {
        Level::Warn
    } else {
        Level::Ok
    }
}

// The readers of `df` live in `env_health::read`, the one reader of the machine (ER-22).
pub use crate::env_health::read::{free_bytes, parse_df, parse_used_percent, used_percent};

fn largest(s: &Settings) -> Vec<String> {
    let Some(index) = s.index.as_deref() else {
        return vec![format!(
            "no size index: {} (docs/dev-setup.md)",
            s.unlocated.as_deref().unwrap_or("none was given")
        )];
    };
    let look = there(index.metadata());
    if let There::NotKnown(e) = &look {
        return vec![format!("the size index {} cannot be looked at: {e}", index.display())];
    }
    if matches!(look, There::No) {
        return vec![format!(
            "no size index at {} yet: run ./dev disk scan to see the largest folders",
            index.display()
        )];
    }
    let rows = Index::open_read_only(index).and_then(|i| i.latest_sizes());
    match rows {
        Ok(sizes) if !sizes.is_empty() => {
            let mut v: Vec<_> = sizes.into_values().collect();
            v.sort_by(|a, b| b.bytes.cmp(&a.bytes).then_with(|| a.path.cmp(&b.path)));
            v.iter()
                .take(10)
                .map(|r| format!("{:>10}  {}{}", gib(r.bytes), r.path, if r.partial { " (at least)" } else { "" }))
                .collect()
        }
        Ok(_) => vec!["the size index is empty: run ./dev disk scan".to_string()],
        Err(e) => vec![format!("the size index could not be read ({e}): run ./dev disk scan")],
    }
}

/// Runs the check; returns the exit code (0, or 1 when a disk is below the refusal level or the answer could not be written).
pub fn run(a: &CheckArgs, env: &dyn Fn(&str) -> Option<String>, out: &mut dyn Write, err: &mut dyn Write) -> i32 {
    let s = Settings::resolve(
        crate::kept_names::For::Reading("the free space, and the sizes that were measured last"),
        &a.common,
        env,
    );
    let df = env(PADDOCK_DF.name).filter(|v| !v.is_empty()).unwrap_or_else(|| "df".to_string());
    let paths = if a.paths.is_empty() {
        vec![std::env::current_dir().unwrap_or_else(|_| PathBuf::from("."))]
    } else {
        a.paths.clone()
    };
    let mut code = 0;
    let mut warned = false;
    for p in &paths {
        match free_bytes(p, &df) {
            Err(why) => {
                note(
                    err,
                    &format!(
                        "::warning::disk: free space on {} not measured ({why}); the check did not run",
                        p.display()
                    ),
                );
            }
            Ok(free) => match level(free, &s) {
                Level::Ok => {
                    let line = format!(
                        "disk: {} free on {} (warns under {}, refuses under {})\n",
                        gib(free),
                        p.display(),
                        gib(s.warn_bytes),
                        gib(s.refuse_bytes)
                    );
                    if print(out, err, &line) != Exit::Ok {
                        code = 1;
                    }
                }
                Level::Warn => {
                    warned = true;
                    note(
                        err,
                        &format!(
                            "::warning::disk: {} free on {}, below the warning level of {} (PADDOCK_DISK_WARN_GIB). Next: ./dev disk report, then ./dev disk clean --dry-run.",
                            gib(free),
                            p.display(),
                            gib(s.warn_bytes)
                        ),
                    );
                }
                Level::Refuse => {
                    code = 1;
                    note(
                        err,
                        &format!(
                            "::error::disk: only {} free on {}, below the refusal level of {} (PADDOCK_DISK_REFUSE_GIB). Next: free disk first (./dev disk report, then ./dev disk clean --dry-run and --apply), then run again.",
                            gib(free),
                            p.display(),
                            gib(s.refuse_bytes)
                        ),
                    );
                    warned = true;
                }
            },
        }
    }
    if warned {
        note(err, "disk: the largest folders the index knows:");
        for l in largest(&s) {
            note(err, &format!("  {l}"));
        }
    }
    code
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::disk::index::{Index, SizeRow};
    use paddock_testkit::StandIn;
    use std::path::Path;

    const GIB: u64 = 1 << 30;

    fn settings() -> Settings {
        Settings::resolve_with(&CommonArgs::default(), &|_| None, &|| {
            Err("tests never derive the dev-targets folder from the real git config".to_string())
        })
    }

    #[test]
    fn the_levels_split_at_200_and_50_gib() {
        let s = settings();
        assert_eq!(level(300 * GIB, &s), Level::Ok);
        assert_eq!(level(200 * GIB, &s), Level::Ok);
        assert_eq!(level(199 * GIB, &s), Level::Warn);
        assert_eq!(level(50 * GIB, &s), Level::Warn);
        assert_eq!(level(49 * GIB, &s), Level::Refuse);
    }

    /// A fake `df` (ER-14: the real disk is never read): the testkit's stand-in printing `avail_gib` GiB available in `df -Pk`'s
    /// shape, on every OS.
    fn fake_df(dir: &Path, avail_gib: u64) -> String {
        let kib = avail_gib * 1024 * 1024;
        StandIn::new(dir, "df")
            .stdout("Filesystem 1024-blocks Used Available Capacity Mounted on")
            .stdout(&format!("/dev/x 9 9 {kib} 50% /x"))
            .install()
            .unwrap()
            .program()
            .to_string_lossy()
            .to_string()
    }

    fn run_with(df: &str, index: &Path) -> (i32, String, String) {
        let a = CheckArgs {
            paths: vec![PathBuf::from("/work")],
            common: CommonArgs {
                index: Some(index.to_path_buf()),
                ..CommonArgs::default()
            },
        };
        let df = df.to_string();
        let (mut out, mut err) = (Vec::new(), Vec::new());
        let code = run(&a, &move |k| (k == "PADDOCK_DF").then(|| df.clone()), &mut out, &mut err);
        (
            code,
            String::from_utf8_lossy(&out).to_string(),
            String::from_utf8_lossy(&err).to_string(),
        )
    }

    #[test]
    fn plenty_of_space_prints_one_line_and_exits_0() {
        let d = tempfile::tempdir().unwrap();
        let (code, out, err) = run_with(&fake_df(d.path(), 500), &d.path().join("i.sqlite"));
        assert_eq!(code, 0);
        assert!(out.contains("500.0 GiB free"), "{out}");
        assert!(err.is_empty(), "{err}");
    }

    #[test]
    fn below_the_warning_level_one_warning_and_the_largest_folders_and_exit_0() {
        let d = tempfile::tempdir().unwrap();
        let idx = d.path().join("i.sqlite");
        let mut i = Index::open(&idx).unwrap();
        let rows: Vec<SizeRow> = (0..12)
            .map(|n| SizeRow {
                path: format!("/f{n:02}"),
                bytes: (n + 1) * GIB,
                partial: false,
                measured_at: 5,
            })
            .collect();
        i.record_sizes(&rows, 5).unwrap();
        drop(i);
        let (code, _out, err) = run_with(&fake_df(d.path(), 120), &idx);
        assert_eq!(code, 0);
        assert_eq!(err.matches("::warning::").count(), 1, "{err}");
        assert!(!err.contains("::error::"));
        let listed = err
            .lines()
            .filter(|l| l.trim_start().starts_with(|c: char| c.is_ascii_digit()) && l.contains("/f"))
            .count();
        assert_eq!(listed, 10, "{err}");
        assert!(
            err.contains("/f11") && !err.contains("/f00"),
            "the biggest ten, not the smallest: {err}"
        );
    }

    #[test]
    fn below_the_refusal_level_one_error_with_the_next_step_and_exit_1() {
        let d = tempfile::tempdir().unwrap();
        let (code, _out, err) = run_with(&fake_df(d.path(), 10), &d.path().join("none.sqlite"));
        assert_eq!(code, 1);
        assert_eq!(err.matches("::error::").count(), 1, "{err}");
        assert!(err.contains("./dev disk report") && err.contains("10.0 GiB"), "{err}");
        assert!(err.contains("run ./dev disk scan"), "no index yet is said, not hidden: {err}");
    }

    #[test]
    fn a_df_that_cannot_be_read_is_not_measured_and_does_not_refuse() {
        let d = tempfile::tempdir().unwrap();
        let (code, _out, err) = run_with(d.path().join("missing-df").to_str().unwrap(), &d.path().join("i.sqlite"));
        assert_eq!(code, 0);
        assert!(err.contains("not measured"), "{err}");
    }
}
