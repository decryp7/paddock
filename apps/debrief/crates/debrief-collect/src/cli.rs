//! Command-line front end: `debrief-collect [--plan plan.json|plan.toml] [--out dir] [--print-default-plan]`.

use crate::{CollectPlan, Collector, Progress, SystemRunner};
use paddock_env::PartNotes;
use std::io::Write;
use std::path::PathBuf;

struct StderrProgress;

impl Progress for StderrProgress {
    fn step(&self, name: &str, done: usize, total: usize) {
        eprintln!("[{done}/{total}] {name}");
    }
}

const USAGE: &str = "usage: debrief-collect [--plan plan.json|plan.toml] [--out dir] [--print-default-plan]";

/// The notes of this account about unfinished bundles. What an earlier run left is removed meanwhile.
pub fn notes() -> paddock_env::Result<PartNotes> {
    let app = paddock_env::AppId::new("debrief-collect", "Debrief Collect")?;
    Ok(PartNotes::watch(
        paddock_env::AppDirs::for_app(&app)?.data().join("unfinished"),
        tell,
    ))
}

/// Tells on the terminal what an earlier run left and nobody can reach.
fn tell(left: std::io::Result<paddock_env::LeftParts>) {
    match left {
        Ok(left) => left
            .out_of_reach
            .iter()
            .for_each(|away| eprintln!("debrief-collect: {}", away.advice())),
        Err(e) => eprintln!("debrief-collect: what an earlier run left unfinished can't be looked up, so it stays: {e}"),
    }
}

/// Runs the CLI, writing normal output to `out`; `notes` is [`notes`]. The error carries the exit code and message.
pub fn run(args: &[String], out: &mut dyn Write, notes: impl FnOnce() -> paddock_env::Result<PartNotes>) -> Result<(), (i32, String)> {
    let mut plan_path: Option<PathBuf> = None;
    let mut out_dir = PathBuf::from(".");
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--print-default-plan" => {
                let _ = writeln!(out, "{}", CollectPlan::default_json());
                return Ok(());
            }
            "--plan" => plan_path = Some(it.next().ok_or((2, format!("--plan needs a file\n{USAGE}")))?.into()),
            "--out" => out_dir = it.next().ok_or((2, format!("--out needs a folder\n{USAGE}")))?.into(),
            "-h" | "--help" => {
                let _ = writeln!(out, "{USAGE}");
                return Ok(());
            }
            other => return Err((2, format!("unknown argument '{other}'\n{USAGE}"))),
        }
    }
    let plan = match plan_path {
        Some(p) => {
            let text = std::fs::read_to_string(&p).map_err(|e| (1, format!("cannot read {}: {e}", p.display())))?;
            CollectPlan::parse(&text).map_err(|e| (1, format!("{}: {e}", p.display())))?
        }
        None => CollectPlan::default(),
    };
    let notes = notes().map_err(|e| (1, format!("no folder for the notes about an unfinished bundle: {e}")))?;
    let collector = Collector::new(plan, &SystemRunner, &StderrProgress, &notes);
    let result = collector.run(&out_dir).map_err(|e| (1, format!("{e:#}")))?;
    let _ = writeln!(out, "{}", result.bundle.display());
    Ok(())
}
