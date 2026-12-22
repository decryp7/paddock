use crate::cmd::roadmap::Here;
use crate::cmd::{Flow, Io};
use paddock_cli::{Exit, Report};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 130;

/// Ask a person something, after a look at what is written down already. When something about it is there it is printed and nothing is
/// written (exit 5): read it first, and ask again with `--new` when it does not answer the question. The question then stands under FOR
/// YOU until `answered` closes it.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The question, on one line.
    question: String,
    /// Why what was found does not answer it; it stays with the question.
    #[arg(long, value_name = "REASON")]
    new: Option<String>,
    /// The entries that cannot go on without the answer (comma separated).
    #[arg(long = "for", value_name = "ID", value_delimiter = ',')]
    waiting: Vec<u32>,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Here::open().and_then(|here| {
        let seen = here.read()?;
        let (found, unread) = here.search(&seen, &args.question)?;
        let reason = args.new.as_deref().map(str::trim).filter(|r| !r.is_empty());
        if !found.hits.is_empty() && reason.is_none() {
            let text = format!(
                "{}\nNothing was written. Read these first. If they do not answer it: `./dev roadmap ask \"...\" --new \"<why not>\"`",
                found.text()
            );
            return Ok(Report::new(super::hits(&found, &unread), super::with_unread(text, &unread)).with_exit(Exit::Findings));
        }
        let me = seen.settings.me.clone();
        let report = here.change("ask", |map, _, now| {
            let id = map.ask(&args.question, me.as_deref(), reason, &args.waiting, now)?;
            Ok(vec![format!(
                "{id} is a question{}: {}. With the answer: `roadmap answered {id} --by <decision>`",
                me.as_ref().map_or(String::new(), |m| format!(" for {m}")),
                args.question.trim()
            )])
        })?;
        for line in &unread {
            eprintln!("not measured: {line}");
        }
        Ok(report)
    }))
}
