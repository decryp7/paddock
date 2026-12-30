//! Makes every package that a system makes of an app, and compares each with `bundle.toml`.

use crate::check::{self, Finding, Purpose};
use crate::stage::{BundleError, Source, unwritten, write};
use crate::{appimage, deb, installer, macos, windows};
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// What a package is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The app's folder for macOS.
    App,
    /// The installer for Windows.
    Installer,
    /// The package for Debian and Ubuntu.
    Deb,
    /// One file for any Linux.
    AppImage,
}

impl fmt::Display for Kind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(match self {
            Kind::App => "app",
            Kind::Installer => "installer",
            Kind::Deb => ".deb",
            Kind::AppImage => "AppImage",
        })
    }
}

/// The packages that `system` makes, a name of [`std::env::consts::OS`].
pub fn kinds(system: &str) -> &'static [Kind] {
    match system {
        "macos" => &[Kind::App],
        "windows" => &[Kind::Installer],
        "linux" => &[Kind::Deb, Kind::AppImage],
        _ => &[],
    }
}

/// How it went with one package.
#[derive(Debug)]
pub enum Outcome {
    /// It is there, and this is wrong with it.
    Made(PathBuf, Vec<Finding>),
    /// It could not be made or not be compared.
    Failed(BundleError),
    /// The tool that makes it isn't there. `found` is wrong with what would go into the package.
    NoTool {
        /// The variable that names the tool.
        variable: &'static str,
        /// What is wrong all the same.
        found: Vec<Finding>,
    },
}

/// What a run ended with.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    /// Every package of this system is there, and nothing is wrong with one.
    Good,
    /// Something is wrong, or there was nothing to make.
    Bad,
    /// Nothing is wrong, but a package was not made because its tool is missing.
    NotMeasured,
}

/// The one answer of a run.
pub fn verdict(outcomes: &[(Kind, Outcome)]) -> Verdict {
    let bad = |outcome: &Outcome| match outcome {
        Outcome::Made(_, found) | Outcome::NoTool { found, .. } => !found.is_empty(),
        Outcome::Failed(_) => true,
    };
    if outcomes.is_empty() || outcomes.iter().any(|(_, outcome)| bad(outcome)) {
        return Verdict::Bad;
    }
    let no_tool = |outcome: &Outcome| matches!(outcome, Outcome::NoTool { .. });
    if outcomes.iter().any(|(_, outcome)| no_tool(outcome)) {
        return Verdict::NotMeasured;
    }
    Verdict::Good
}

/// Makes the package `kind` of the built `programs` in the folder `out` and compares it. `variable` gives the variables that name the
/// tools (`packing-tools.toml`).
pub fn make(
    kind: Kind,
    source: &Source,
    programs: &Path,
    out: &Path,
    variable: &dyn Fn(&str) -> Option<OsString>,
) -> Outcome {
    let made = match kind {
        Kind::App => app(source, programs, out),
        Kind::Installer => windows_installer(source, programs, out, variable(MAKENSIS)),
        Kind::Deb => debian(source, programs, out),
        Kind::AppImage => app_image(source, programs, out, variable(APPIMAGE_TOOLS)),
    };
    made.unwrap_or_else(Outcome::Failed)
}

const MAKENSIS: &str = "PADDOCK_MAKENSIS";
const APPIMAGE_TOOLS: &str = "PADDOCK_APPIMAGE_TOOLS";

fn app(source: &Source, programs: &Path, out: &Path) -> Result<Outcome, BundleError> {
    let app = out.join(macos::folder(source));
    write(&macos::items(source)?, programs, &app)?;
    macos::seal(&app, source)?;
    let found = check::app(&app, source, Purpose::Try)?;
    Ok(Outcome::Made(app, found))
}

fn debian(source: &Source, programs: &Path, out: &Path) -> Result<Outcome, BundleError> {
    let work = folder(out, "deb")?;
    write(&deb::items(source)?, programs, &work.join("packed"))?;
    let package = deb::pack(&work.join("packed"), source, out)?;
    let found = deb::check(&package, source, Purpose::Try, &work.join("unpacked"))?;
    Ok(Outcome::Made(package, found))
}

