//! The `devkit` program: the process's arguments, folder and `PATH` in, the exit code out.

use devkit::{dispatch, path_dirs};
use paddock_cli::{CommonFlags, Format, finish};

fn main() {
    // The orphan guardian: a process that can start supervised children ends them when it is killed (ADR 0076 amendment 2026-11-09).
    paddock_proc::guardian::run_if_requested();
    let (flags, args) = CommonFlags::extract(&std::env::args().skip(1).collect::<Vec<_>>());
    let cwd = std::env::current_dir().unwrap_or_default();
    let result = dispatch(&args, &cwd, path_dirs(std::env::var_os("PATH")));
    let format = if flags.format == Format::Json { Format::Json } else { Format::Text };
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    std::process::exit(finish(format, result, &mut out, &mut err).code());
}
