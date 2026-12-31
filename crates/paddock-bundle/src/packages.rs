//! Makes every package that a system makes of an app, and compares each with `bundle.toml`.

use crate::check::{self, Finding};
use crate::stage::{BundleError, Purpose, Source, unwritten, write};
use crate::{appimage, deb, installer, mac_packages, macos, windows};
use paddock_codesign::Signer;
use std::ffi::OsString;
use std::fmt;
use std::path::{Path, PathBuf};

/// What a package is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// The app's folder for macOS, with the image for a first install and the package for an update.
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
    /// It was made. With nothing wrong it is given out: it has its name in the output folder. Else it stays in the folder where it was made.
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

/// What a person reads about one package.
pub fn said(kind: Kind, purpose: Purpose, outcome: &Outcome) -> Vec<String> {
    let (mut lines, found): (_, &[Finding]) = match outcome {
        Outcome::Made(package, found) if found.is_empty() => {
            let package = package.display().to_string();
            let unsigned = match purpose {
                Purpose::Release => "not signed yet: the release signs it in a job of its own",
                Purpose::Try => "to try, not to give to others: it can't update itself",
            };
            (vec![package, unsigned.into()], &[])
        }
        Outcome::Made(package, found) => {
            (vec![format!("not given out: {}", package.display())], found)
        }
        Outcome::Failed(why) => (vec![format!("not made: {why}")], &[]),
        Outcome::NoTool { variable, found } => {
            let next = "Next: `./dev bundle tools <folder>` fetches it.";
            let line = format!("NOT MEASURED: {variable} names no tool that makes it. {next}");
            (vec![line], found)
        }
    };
    lines.extend(found.iter().map(|finding| format!("fault: {finding}")));
    let named = lines.iter().map(|line| format!("{kind}: {line}"));
    named.collect()
}

/// Makes the package `kind` of the built `programs` and compares it. Only one with nothing wrong gets its name in `out`, at the very end:
/// whatever is stopped or refused before lies in a folder of its own there. `variable` gives the variables that name the tools
/// (`packing-tools.toml`).
pub fn make(
    kind: Kind,
    source: &Source,
    programs: &Path,
    out: &Path,
    variable: &dyn Fn(&str) -> Option<OsString>,
) -> Outcome {
    let made = match kind {
        Kind::App => app(source, programs, &out.join("app"), variable),
        Kind::Installer => {
            let work = out.join("installer");
            windows_installer(source, programs, &work, variable(MAKENSIS))
        }
        Kind::Deb => debian(source, programs, &out.join("deb")),
        Kind::AppImage => {
            let work = out.join("appimage");
            app_image(source, programs, &work, variable(APPIMAGE_TOOLS))
        }
    };
    let made = made.and_then(|made| match made {
        Outcome::Made(package, found) if found.is_empty() => {
            let mut files = match kind {
                Kind::AppImage => appimage::beside(&package),
                Kind::App => mac_packages::beside(&package, source).into(),
                Kind::Installer | Kind::Deb => Vec::new(),
            };
            files.push(package);
            give_out(&files, out)
        }
        other => Ok(other),
    });
    made.unwrap_or_else(Outcome::Failed)
}

/// Gives the finished `files` their names in `out`. The package is the last one: when it is there, everything that goes with it is too.
fn give_out(files: &[PathBuf], out: &Path) -> Result<Outcome, BundleError> {
    let mut last = PathBuf::new();
    for file in files {
        last = out.join(file.file_name().unwrap_or_default());
        std::fs::rename(file, &last).map_err(unwritten(&last))?;
    }
    Ok(Outcome::Made(last, Vec::new()))
}

const MAKENSIS: &str = "PADDOCK_MAKENSIS";
const APPIMAGE_TOOLS: &str = "PADDOCK_APPIMAGE_TOOLS";

// Each of these makes its package in `work`, a folder that isn't there yet, and gives it no other place.

