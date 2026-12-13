//! The `devkit` program: arguments and environment in, the registry of built-in commands, the project config and the `PATH` plugins
//! resolved by `paddock-tool`'s contract. WP-D3 adds the commands; today it has `version` and `help`.

use paddock_cli::{CliError, CommonFlags, Format, Report, finish};
use paddock_tool::{Config, Registry, Resolved, ToolCommand};
use serde_json::json;
use std::path::PathBuf;

/// `devkit version`: the tool, its version and the contract it speaks.
struct Version;

impl ToolCommand for Version {
    fn name(&self) -> &'static str {
        "version"
    }
    fn about(&self) -> &'static str {
        "print the version of devkit and the contract it speaks"
    }
    fn run(&self, _args: &[String]) -> Result<Report, CliError> {
        let text = format!("devkit {} (contract {})", env!("CARGO_PKG_VERSION"), paddock_tool::CONTRACT);
        Ok(Report::new(
            json!({"tool": "devkit", "version": env!("CARGO_PKG_VERSION"), "contract": paddock_tool::CONTRACT.to_string()}),
            text,
        ))
    }
}

/// The built-in commands, in one place: a command is a module and one line here.
fn registry() -> Registry {
    Registry::new().with(Box::new(Version))
}

/// The folders of `PATH`, where `devkit-<name>` plugins are looked for.
fn path_dirs(path: Option<std::ffi::OsString>) -> Vec<PathBuf> {
    path.map(|p| std::env::split_paths(&p).collect()).unwrap_or_default()
}

/// Runs one command line (without the program name) and returns what to print, as `Report` or `CliError`.
fn dispatch(args: &[String], cwd: &std::path::Path, path: Vec<PathBuf>) -> Result<Report, CliError> {
    let reg = registry();
    let config = Config::find(cwd).map_err(CliError::from)?;
    let Some((name, rest)) = args.split_first() else {
        return Err(CliError::usage("no command given").with_hint("run `devkit help`"));
    };
    if name == "help" {
        let lines = reg.help(config.as_ref(), &path);
        return Ok(Report::new(json!({"commands": lines}), lines.join("\n")));
    }
    match reg.resolve(name, config.as_ref(), &path).map_err(CliError::from)? {
        Resolved::Builtin(c) => c.run(rest),
        Resolved::Configured { .. } | Resolved::OnPath(_) => Err(CliError::failure(format!(
            "plugin {name} is found; running plugins arrives with WP-D3"
        ))
        .with_hint("run it by its own path until then")),
    }
}

fn main() {
    let (flags, args) = CommonFlags::extract(&std::env::args().skip(1).collect::<Vec<_>>());
    let cwd = std::env::current_dir().unwrap_or_default();
    let result = dispatch(&args, &cwd, path_dirs(std::env::var_os("PATH")));
    let format = if flags.format == Format::Json { Format::Json } else { Format::Text };
    let (mut out, mut err) = (std::io::stdout(), std::io::stderr());
    std::process::exit(finish(format, result, &mut out, &mut err).code());
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(args: &[&str]) -> Result<Report, CliError> {
        let d = tempfile::tempdir().unwrap();
        std::fs::create_dir(d.path().join(".git")).unwrap();
        let args: Vec<String> = args.iter().map(|a| a.to_string()).collect();
        dispatch(&args, d.path(), Vec::new())
    }

    #[test]
    fn version_names_the_tool_and_the_contract() {
        let r = run(&["version"]).unwrap();
        assert!(r.text.starts_with("devkit 0.1.0 (contract 1.0)"), "{}", r.text);
        assert_eq!(r.json()["contract"], "1.0");
    }

    #[test]
    fn help_lists_the_built_ins_with_their_origin() {
        let r = run(&["help"]).unwrap();
        assert!(r.text.contains("version") && r.text.contains("built-in"), "{}", r.text);
    }

    #[test]
    fn no_command_and_an_unknown_one_are_usage_errors_with_a_next_step() {
        for args in [&[][..], &["nope"][..]] {
            let e = run(args).unwrap_err();
            assert_eq!(e.exit.code(), 2, "{e}");
            assert!(e.hint.contains("help"), "{}", e.hint);
        }
    }
}
