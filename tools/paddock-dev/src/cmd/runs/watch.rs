use super::scrub;
use crate::ci_runs::{SERVER, client::Client, token};
use crate::cmd::{Flow, Io};
use crate::runs::watch::{self, View, Watcher};
use crate::wait::CurlHttp;
use paddock_cli::Report;
use paddock_run::clock::{Clock, SystemClock};
use paddock_run::front::coverage::Coverage;
use std::io::IsTerminal;
use std::time::{Duration, Instant};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 35;

/// Between two looks at this machine.
const LOOK: Duration = Duration::from_secs(2);
/// Between two questions to the server, and to the log of typed commands; without a terminal also between two answers here.
const ASK: Duration = Duration::from_secs(15);
/// Between the two looks of `--once`: how many cores are used is only known from two.
const SHORT: Duration = Duration::from_millis(500);

/// Shows what runs now: the commands on this machine with their programs, cores and last line, which typed commands are not on record, the
/// landing that is under way, and the CI's unfinished runs with the step each job is in. Refreshes until it is stopped. Reads only.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// Shows it one time.
    #[arg(long)]
    once: bool,
    /// Leaves the CI out.
    #[arg(long)]
    no_ci: bool,
    /// The longest to watch.
    #[arg(long, value_name = "DURATION", value_parser = crate::wait::parse_duration, default_value = "3h", conflicts_with = "once")]
    max: Duration,
    /// The repository.
    #[arg(long, default_value = crate::ci_server::REPO)]
    repo: String,
    /// The Gitea server.
    #[arg(long, default_value = SERVER)]
    server: String,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    Flow::Report(Ok(execute(&args, io)))
}

fn now() -> i64 {
    i64::try_from(SystemClock.now_micros()).unwrap_or(0)
}

fn execute(a: &Args, io: &mut Io<'_>) -> Report {
    let config = super::log::config();
    let runs = config.runs_dir();
    let land = super::open::land_dir();
    let token = token().map_err(|e| e.to_string());
    // conformance: dropped-error — without a token there is none to hide, and the picture itself says why the server is not asked
    let hidden = token.clone().unwrap_or_default();
    let mut http = CurlHttp;
    let mut client = token.map(|t| Client::new(&mut http, &a.server, &a.repo, &t));
    let (mut watcher, mut view) = (Watcher::default(), View::default());
    let mut asked: Option<Instant> = None;
    let mut look = |view: &mut View| {
        view.local = watcher.look(&runs);
        view.landing = land.as_deref().map_or(Ok(None), watch::landing);
        // clock: matter — how often the server is asked; it ends nothing
        if asked.is_some_and(|t| t.elapsed() < ASK) {
            return;
        }
        asked = Some(Instant::now());
        view.typed = Some(Coverage::here(&config, SystemClock.now_secs()));
        if !a.no_ci {
            let ci = match &mut client {
                Ok(c) => watch::ci(c).map_err(|e| scrub(&e, &hidden)),
                Err(why) => Err(why.clone()),
            };
            view.ci = Some((now(), ci));
        }
    };
    look(&mut view);
    if a.once || io.json {
        std::thread::sleep(SHORT);
        look(&mut view);
        return Report::new(view.json(), view.text(now()).join("\n"));
    }
    let terminal = std::io::stdout().is_terminal();
    // clock: matter — the longest time that a person gave
    let until = Instant::now() + a.max;
    loop {
        let mut text = view.text(now()).join("\n");
        // A terminal shows one picture that changes, a file one after the other.
        text = if terminal {
            format!("\u{1b}[H\u{1b}[2J{text}")
        } else {
            format!("{text}\n")
        };
        let left = until.saturating_duration_since(Instant::now());
        if crate::log_text::write_line(io.out, &text).is_err() || left.is_zero() {
            break;
        }
        std::thread::sleep(if terminal { LOOK } else { ASK }.min(left));
        look(&mut view);
    }
    Report::new(serde_json::json!({"watched": true}), "")
}