fn app_image(
    source: &Source,
    programs: &Path,
    out: &Path,
    tools: Option<OsString>,
) -> Result<Outcome, BundleError> {
    let work = folder(out, "appimage")?;
    let packed = work.join("packed");
    write(&appimage::items(source)?, programs, &packed)?;
    let Some(tools) = tools else {
        appimage::prepare(&packed, source)?;
        return Ok(Outcome::NoTool {
            variable: APPIMAGE_TOOLS,
            found: appimage::folder(&packed, source)?,
        });
    };
    let tools = appimage::Tools::open(Path::new(&tools))?;
    let image = appimage::pack(&packed, source, &tools, out)?;
    let found = appimage::check(&image, source, Purpose::Try, &work.join("unpacked"))?;
    Ok(Outcome::Made(image, found))
}

fn windows_installer(
    source: &Source,
    programs: &Path,
    out: &Path,
    makensis: Option<OsString>,
) -> Result<Outcome, BundleError> {
    let work = folder(out, "installer")?;
    let Some(makensis) = makensis else {
        installer::prepare(source, programs, &work, None)?;
        return Ok(Outcome::NoTool {
            variable: MAKENSIS,
            found: windows::start(&work.join("files"), source)?,
        });
    };
    let made = installer::make(source, programs, Path::new(&makensis), &work)?;
    let mut found = windows::start(&work.join("files"), source)?;
    found.extend(installer::check(&made, source, Purpose::Try)?);
    let to = out.join(installer::name(source));
    std::fs::rename(&made, &to).map_err(unwritten(&to))?;
    Ok(Outcome::Made(to, found))
}

/// A new folder in `out`.
fn folder(out: &Path, name: &str) -> Result<PathBuf, BundleError> {
    let folder = out.join(name);
    std::fs::create_dir(&folder).map_err(unwritten(&folder))?;
    Ok(folder)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::check::Fault;

    #[test]
    fn a_run_is_good_only_when_every_package_is_there_and_right() {
        let good = || Outcome::Made("a".into(), Vec::new());
        let fault = || vec![Finding::new(Fault::Missing, "a", "isn't there")];
        let faulty = || Outcome::Made("a".into(), fault());
        let failed = || Outcome::Failed(BundleError::Refused("no".into()));
        let no_tool = |found| Outcome::NoTool {
            variable: MAKENSIS,
            found,
        };
        for (outcomes, wanted) in [
            (vec![], Verdict::Bad),
            (vec![good()], Verdict::Good),
            (vec![good(), good()], Verdict::Good),
            (vec![good(), faulty()], Verdict::Bad),
            (vec![good(), failed()], Verdict::Bad),
            (vec![good(), no_tool(vec![])], Verdict::NotMeasured),
            (vec![no_tool(vec![]), faulty()], Verdict::Bad),
            (vec![no_tool(fault())], Verdict::Bad),
        ] {
            let shown = format!("{outcomes:?}");
            let outcomes: Vec<_> = outcomes.into_iter().map(|o| (Kind::Deb, o)).collect();
            assert_eq!(verdict(&outcomes), wanted, "{shown}");
        }
    }

    #[test]
    fn each_system_makes_its_packages_and_an_unknown_one_none() {
        assert_eq!(kinds("linux"), [Kind::Deb, Kind::AppImage]);
        assert_eq!(kinds("windows"), [Kind::Installer]);
        assert_eq!(kinds("macos"), [Kind::App]);
        assert_eq!(kinds("haiku"), []);
        assert!(!kinds(std::env::consts::OS).is_empty());
    }

    /// `./dev bundle tools` reads the file, and what is fetched has to be found here.
    #[test]
    fn the_tools_have_the_names_and_hashes_of_packing_tools_toml() {
        let text: toml::Table = toml::from_str(include_str!("../packing-tools.toml")).unwrap();
        let of = |variable: &str| -> Vec<(String, String)> {
            let mut tools = text["tool"].as_array().unwrap().iter();
            let tool = tools
                .find(|tool| tool["variable"].as_str() == Some(variable))
                .unwrap();
            let file = |file: &toml::Value| {
                let text = |name: &str| file[name].as_str().unwrap().to_string();
                let name = text("store").rsplit('/').next().unwrap().to_string();
                (name, text("sha256"))
            };
            tool["files"].as_array().unwrap().iter().map(file).collect()
        };
        let known: Vec<_> = appimage::files()
            .map(|(name, sum)| (name.to_string(), sum.to_string()))
            .collect();
        assert_eq!(of(APPIMAGE_TOOLS), known);
        assert_eq!(of(MAKENSIS).len(), 1);
    }
}
