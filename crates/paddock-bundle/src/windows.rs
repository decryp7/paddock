//! The folder that the installer for Windows puts into Program Files.

use crate::check::{Fault, Finding, start_all, tree};
use crate::exe;
use crate::icon::{IcoPicture, Picture, ico, problems};
use crate::manifest::{SETUP, inside, is_plain, wrong};
use crate::stage::{BundleError, Content, Item, Purpose, Source, files, unread, unwritten};
use paddock_setup::versioncheck::{VersionCheck, compare};
use paddock_setup::versionres::{VersionInfo, resource, version_res};
use paddock_updater::packaging::{NOTE, Packaging};
use semver::Version;
use serde::Deserialize;
use std::ffi::OsString;
use std::path::{Path, PathBuf};

/// NSIS puts parts of itself into every installer, and they have licences of their own. The text lies beside the app, under this name.
const LICENCES: &str = include_str!("../licences/nsis.txt");
const LICENCES_NAME: &str = "nsis.txt";

/// What only Windows needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Windows {
    /// The `.ico` file of the installer.
    pub icon: String,
    /// The side programs that a person or a service starts in a console. Every other program opens none, however it is started.
    #[serde(default)]
    pub console: Vec<String>,
    /// The program that does what needs an administrator, for an app that has one.
    pub helper: Option<Helper>,
    /// The program that runs as a service from the app's folder, for an app that has one.
    pub service: Option<Service>,
}

/// A side program that Windows runs as a service, from the app's own folder. The installer makes the service when the app is installed for
/// the first time, and an update stops it, replaces the files and starts it again.
///
/// The installer starts the program as an administrator, with one word, and 0 means that it is done:
/// - `install`, once, at the first installation: makes the service and starts it. How it starts, and when Windows starts it again after a crash,
///   is the program's to say (`paddock-service`); the installer knows no numbers.
/// - `stop`, before the files are replaced: ends when the service has ended, or doesn't run. Any other code ends the install, and no file
///   was replaced.
/// - `start`, after the files of an update, when the service starts with Windows. One that somebody switched off, or starts by hand, stays as
///   it is, and one that somebody removed isn't made again.
/// - `uninstall`, before the files go: removes the service and what the program keeps outside the app's folder, also when there is nothing.
///
/// After an `install` or `start` that failed the app is installed and its service doesn't run. The installer says so and sends the person
/// to the app, so the app has to offer the repair.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Service {
    /// The program, one of `side_programs`.
    pub program: String,
    /// The name of the service.
    pub name: String,
}

/// A side program that does what needs an administrator. It runs as a service, from a protected copy that it makes of itself in a folder of
/// its own, so an update of the app's folder doesn't touch it. The app switches it on when the user asks for it, never the installer.
///
/// The installer starts the copy in the app's folder in two cases. After an install, while the service is there, with `refresh`: it puts this
/// version in the place of an older one and starts it again. Before the app goes, with `uninstall`, whether the service is there or not,
/// because an uninstall before this one may have stopped half way: it removes the service, the protected copy and the helper's data.
/// `refresh` ends with 0 when this version or a newer one is in place. `uninstall` ends with 0 when the service and the protected copy are
/// gone, also when there was nothing to remove, and prints what is left of the data.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Helper {
    /// The program, one of `side_programs`.
    pub program: String,
    /// The name of its service.
    pub service: String,
}

