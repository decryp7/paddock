//! Trial only, never lands: the smallest program nextest can put around a test. It runs its arguments and leaves with their exit code.
fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    if args.is_empty() {
        eprintln!("test-watch: no program to run");
        std::process::exit(127);
    }
    match std::process::Command::new(&args[0]).args(&args[1..]).status() {
        Ok(s) => std::process::exit(s.code().unwrap_or(99)),
        Err(e) => {
            eprintln!("test-watch: {} did not start: {e}", args[0].display());
            std::process::exit(126);
        }
    }
}
