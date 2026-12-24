use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use crate::roadmap::typed;
use devkit_roadmap::{Sight, warnings};
use paddock_cli::{Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 110;

/// Check the files and print every warning. Exit 5 when there is one, 6 when there is none but something could not be measured.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let seen = here.read()?;
        let (found, unread) = warnings(&seen.roadmap, &seen.settings, &here.sight, &here.now);
        let mut lines: Vec<String> = seen.broken.iter().map(|b| format!("file: {b}")).collect();
        lines.extend(found.iter().map(|w| format!("{}: {}", w.rule, typed(&w.text))));
        // What this version never reads is on every page; it makes no check blind.
        let known = here.sight.unread();
        let blind = unread.iter().any(|u| !known.contains(u));
        let exit = match (lines.is_empty(), blind) {
            (false, _) => Exit::Findings,
            (true, true) => Exit::NotMeasured,
            (true, false) => Exit::Ok,
        };
        let data = serde_json::json!({"warnings": lines, "not_measured": unread});
        if lines.is_empty() {
            lines.push("no warning".into());
        }
        lines.push(format!("not measured: {}", unread.join(", ")));
        Ok(Report::new(data, lines.join("\n")).with_exit(exit))
    }))
}
