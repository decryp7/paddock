use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 40;

/// Run a command with a run log, a hang detector and its exit code: `./dev run [options] -- <command...>`. `./dev run --help` lists the options.
#[derive(clap::Args)]
#[command(disable_help_flag = true)]
pub(crate) struct Args {
    /// The options of `run`, `--`, and the command with its arguments.
    #[arg(trailing_var_arg = true, allow_hyphen_values = true)]
    line: Vec<String>,
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let typed = io
        .args
        .iter()
        .position(|a| a == "run")
        .map_or(args.line.as_slice(), |at| &io.args[at + 1..]);
    line(typed)
}

/// `run` of the command line `typed`, on this machine.
pub(super) fn line(typed: &[String]) -> Flow {
    let env: std::collections::HashMap<String, String> = crate::process_env::vars().collect();
    let cwd = std::env::current_dir().unwrap_or_default();
    // A step that this tool started itself has asked already (`run_step::run`).
    let asked = paddock_run::runner::part_of(&paddock_run::boot::env_get).is_some();
    let top = crate::run_step::top(&cwd);
    if let Some(root) = top.as_deref().filter(|_| !asked) {
        let _ = crate::disk::self_clean::on_heavy_step(root, &env);
        let _ = crate::env_health::on_heavy_step(root, &env);
        if let Err(why) = crate::worktree::build_dir::record_named(typed, root, &|k| env.get(k).cloned()) {
            eprintln!("::warning::run: the build folder has no owner, so nothing removes it with this worktree: {why}");
        }
        crate::local_sccache::start_before_step(&env);
    }
    let code = paddock_run::program::command_line(typed, &crate::run_step::around_at(&cwd, top, &env));
    Flow::Exit(paddock_run::exit::process_exit(code, cfg!(windows)))
}