impl Windows {
    pub(crate) fn checked(&self, programs: &[&str]) -> Result<(), String> {
        inside("windows.icon", &self.icon)?;
        // They lie in one folder, and Windows takes `A` and `a` for one letter.
        let taken = "uninstall";
        if programs.iter().any(|name| name.eq_ignore_ascii_case(taken)) {
            let how = "the installer has a program of this name";
            return Err(wrong("program", taken, how));
        }
        // The first one is the app itself.
        let beside = |name: &String| programs.iter().skip(1).any(|side| side == name);
        let how = "name one of side_programs";
        if let Some(name) = self.console.iter().find(|name| !beside(name)) {
            return Err(wrong("windows.console", name, how));
        }
        let (helper, service) = (self.helper.as_ref(), self.service.as_ref());
        let helper = helper.map(|h| (["program", "service"], &h.program, &h.service, "helper"));
        let service = service.map(|s| (["program", "name"], &s.program, &s.name, "service"));
        for ([field, named], program, name, part) in
            [helper, service.filter(|_| false)].into_iter().flatten()
        {
            if !beside(program) {
                return Err(wrong(&format!("windows.{part}.{field}"), program, how));
            }
            if !is_plain(name) {
                let how = "use letters, digits, - and _";
                return Err(wrong(&format!("windows.{part}.{named}"), name, how));
            }
        }
        if let (Some(helper), Some(service)) = (&self.helper, &self.service) {
            if helper.program == service.program {
                let how = "it is the helper already";
                return Err(wrong("windows.service.program", &service.program, how));
            }
            // Windows takes `A` and `a` for one letter here too.
            if helper.service.eq_ignore_ascii_case(&service.name) {
                let how = "the helper's service has this name";
                return Err(wrong("windows.service.name", &service.name, how));
            }
        }
        Ok(())
    }
}

/// Every file of the folder. `uninstall.exe` isn't one: the installer writes it on the user's PC.
///
/// # Errors
/// `bundle.toml` has no part for Windows, or a file that it names is missing.
pub fn items(source: &Source) -> Result<Vec<Item>, BundleError> {
    part(source)?;
    let programs = source.manifest.programs().chain([SETUP]);
    let mut items: Vec<Item> = programs
        .map(|name| Item {
            to: program(name),
            content: Content::Program(name.into()),
        })
        .collect();
    items.push(Item {
        to: NOTE.into(),
        content: Content::Bytes(Packaging::Setup.note().into()),
    });
    items.push(Item {
        to: LICENCES_NAME.into(),
        content: Content::Bytes(LICENCES.into()),
    });
    for file in &source.manifest.files {
        // An install ends only the programs that lie beside the app's own.
        if file.to.contains('/') && file.to.to_ascii_lowercase().ends_with(".exe") {
            let why = "a program can't lie in a subfolder, because an update would not end it. Put it beside the app";
            return Err(BundleError::Refused(wrong("files.to", &file.to, why)));
        }
        items.push(Item {
            to: file.to.clone(),
            content: Content::Bytes(source.read(&file.from)?),
        });
    }
    Ok(items)
}

pub(crate) fn part(source: &Source) -> Result<&Windows, BundleError> {
    let without = || {
        BundleError::Refused(
            "bundle.toml has no [windows], so there is no package for Windows. Add it.".into(),
        )
    };
    source.manifest.windows.as_ref().ok_or_else(without)
}

/// Where a program lies.
pub fn program(name: &str) -> String {
    format!("{name}.exe")
}

