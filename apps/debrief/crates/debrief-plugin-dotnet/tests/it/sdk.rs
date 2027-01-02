//! The one way these tests start the installed .NET SDK (ER-14). The computer may be somebody's own, so a call writes only below the folder
//! that the test gives it, changes no setting of the user and leaves no build server behind.
//!
//! Read on 2 January 2027: learn.microsoft.com "`.NET` environment variables" (a first run adds the tools folder to the user's `PATH` and
//! makes a certificate, unless told not to) and "Managing the global packages and cache folders", and NuGet's `NuGetEnvironment.cs`
//! (settings and caches stand below `APPDATA` and `LOCALAPPDATA`). One empty file is left that no variable moves: on Windows NuGet marks its
//! own one-time clean-up in the user's `NuGet\Migrations` folder (`MigrationRunner.cs`), when no earlier restore has done so.

use std::path::{Path, PathBuf};
use std::process::Command;

/// The folders that a call would otherwise take from the user, each with its place below the test's folder.
const FOLDERS: [(&str, &str); 8] = [
    ("DOTNET_CLI_HOME", "home"),
    ("NUGET_PACKAGES", "packages"),
    ("NUGET_HTTP_CACHE_PATH", "http-cache"),
    ("NUGET_PLUGINS_CACHE_PATH", "plugins-cache"),
    ("NUGET_SCRATCH", "scratch"),
    ("APPDATA", "settings"),
    ("LOCALAPPDATA", "local"),
    ("XDG_DATA_HOME", "local"),
];

/// What a call must not do: report its use, greet, change the user's `PATH`, make a certificate, look for workloads, or keep a compiler or
/// a build process running after it.
const SWITCHES: [(&str, &str); 6] = [
    ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
    ("DOTNET_NOLOGO", "1"),
    ("DOTNET_ADD_GLOBAL_TOOLS_TO_PATH", "false"),
    ("DOTNET_GENERATE_ASPNET_CERTIFICATE", "false"),
    ("DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE", "true"),
    ("MSBUILDDISABLENODEREUSE", "1"),
];

/// A call of the SDK that keeps to `own`, a folder of the test.
#[allow(clippy::disallowed_methods, reason = "a test starts the SDK directly (no console window concerns)")]
pub fn call(dotnet: &Path, own: &Path) -> Command {
    let mut cmd = Command::new(dotnet);
    if planted("planted_folder") {
        cmd.envs(SWITCHES);
        return cmd;
    }
    if planted("planted_switch") {
        cmd.envs(FOLDERS.map(|(name, folder)| (name, own.join(folder))));
        return cmd;
    }
    cmd.envs(FOLDERS.map(|(name, folder)| (name, own.join(folder)))).envs(SWITCHES);
    cmd
}

/// The call that builds the project in `project` for `tfm` into `own/out`. Only .NET Framework needs a package (its reference assemblies);
/// for every other target the build has no package source, so it can fetch nothing.
pub fn build(dotnet: &Path, own: &Path, project: &Path, tfm: &str, x86: bool) -> std::io::Result<Command> {
    let source = if tfm == "net462" || planted("planted_source") {
        r#"<add key="nuget.org" value="https://api.nuget.org/v3/index.json" />"#
    } else {
        ""
    };
    let config = own.join("nuget.config");
    std::fs::write(
        &config,
        format!("<configuration><packageSources><clear />{source}</packageSources></configuration>"),
    )?;
    let mut cmd = call(dotnet, own);
    cmd.current_dir(project)
        .args(["build", "-c", "Release", "-f", tfm, "-o"])
        .arg(out(own))
        // The project names two targets; a restore would fetch what the other one needs.
        .arg(format!("-p:TargetFrameworks={tfm}"))
        .arg(format!("-p:RestoreConfigFile={}", config.display()))
        .arg("-p:UseSharedCompilation=false")
        .arg(format!(
            "-p:BaseIntermediateOutputPath={}{}",
            own.join("obj").display(),
            std::path::MAIN_SEPARATOR
        ));
    if x86 {
        cmd.arg("-p:PlatformTarget=x86");
    }
    Ok(cmd)
}

/// Where [`build`] puts the program.
pub fn out(own: &Path) -> PathBuf {
    own.join("out")
}

/// Starts nothing: it reads what the call would get.
#[test]
fn a_build_keeps_to_the_folder_of_its_test_and_fetches_no_package_it_does_not_need() {
    let dir = tempfile::tempdir().unwrap();
    let own = dir.path();
    for (tfm, fetches) in [("net10.0", false), ("net462", true)] {
        let cmd = build(Path::new("dotnet"), own, Path::new("project"), tfm, false).unwrap();
        let env = |name: &str| cmd.get_envs().find(|(n, _)| *n == name).and_then(|(_, v)| v).map(PathBuf::from);
        for folder in [
            "DOTNET_CLI_HOME",
            "NUGET_PACKAGES",
            "NUGET_HTTP_CACHE_PATH",
            "NUGET_PLUGINS_CACHE_PATH",
            "NUGET_SCRATCH",
            "APPDATA",
            "LOCALAPPDATA",
            "XDG_DATA_HOME",
        ] {
            assert!(
                env(folder).is_some_and(|p| p.starts_with(own) && p != own),
                "{folder}: {:?}",
                env(folder)
            );
        }
        for (switch, value) in [
            ("DOTNET_CLI_TELEMETRY_OPTOUT", "1"),
            ("DOTNET_NOLOGO", "1"),
            ("DOTNET_ADD_GLOBAL_TOOLS_TO_PATH", "false"),
            ("DOTNET_GENERATE_ASPNET_CERTIFICATE", "false"),
            ("DOTNET_CLI_WORKLOAD_UPDATE_NOTIFY_DISABLE", "true"),
            ("MSBUILDDISABLENODEREUSE", "1"),
        ] {
            assert_eq!(env(switch), Some(PathBuf::from(value)), "{switch}");
        }
        let args: Vec<String> = cmd.get_args().map(|a| a.to_string_lossy().into_owned()).collect();
        let config = own.join("nuget.config");
        for arg in [
            "-p:UseSharedCompilation=false".to_string(),
            format!("-p:TargetFrameworks={tfm}"),
            format!("-p:RestoreConfigFile={}", config.display()),
        ] {
            assert!(args.contains(&arg), "{arg} is missing in {args:?}");
        }
        let text = std::fs::read_to_string(&config).unwrap();
        assert!(text.contains("<clear />"), "the user's own sources count: {text}");
        assert_eq!(text.contains("https://"), fetches, "{tfm}: {text}");
    }
}

fn planted(name: &str) -> bool {
    std::env::args().any(|a| a.contains(name))
}

#[test]
fn planted_folder() {
    a_build_keeps_to_the_folder_of_its_test_and_fetches_no_package_it_does_not_need();
}

#[test]
fn planted_switch() {
    a_build_keeps_to_the_folder_of_its_test_and_fetches_no_package_it_does_not_need();
}

#[test]
fn planted_source() {
    a_build_keeps_to_the_folder_of_its_test_and_fetches_no_package_it_does_not_need();
}
