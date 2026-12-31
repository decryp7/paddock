//! The `dyno` program.
fn main() {
    if let Some(code) = paddock_proc::self_test::handle(dyno_core::names::COMMAND, env!("CARGO_PKG_VERSION"), &[]) {
        std::process::exit(code);
    }
    let args: Vec<String> = std::env::args().skip(1).collect();
    // The agent's own commands (`dyno agent --version`, `dyno agent service install`) with this console and the agent's exit code.
    if let Some(rest) = dyno_cli::agent_args(&args) {
        std::process::exit(run_agent(rest));
    }
    if dyno_cli::is_mcp(&args) {
        let code = dyno_cli::run_mcp(
            &args,
            std::env::var(dyno_core::names::MCP_KEY_VARIABLE).ok(),
            &mut std::io::stderr().lock(),
        );
        std::process::exit(code);
    }
    let env = match dyno_cli::Env::from_process() {
        Ok(e) => e,
        Err(why) => {
            eprintln!("dyno: {why}");
            std::process::exit(78);
        }
    };
    let (mut out, mut err) = (std::io::stdout().lock(), std::io::stderr().lock());
    std::process::exit(dyno_cli::run(&args, &env, &mut out, &mut err));
}

/// Runs the `dyno-agent` program next to this one with `args`, on this console, and returns its exit code. The CLI never
/// links the agent (ADR 0014); on Windows the agent is a GUI-subsystem program and a prompt neither waits for it nor shows its
/// output, but a console program that starts it and waits does.
fn run_agent(args: &[String]) -> i32 {
    let exe = match std::env::current_exe() {
        Ok(p) => p.with_file_name(dyno_core::names::file_name(dyno_core::names::AGENT)),
        Err(e) => {
            eprintln!("dyno: cannot find the agent program ({e})");
            return 1;
        }
    };
    // In this terminal: no creation flags, so Ctrl+C and the output reach the agent; counted for budget tests.
    match paddock_env::command::attached_command(&exe).args(args).status() {
        Ok(status) => status.code().unwrap_or(1),
        Err(e) => {
            eprintln!("dyno: could not run {} ({e})", exe.display());
            1
        }
    }
}
