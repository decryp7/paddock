//! The command registry (ADR 0022 G.4): built-ins are modules registered in one place, then the project's configured plugins, then
//! `devkit-<name>` binaries on `PATH`. A built-in cannot be shadowed. A command is a module plus one line (open/closed).

use crate::config::{Class, CommandSpec, Config};
use crate::error::ToolError;
use paddock_cli::{CliError, Report};
use std::path::{Path, PathBuf};

/// A built-in command.
pub trait ToolCommand: Send + Sync {
    /// The name on the command line (`[a-z0-9-]`).
    fn name(&self) -> &'static str;
    /// One line for `help`.
    fn about(&self) -> &'static str;
    /// `report` (the default) or `wrapper`.
    fn class(&self) -> Class {
        Class::Report
    }
    /// Runs the command on its arguments (the common flags are already taken out).
    fn run(&self, args: &[String]) -> Result<Report, CliError>;
}

/// Where a command came from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Origin {
    /// Compiled into the tool.
    Builtin,
    /// Named in `[commands]` of the project config.
    Configured,
    /// An executable `devkit-<name>` on `PATH`.
    Path,
}

impl Origin {
    /// The word `help` prints.
    pub fn label(self) -> &'static str {
        match self {
            Origin::Builtin => "built-in",
            Origin::Configured => "project",
            Origin::Path => "PATH",
        }
    }
}

/// What a name resolved to.
pub enum Resolved<'a> {
    /// A built-in.
    Builtin(&'a dyn ToolCommand),
    /// A configured plugin: its program, its class and the contract it declares.
    Configured {
        /// The program to start.
        program: PathBuf,
        /// How it is run.
        class: Class,
        /// The declared contract.
        contract: String,
    },
    /// A `devkit-<name>` binary: the file found on `PATH`. It checks `DEVKIT_CONTRACT` itself.
    OnPath(PathBuf),
}

/// The built-in commands, in registration order.
#[derive(Default)]
pub struct Registry {
    commands: Vec<Box<dyn ToolCommand>>,
}

impl Registry {
    /// An empty registry.
    pub fn new() -> Registry {
        Registry::default()
    }

    /// Registers a built-in. A name registered twice is a programming error found by a test of the caller: the first wins.
    pub fn with(mut self, command: Box<dyn ToolCommand>) -> Registry {
        if !self.commands.iter().any(|c| c.name() == command.name()) {
            self.commands.push(command);
        }
        self
    }

    /// Resolves `name`: built-ins first (never shadowed), then `[commands]`, then `devkit-<name>` in the `path_dirs` folders.
    pub fn resolve<'a>(
        &'a self,
        name: &str,
        config: Option<&Config>,
        path_dirs: &[PathBuf],
    ) -> Result<Resolved<'a>, ToolError> {
        if let Some(c) = self.commands.iter().find(|c| c.name() == name) {
            return Ok(Resolved::Builtin(c.as_ref()));
        }
        if let Some((cfg, spec)) = config.and_then(|c| c.commands.get(name).map(|s| (c, s))) {
            return Ok(configured(cfg, spec));
        }
        if let Some(found) = find_on_path(&format!("devkit-{name}"), path_dirs) {
            return Ok(Resolved::OnPath(found));
        }
        Err(ToolError::UnknownCommand(name.chars().take(64).collect()))
    }

    /// The `help` lines: every command, its origin and its text, built-ins first, then configured ones by name, then `PATH` ones.
    pub fn help(&self, config: Option<&Config>, path_dirs: &[PathBuf]) -> Vec<String> {
        let mut lines: Vec<String> = self
            .commands
            .iter()
            .map(|c| {
                format!(
                    "{:<20} {:<9} {}",
                    c.name(),
                    Origin::Builtin.label(),
                    c.about()
                )
            })
            .collect();
        if let Some(cfg) = config {
            for (name, spec) in &cfg.commands {
                if self.commands.iter().any(|c| c.name() == name) {
                    continue; // shadowed: never listed as if it ran
                }
                let program = cfg.program(spec);
                lines.push(format!(
                    "{:<20} {:<9} {}",
                    name,
                    Origin::Configured.label(),
                    program.display()
                ));
            }
        }
        for (name, file) in on_path(path_dirs) {
            if !self.commands.iter().any(|c| c.name() == name)
                && !config.is_some_and(|c| c.commands.contains_key(&name))
            {
                lines.push(format!(
                    "{:<20} {:<9} {}",
                    name,
                    Origin::Path.label(),
                    file.display()
                ));
            }
        }
        lines
    }
}

fn configured<'a>(cfg: &Config, spec: &CommandSpec) -> Resolved<'a> {
    Resolved::Configured {
        program: cfg.program(spec),
        class: spec.class,
        contract: spec.contract.clone(),
    }
}

fn executable(file: &Path) -> bool {
    let Ok(m) = std::fs::metadata(file) else {
        return false;
    };
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        m.is_file() && m.permissions().mode() & 0o111 != 0
    }
    #[cfg(not(unix))]
    {
        m.is_file()
    }
}

