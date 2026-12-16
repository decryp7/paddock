use crate::cmd::{Flow, Io};
use crate::mutants_gate;
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 30;


/// Print the pinned cargo-mutants version (`mutants_gate::PIN`): the one definition mutants.yml installs it from.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Ok(Report::new(serde_json::json!({"pin": mutants_gate::PIN}), mutants_gate::PIN)))
}
