use crate::cmd::{Flow, Io};
use crate::local_sccache;
use paddock_cli::Report;
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 10;


/// Print `export` lines for the shell: `eval "$(./dev sccache env)"`.
#[derive(clap::Args)]
pub(crate) struct Args {}

pub(crate) fn run(_args: Args, _io: &mut Io<'_>) -> Flow {
    let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    for w in local_sccache::shell_warnings(&env) {
        eprintln!("{w}");
    }
    let ready = local_sccache::prepare_and_say(&env, local_sccache::Install::OnDemand);
    if let Some(r) = &ready {
        local_sccache::say_machine_config(&env, r);
    }
    let lines = ready.map(|r| local_sccache::shell_lines(&r)).unwrap_or_default();
    Flow::Report(Ok(Report::new(serde_json::json!({ "lines": lines }), lines.join("\n"))))
}
