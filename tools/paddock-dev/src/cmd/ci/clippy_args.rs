use crate::clippy_forms::{self, Packages, System};
use crate::cmd::{Flow, Io};
/// Where the command stands in `--help`, ascending (user decision 417: the generated registry keeps the order the hand-written one had).
#[allow(dead_code)]
pub const ORDER: u32 = 153;

/// The looks of Clippy at a workspace, one on a line for `run-test.yml`: the look's name, then cargo's arguments. They are the push check's own
/// (`clippy_forms`), with the findings as messages for a program and with `--keep-going`, which goes on after the first package with a
/// finding. Where the push check also reads the code for Windows, those looks follow. Exit 2 when the packages can't be read, 1 when the
/// contract of the app can't.
#[derive(clap::Args)]
pub(crate) struct Args {
    /// The Cargo workspace folder, relative to the repository root (crates, tools/paddock-dev, apps/<app>).
    #[arg(long)]
    workspace: String,
    /// The packages, with a space between two, or `*` for the whole workspace.
    #[arg(long)]
    packages: String,
    /// The repository root (default: the folder containing .git, found from the current folder).
    #[arg(long)]
    root: Option<std::path::PathBuf>,
}

/// The lines for `packages` of `ws`, with the looks for Windows when `windows`.
fn lines(ws: &str, packages: &Packages, windows: bool) -> String {
    let of = |f: clippy_forms::Form, system: System| {
        let mut args = clippy_forms::arguments(f.every_feature, packages, system);
        let after = args.iter().position(|a| a == "clippy").map_or(0, |at| at + 1);
        args.splice(after..after, ["--message-format=json", "--keep-going"].map(String::from));
        // The push check's row for Windows has this name too.
        let name = match system {
            System::Here => f.name.to_string(),
            System::Windows => f.name.replacen("clippy", "clippy-windows", 1),
        };
        format!("{name} {}", args.join(" "))
    };
    let mut out = Vec::new();
    for system in [Some(System::Here), windows.then_some(System::Windows)].into_iter().flatten() {
        out.extend(clippy_forms::of(ws).into_iter().map(|f| of(f, system)));
    }
    out.join("\n")
}

/// Whether `ws` is read for Windows, by the rule of the push check.
fn windows(root: &std::path::Path, ws: &str) -> Result<bool, String> {
    let contract = match ws.strip_prefix("apps/") {
        Some(app) => crate::pre_push::app_contract(root, app)?,
        None => None,
    };
    Ok(clippy_forms::for_windows(ws, contract.is_some_and(|c| c["windowsClippy"] == true)))
}

pub(crate) fn run(args: Args, io: &mut Io<'_>) -> Flow {
    let packages = match Packages::parse(&args.packages) {
        Ok(p) => p,
        Err(why) => return Flow::Report(Err(paddock_cli::CliError::usage(format!("--packages: {why}.")))),
    };
    let root = match crate::repo_root::repo_root(args.root.as_deref()) {
        Ok(r) => r,
        Err(e) => return Flow::Report(Err(e)),
    };
    let windows = match windows(&root, &args.workspace) {
        Ok(w) => w,
        Err(why) => {
            paddock_cli::note(
                io.err,
                &format!(
                    "::error::ci clippy-args: {why}. Next step: repair the paddock.ci.json of {}.",
                    args.workspace
                ),
            );
            return Flow::Exit(1);
        }
    };
    // The caller looks only at what it reads here, so a line that got lost is a failure.
    match crate::log_text::write_line(io.out, &lines(&args.workspace, &packages, windows)) {
        Ok(()) => Flow::Exit(0),
        Err(e) => {
            paddock_cli::note(
                io.err,
                &format!(
                    "::error::ci clippy-args: the looks could not be written to standard output: {e}. Next step: look at what reads them."
                ),
            );
            Flow::Exit(1)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_look_is_the_push_checks_with_findings_for_a_program() {
        assert_eq!(
            lines("kit", &Packages::All, true),
            "clippy clippy --message-format=json --keep-going --workspace --all-targets --all-features --locked -- -D warnings\n\
             clippy-default clippy --message-format=json --keep-going --workspace --all-targets --locked -- -D warnings\n\
             clippy-windows xwin clippy --message-format=json --keep-going --target x86_64-pc-windows-msvc --workspace --all-targets --all-features --locked -- -D warnings\n\
             clippy-windows-default xwin clippy --message-format=json --keep-going --target x86_64-pc-windows-msvc --workspace --all-targets --locked -- -D warnings"
        );
        assert_eq!(
            lines("apps/dyno", &Packages::Named(vec!["a".into(), "b".into()]), false),
            "clippy clippy --message-format=json --keep-going -p a -p b --all-targets --locked -- -D warnings"
        );
    }

    /// The real contracts, and one that says no, one that is broken.
    #[test]
    fn an_app_is_read_for_windows_when_its_contract_says_so() {
        let real = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
        for (ws, want) in [
            ("crates", true),
            ("kit", true),
            ("tools/paddock-dev", true),
            ("apps/debrief", true),
            ("templates/x", false),
        ] {
            assert_eq!(windows(&real, ws), Ok(want), "{ws}");
        }
        let dir = tempfile::tempdir().unwrap();
        for (app, text) in [("no", "{\"windowsClippy\": false}"), ("broken", "{")] {
            let app = dir.path().join("apps").join(app);
            std::fs::create_dir_all(&app).unwrap();
            std::fs::write(app.join("paddock.ci.json"), text).unwrap();
        }
        assert_eq!(windows(dir.path(), "apps/no"), Ok(false));
        assert_eq!(windows(dir.path(), "apps/none"), Ok(false));
        assert!(windows(dir.path(), "apps/broken").is_err());
    }
}