/// Compares the finished folder `package` with what `bundle.toml` says, on any system. Nothing is started.
///
/// # Errors
/// There is no such folder, or a file in it can't be read. Then it is not known whether the package is good.
pub fn folder(package: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let mut found = tree(package, &items(source)?)?;
    let part = part(source)?;
    found.extend(icon_problems(source)?);
    let there = files(package)?;
    let names = there.keys().map(String::as_str);
    for (place, path) in &there {
        let bytes = std::fs::read(path).map_err(unread(path))?;
        let is_program =
            place.ends_with(".exe") || place.ends_with(".dll") || bytes.starts_with(b"MZ");
        if !is_program {
            continue;
        }
        let exe =
            exe::read(&bytes).map_err(|why| BundleError::Refused(format!("{place}: {why}")))?;
        let linked = exe::missing(&exe, names.clone());
        found.extend(
            linked
                .into_iter()
                .map(|what| Finding::new(Fault::Linked, place, what)),
        );
        if place.ends_with(".exe") {
            let expected = part.console.iter().any(|name| *place == program(name));
            found.extend(
                console(exe.console, expected)
                    .map(|what| Finding::new(Fault::Console, place, what)),
            );
        }
        // The installer starts it from a temporary folder, as an administrator.
        if *place == program(SETUP) && !exe.only_system_libraries {
            let what = "would take its libraries from beside it. Build it with /DEPENDENTLOADFLAG:0x800, as its build.rs does";
            found.push(Finding::new(Fault::Linked, place, what));
        }
        // People read both in its properties. Its version is that of the tool.
        if *place == program(SETUP) {
            let name = &source.manifest.name;
            if exe.version.get("ProductName") != Some(name) {
                let what = format!(
                    "doesn't say that it belongs to {name}. Its build.rs writes that; look for its warning above"
                );
                found.push(Finding::new(Fault::Version, place, what));
            }
            found.extend(version(&exe, place, &setup_version()?));
        }
        // `paddock-setup` asks the main program for the installed version.
        if *place == program(&source.manifest.program) {
            found.extend(version(&exe, place, &source.version));
            if !exe.icon {
                let what = "has no icon. Give it the app's resource in its build.rs: paddock_bundle::windows::build";
                found.push(Finding::new(Fault::Icon, place, what));
            }
        }
    }
    Ok(found)
}

/// Compares the finished `folder` ([`folder`]) and then starts every program in it for its self-test, on Windows.
///
/// # Errors
/// There is no such folder, or a file in it can't be read.
pub fn start(package: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let mut found = folder(package, source)?;
    let there = files(package)?;
    let manifest = &source.manifest;
    let places = manifest.programs().chain([SETUP]).map(program);
    // A missing one is found above.
    let programs: Vec<_> = places
        .filter_map(|place| Some((there.get(&place)?.as_path(), place)))
        .collect();
    start_all(&mut found, source, &programs)?;
    Ok(found)
}

/// What is wrong when a program `opens` a console window or not, and `bundle.toml` says whether that is `expected`.
fn console(opens: Option<bool>, expected: bool) -> Option<&'static str> {
    match opens {
        Some(opens) if opens == expected => None,
        Some(true) => Some(
            "opens a console window at each start. Build it with `windows_subsystem = \"windows\"`, or name it in windows.console of bundle.toml",
        ),
        Some(false) => Some(
            "is named in windows.console of bundle.toml and has no console, so a person would see nothing of what it says",
        ),
        None => Some(
            "doesn't say whether it has windows or a console, so nobody knows what its start shows",
        ),
    }
}

/// The version of `paddock-setup` in this tree.
fn setup_version() -> Result<Version, BundleError> {
    let text = paddock_setup::PROGRAM_VERSION;
    Version::parse(text).map_err(|e| BundleError::Refused(format!("{SETUP} {text}: {e}")))
}

/// What is wrong with the version that a program says: in its text, which people see, and in its numbers, which `paddock-setup` reads.
pub(crate) fn version(exe: &exe::Exe, place: &str, expected: &Version) -> Vec<Finding> {
    let mut wrong = Vec::new();
    match exe.version.get("ProductVersion") {
        Some(says) if *says == expected.to_string() => {}
        Some(says) => wrong.push(format!("says it is version {says}, not {expected}")),
        None => wrong.push(format!("doesn't say its version, which is {expected}")),
    }
    match compare(exe.numbers.as_ref(), expected) {
        VersionCheck::Match => {}
        VersionCheck::Mismatch { found, .. } => {
            wrong.push(format!(
                "has the numbers of version {found}, not {expected}"
            ));
        }
        VersionCheck::Unreadable => {
            wrong.push("has no numbers for its version, so an update can't compare it".into());
        }
    }
    let finding = |what| Finding::new(Fault::Version, place, what);
    wrong.into_iter().map(finding).collect()
}

