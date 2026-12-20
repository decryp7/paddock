use crate::cmd::{Flow, Io};
use crate::env_health;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 61;

/// The machine's health: disk, load and CPU, memory and swap, the open-file limit, the sccache server, the CI server and the size of each
/// kept build folder (read-only). `health check` applies the levels: the disk warns at 70% full naming the biggest kept folders and,
/// at 85%, prunes the oldest build output and says what went; the rest only warns. It never turns a code check red. Thresholds are the
/// machine's (`git config paddock.health.<key>`, `~/.config/paddock/health.toml`), defaults in code (decision 805).
#[derive(clap::Args)]
pub(crate) struct Args {
    #[command(flatten)]
    inner: env_health::HealthArgs,
}

pub(crate) fn run(args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(env_health::command(&args.inner))
}