/// The certificate that a release for macOS is sealed with, and the keychain that it lies in. `tools/mac-ci-signing.sh unlock` names both.
const CERTIFICATE: &str = "PADDOCK_SEAL_CERTIFICATE";
const KEYCHAIN: &str = "PADDOCK_SEAL_KEYCHAIN";

/// Who seals. A package to try is sealed without an identity, also where there is one, so it opens no keychain.
pub(crate) fn signer(
    purpose: Purpose,
    variable: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Signer, BundleError> {
    if purpose == Purpose::Try {
        return Ok(Signer::Nobody);
    }
    let refused = |why: String| {
        let next = "`tools/mac-ci-signing.sh unlock` names the two";
        BundleError::Refused(format!(
            "A release needs our seal, and {why}. Next: {next}."
        ))
    };
    let given = |name: &str| {
        let value = variable(name).filter(|value| !value.is_empty());
        value.ok_or_else(|| refused(format!("{name} is not set")))
    };
    let certificate = given(CERTIFICATE)?;
    let certificate = certificate.to_string_lossy().parse();
    Ok(Signer::Identity {
        certificate: certificate.map_err(|why| refused(format!("{CERTIFICATE} {why}")))?,
        keychain: given(KEYCHAIN)?.into(),
    })
}

fn app(
    source: &Source,
    programs: &Path,
    work: &Path,
    variable: &dyn Fn(&str) -> Option<OsString>,
) -> Result<Outcome, BundleError> {
    new(work)?;
    let app = work.join(macos::folder(source));
    write(&macos::items(source)?, programs, &app)?;
    let signer = signer(source.purpose, variable)?;
    macos::seal(&app, source, &signer)?;
    let mut found = check::app(&app, source, &signer)?;
    // An app with a fault is packed for nobody.
    if found.is_empty() {
        found = mac_packages::make(&app, source, work)?;
    }
    Ok(Outcome::Made(app, found))
}

fn debian(source: &Source, programs: &Path, work: &Path) -> Result<Outcome, BundleError> {
    new(work)?;
    write(&deb::items(source)?, programs, &work.join("packed"))?;
    let package = deb::pack(&work.join("packed"), source, work)?;
    let found = deb::check(&package, source, &work.join("unpacked"))?;
    Ok(Outcome::Made(package, found))
}

fn app_image(
    source: &Source,
    programs: &Path,
    work: &Path,
    tools: Option<OsString>,
) -> Result<Outcome, BundleError> {
    new(work)?;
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
    let image = appimage::pack(&packed, source, &tools, work)?;
    let found = appimage::check(&image, source, &work.join("unpacked"))?;
    Ok(Outcome::Made(image, found))
}

fn windows_installer(
    source: &Source,
    programs: &Path,
    work: &Path,
    makensis: Option<OsString>,
) -> Result<Outcome, BundleError> {
    new(work)?;
    let Some(makensis) = makensis else {
        installer::prepare(source, programs, work, None)?;
        return Ok(Outcome::NoTool {
            variable: MAKENSIS,
            found: windows::start(&work.join("files"), source)?,
        });
    };
    let made = installer::make(source, programs, Path::new(&makensis), work)?;
    let mut found = windows::start(&work.join("files"), source)?;
    found.extend(installer::check(&made, source)?);
    Ok(Outcome::Made(made, found))
}

/// Fails when it is there: nothing of an earlier run may be taken for one of this.
fn new(folder: &Path) -> Result<(), BundleError> {
    std::fs::create_dir(folder).map_err(unwritten(folder))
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

    /// The sources go first. Without them nobody may take the AppImage for a finished one.
    #[test]
    fn a_package_gets_its_name_after_everything_that_goes_with_it() {
        let dir = tempfile::tempdir().unwrap();
        let (work, out) = (dir.path().join("work"), dir.path().join("out"));
        let files = ["sources", "package"].map(|name| work.join(name));
        for folder in [
            &work,
            &out,
            &out.join("sources"),
            &out.join("sources/taken"),
        ] {
            std::fs::create_dir(folder).unwrap();
        }
        for file in &files {
            std::fs::write(file, "whole").unwrap();
        }
        // What has the name of the sources can't be replaced, so this ends between the two.
        assert!(give_out(&files, &out).is_err());
        assert!(!out.join("package").try_exists().unwrap());
        std::fs::remove_dir_all(out.join("sources")).unwrap();
        let Outcome::Made(package, _) = give_out(&files, &out).unwrap() else {
            panic!("it was made");
        };
        assert_eq!(package, out.join("package"));
        assert!(package.metadata().is_ok() && out.join("sources").metadata().unwrap().is_file());
    }

    #[test]
    fn a_person_reads_that_a_package_is_unsigned_or_was_not_given_out() {
        let fault = || vec![Finding::new(Fault::Missing, "x", "isn't there")];
        let good = said(
            Kind::Deb,
            Purpose::Try,
            &Outcome::Made("out/a.deb".into(), vec![]),
        );
        let unsigned = ".deb: to try, not to give to others: it can't update itself";
        assert_eq!(good, [".deb: out/a.deb", unsigned]);
        let faulty = said(
            Kind::Deb,
            Purpose::Release,
            &Outcome::Made("out/deb/a.deb".into(), fault()),
        );
        assert_eq!(faulty[0], ".deb: not given out: out/deb/a.deb");
        assert!(faulty.len() == 2 && faulty[1].starts_with(".deb: fault: "));
        let failed = said(
            Kind::App,
            Purpose::Release,
            &Outcome::Failed(BundleError::Refused("no".into())),
        );
        assert_eq!(failed, ["app: not made: no"]);
        let no_tool = Outcome::NoTool {
            variable: MAKENSIS,
            found: fault(),
        };
        let no_tool = said(Kind::Installer, Purpose::Release, &no_tool);
        assert!(no_tool[0].starts_with("installer: NOT MEASURED: PADDOCK_MAKENSIS "));
        assert!(no_tool[1].starts_with("installer: fault: "));
    }

    /// Without this a release would go out with the seal that every build has, and the person would grant Full Disk Access again after each update.
    #[test]
    fn a_release_is_sealed_with_an_identity_or_not_at_all() {
        let (sum, keychain) = (
            "0123456789ABCDEF0123456789abcdef01234567",
            "/k/ci.keychain-db",
        );
        let with = |sum: Option<&str>, keychain: Option<&str>| {
            let [sum, keychain] = [sum, keychain].map(|value| value.map(OsString::from));
            move |name: &str| match name {
                CERTIFICATE => sum.clone(),
                KEYCHAIN => keychain.clone(),
                _ => None,
            }
        };
        let whole = with(Some(sum), Some(keychain));
        let wanted = Signer::Identity {
            certificate: sum.parse().unwrap(),
            keychain: keychain.into(),
        };
        assert_eq!(signer(Purpose::Release, &whole).unwrap(), wanted);
        assert_eq!(signer(Purpose::Try, &whole).unwrap(), Signer::Nobody);
        for (lacks, says) in [
            (with(None, Some(keychain)), CERTIFICATE),
            (with(Some(""), Some(keychain)), CERTIFICATE),
            (with(Some("-"), Some(keychain)), CERTIFICATE),
            (with(Some(sum), None), KEYCHAIN),
        ] {
            let why = signer(Purpose::Release, &lacks).unwrap_err().to_string();
            assert!(
                why.contains(says) && why.contains("mac-ci-signing.sh"),
                "{why}"
            );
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
        let tools = text["tool"].as_array().unwrap().iter();
        let mut named =
            tools.filter_map(|tool| Some((tool["names"].as_str()?, tool.get("names_sha256")?)));
        let (names, sum) = named.next().unwrap();
        assert!(names.ends_with(&format!("/Bin/{}", installer::MAKENSIS.name)));
        assert_eq!(sum.as_str(), Some(installer::MAKENSIS.sha256));
    }
}