/// What is wrong with the pictures of the app's icon.
fn icon_problems(source: &Source) -> Result<Vec<Finding>, BundleError> {
    let place = &part(source)?.icon;
    let bytes = source.read(place)?;
    let finding = |what| Finding::new(Fault::Icon, place, what);
    let pictures = match ico(&bytes) {
        Ok(pictures) => pictures,
        Err(why) => return Ok(vec![finding(why)]),
    };
    let wrong = pictures.iter().flat_map(|picture| {
        let size = picture.head[0];
        let wrong = match Picture::png(picture.data) {
            Ok(picture) => problems(&picture),
            Err(why) => vec![why],
        };
        wrong
            .into_iter()
            .map(move |what| format!("the picture of {size} points: {what}"))
    });
    Ok(wrong.map(finding).collect())
}

/// Gives a program its version and its icon, in its `build.rs`:
///
/// ```text
/// fn main() -> Result<(), Box<dyn std::error::Error>> {
///     Ok(paddock_bundle::windows::build("bundle.toml")?)
/// }
/// ```
///
/// `paddock-setup` reads the version there, and Windows shows the icon. The manifest of the program comes from GPUI. For other systems this
/// does nothing.
///
/// # Errors
/// `bundle.toml` or the icon is wrong, or cargo didn't start this.
pub fn build(bundle: &str) -> Result<(), BundleError> {
    for line in build_lines(Path::new(bundle), |name| std::env::var_os(name))? {
        println!("cargo:{line}");
    }
    Ok(())
}

/// [`build`] with the environment that cargo gives a build script: what it has to say to cargo.
///
/// # Errors
/// As [`build`].
pub fn build_lines(
    bundle: &Path,
    env: impl Fn(&str) -> Option<OsString>,
) -> Result<Vec<String>, BundleError> {
    let asked = |name: &str| {
        let value = env(name).and_then(|value| value.into_string().ok());
        value.ok_or_else(|| {
            BundleError::Refused(format!(
                "Cargo has set no {name}. Only a build.rs can call this."
            ))
        })
    };
    let mut lines = vec![format!("rerun-if-changed={}", bundle.display())];
    if asked("CARGO_CFG_TARGET_OS")? != "windows" {
        return Ok(lines);
    }
    let version = asked("CARGO_PKG_VERSION")?;
    let version = version
        .parse()
        .map_err(|e| BundleError::Refused(format!("{version} is no version: {e}")))?;
    // The version and the icon are the same for both.
    let source = Source::open(bundle, version, Purpose::Release)?;
    let icon = source.folder.join(&part(&source)?.icon);
    lines.push(format!("rerun-if-changed={}", icon.display()));
    let made = PathBuf::from(asked("OUT_DIR")?).join("app.res");
    std::fs::write(&made, app_resource(&source)?).map_err(unwritten(&made))?;
    lines.push(format!("rustc-link-arg-bins={}", made.display()));
    Ok(lines)
}

/// The version and the icon of the main program, as the linker takes them.
fn app_resource(source: &Source) -> Result<Vec<u8>, BundleError> {
    let manifest = &source.manifest;
    let place = &part(source)?.icon;
    let bytes = source.read(place)?;
    let pictures = ico(&bytes).map_err(|why| BundleError::Refused(format!("{place}: {why}")))?;
    let mut made = version_res(&VersionInfo {
        description: manifest.name.clone(),
        product: manifest.name.clone(),
        version: source.version.to_string(),
        company: manifest.publisher.clone(),
        internal_name: manifest.program.clone(),
        original_filename: program(&manifest.program),
        copyright: manifest.publisher.clone(),
    });
    // The list of the pictures has the form of the `.ico` file, with the number of each picture instead of its place. GPUI looks for the
    // list by the number 1.
    let mut list = [&[0, 0, 1, 0], &(pictures.len() as u16).to_le_bytes()[..]].concat();
    for (number, IcoPicture { head, data }) in (1u16..).zip(&pictures) {
        made.extend(resource(3, number, 0x1010, data.to_vec()));
        list.extend(head);
        list.extend(number.to_le_bytes());
    }
    made.extend(resource(14, 1, 0x1030, list));
    Ok(made)
}