fn find_on_path(file_name: &str, dirs: &[PathBuf]) -> Option<PathBuf> {
    let candidates: Vec<String> = if cfg!(windows) {
        vec![format!("{file_name}.exe")]
    } else {
        vec![file_name.to_string()]
    };
    dirs.iter()
        .flat_map(|d| candidates.iter().map(move |c| d.join(c)))
        .find(|f| executable(f))
}

/// Every `devkit-<name>` executable in the folders, first folder wins for a name, sorted by name.
fn on_path(dirs: &[PathBuf]) -> Vec<(String, PathBuf)> {
    let mut found: std::collections::BTreeMap<String, PathBuf> = std::collections::BTreeMap::new();
    for d in dirs {
        let Ok(rd) = std::fs::read_dir(d) else {
            continue;
        };
        for e in rd.flatten() {
            let file = e.file_name().to_string_lossy().into_owned();
            // On Windows only `devkit-<name>.exe` is a plugin: a file of that name without the suffix cannot be started.
            let stem = if cfg!(windows) {
                file.strip_suffix(".exe")
            } else {
                Some(file.strip_suffix(".exe").unwrap_or(&file))
            };
            if let Some(name) = stem.and_then(|s| s.strip_prefix("devkit-"))
                && !name.is_empty()
                && executable(&e.path())
            {
                found.entry(name.to_string()).or_insert_with(|| e.path());
            }
        }
    }
    found.into_iter().collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Fixed(&'static str);
    impl ToolCommand for Fixed {
        fn name(&self) -> &'static str {
            self.0
        }
        fn about(&self) -> &'static str {
            "about"
        }
        fn run(&self, _: &[String]) -> Result<Report, CliError> {
            Ok(Report::new(serde_json::json!({}), "ran"))
        }
    }

    fn config(text: &str) -> Config {
        Config::parse(Path::new("p/devkit.toml"), text).unwrap()
    }

    fn plugin(dir: &Path, name: &str) -> PathBuf {
        let f = dir.join(if cfg!(windows) {
            format!("{name}.exe")
        } else {
            name.to_string()
        });
        std::fs::write(&f, b"x").unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&f, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        f
    }

    #[test]
    fn a_built_in_wins_over_a_configured_plugin_and_a_path_binary_of_its_name() {
        let d = tempfile::tempdir().unwrap();
        plugin(d.path(), "devkit-check");
        let cfg = config("[commands]\ncheck = { bin = \"other\", contract = \"1.0\" }");
        let r = Registry::new().with(Box::new(Fixed("check")));
        assert!(matches!(
            r.resolve("check", Some(&cfg), &[d.path().into()]),
            Ok(Resolved::Builtin(_))
        ));
        assert!(
            !r.help(Some(&cfg), &[d.path().into()])
                .iter()
                .any(|l| l.contains("project") || l.contains("PATH")),
            "shadowed ones are not listed"
        );
    }

    #[test]
    fn the_order_is_built_in_then_project_then_path_and_an_unknown_name_is_an_error() {
        let d = tempfile::tempdir().unwrap();
        let on_path = plugin(d.path(), "devkit-foo");
        plugin(d.path(), "devkit-bar");
        let cfg = config(
            "[commands]\nbar = { path = \"tools/devkit-bar\", contract = \"1.0\", class = \"wrapper\" }",
        );
        let r = Registry::new();
        let dirs = [d.path().to_path_buf()];
        assert!(matches!(r.resolve("foo", None, &dirs), Ok(Resolved::OnPath(f)) if f == on_path));
        match r.resolve("bar", Some(&cfg), &dirs) {
            Ok(Resolved::Configured {
                program,
                class,
                contract,
            }) => {
                assert_eq!(
                    (program, class, contract.as_str()),
                    (PathBuf::from("p/tools/devkit-bar"), Class::Wrapper, "1.0")
                );
            }
            _ => panic!("the project plugin must win over the PATH one"),
        }
        assert_eq!(
            r.resolve("nope", None, &dirs).err(),
            Some(ToolError::UnknownCommand("nope".into()))
        );
        assert!(
            r.resolve("foo", None, &[]).is_err(),
            "no PATH folder, no plugin"
        );
    }

    #[test]
    fn help_lists_every_kind_with_where_it_came_from() {
        let d = tempfile::tempdir().unwrap();
        plugin(d.path(), "devkit-zed");
        std::fs::write(d.path().join("devkit-notexec"), b"x").unwrap();
        #[cfg(unix)]
        {
            std::fs::write(d.path().join("not-ours"), b"x").unwrap();
        }
        let cfg = config("[commands]\nmine = { bin = \"m\", contract = \"1.0\" }");
        let r = Registry::new()
            .with(Box::new(Fixed("a")))
            .with(Box::new(Fixed("a")));
        let h = r.help(Some(&cfg), &[d.path().into()]);
        assert_eq!(h.len(), 3, "{h:?}");
        assert!(h[0].starts_with("a ") && h[0].contains("built-in"));
        assert!(h[1].starts_with("mine") && h[1].contains("project"));
        assert!(h[2].starts_with("zed") && h[2].contains("PATH"));
        #[cfg(unix)]
        assert!(
            !h.iter().any(|l| l.contains("notexec")),
            "a file without the executable bit is not a plugin"
        );
    }
}
