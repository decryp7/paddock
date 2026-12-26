//! `dyno-helper`: Dyno's privileged helper (ADR 0006, 0016). See the library for what each command does.

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(dyno_helper::cli::main(&args));
}
