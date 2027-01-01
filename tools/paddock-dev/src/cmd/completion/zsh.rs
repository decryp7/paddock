use crate::cmd::{Flow, Io};
use crate::completion::ZSH;
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;

/// Print the completion for zsh. It changes no file of yours: try it with `eval "$(./dev completion zsh)"`, and keep it by writing it
/// into a file that your .zshrc reads after `compinit`.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    Flow::Report(Ok(Report::new(serde_json::json!({"zsh": ZSH}), ZSH)))
}
