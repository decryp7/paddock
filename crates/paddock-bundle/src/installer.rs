//! The installer for Windows: NSIS's `makensis` makes it from our template `nsis/installer.nsi`, from the steps that keep an install safe
//! (`paddock_setup::INSTALLER_INCLUDE`), and from `app.nsh`, which is written here and says what the app is.

use crate::check::{Fault, Finding, purpose_fits};
use crate::exe;
use crate::manifest::SETUP;
use crate::pinned::Pinned;
use crate::ran;
use crate::stage::{BundleError, Source, files, unread, unwritten, write};
use crate::windows::{self, program};
use paddock_proc::{Limits, command, run_bounded};
use paddock_setup::INSTALLER_INCLUDE;
use paddock_setup::appfiles::{self, AppFiles};
use paddock_updater::packaging::Packaging;
use std::collections::BTreeSet;
use std::fmt::Write as _;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The compiler of NSIS 3.13, `Bin\makensis.exe` in its archive. The program of this name above `Bin` only starts it, so its hash would say
/// nothing about the compiler. The files that it reads from its own folder (`Stubs`, `Plugins`) were compared once, with the whole archive,
/// when it was fetched: whoever changes one of them later isn't found.
pub(crate) const MAKENSIS: Pinned = Pinned {
    name: "makensis.exe",
    sha256: "65343c225ec88393cc4453b0963caf63f763f42f48cb55736d51893ff2e29d4a",
};
const TEMPLATE: &str = include_str!("../nsis/installer.nsi");
/// The text in the version resource that says which version of the include an installer was made with. A test installer has none.
const INCLUDE: &str = "PaddockInclude";

/// For an installer that only a test runs: into a folder and a part of the user's registry of its own, without an administrator. It is
/// never accepted as finished ([`check`]).
#[derive(Debug, Clone)]
pub struct Harness {
    /// The part of the registry below `HKEY_CURRENT_USER`.
    pub key: String,
    /// What the stand-in of `paddock-setup` calls its version.
    pub setup_version: String,
    /// A piece of our template that is taken out. With it a test shows that it sees when a guard is missing.
    pub without: Option<String>,
}

/// Makes the installer in `work`, a new folder, and says where it is.
///
/// `programs` has the app's built programs and its `paddock-setup.exe`; `makensis` is NSIS's compiler, in its own folder; any
/// other file than the one that we use is refused and not started.
///
/// # Errors
/// What is missing, or what `makensis` said. The folder is then left behind half made and has to go.
pub fn make(
    source: &Source,
    programs: &Path,
    makensis: &Path,
    work: &Path,
) -> Result<PathBuf, BundleError> {
    make_with(source, programs, makensis, work, None)
}

/// [`make`], or with a [`Harness`] an installer for a test.
///
/// # Errors
/// As [`make`].
pub fn make_with(
    source: &Source,
    programs: &Path,
    makensis: &Path,
    work: &Path,
    harness: Option<&Harness>,
) -> Result<PathBuf, BundleError> {
    prepare(source, programs, work, harness)?;
    MAKENSIS.compare(makensis)?;
    written(asked(makensis, work), work.join(name(source)))
}

/// Runs `makensis` and says that `made` is really there afterwards.
fn written(asked: Command, made: PathBuf) -> Result<PathBuf, BundleError> {
    let out = run_bounded(asked, Limits::hang_guarded())
        .map_err(|e| BundleError::Refused(e.to_string()))?;
    ran::done(out)
        .map_err(|why| BundleError::Refused(format!("makensis made no installer: {why}")))?;
    // Reading how long it is fails when it isn't there.
    std::fs::metadata(&made).map_err(unread(&made))?;
    Ok(made)
}

fn asked(makensis: &Path, work: &Path) -> Command {
    let mut asked = command(makensis);
    // `-WX`: a warning is an error, for example a variable that nobody sets.
    asked
        .args(["-NOCONFIG", "-INPUTCHARSET", "UTF8", "-V2", "-WX"])
        .arg("installer.nsi")
        // It would take the parts of every installer from the folder that this names, not from its own (NSIS 3.13, build.cpp:410).
        .env_remove("NSISDIR")
        .current_dir(work);
    asked
}

/// Puts everything into `work` that `makensis` reads: the app's files, the template and what it says about this app.
///
/// # Errors
/// What is missing.
pub fn prepare(
    source: &Source,
    programs: &Path,
    work: &Path,
    harness: Option<&Harness>,
) -> Result<(), BundleError> {
    let part = windows::part(source)?;
    let folder = work.join("files");
    write(&windows::items(source)?, programs, &folder)?;
    let setup = folder.join(program(SETUP));
    let setup_version = match harness {
        Some(harness) => harness.setup_version.clone(),
        None => version_of(&setup)?,
    };
    let (mut texts, list) = definitions(source, &folder, &setup_version)?;
    if let Some(harness) = harness {
        define(&mut texts, "PADDOCK_TEST_HARNESS", "1");
        define(&mut texts, "PADDOCK_TEST_KEY", &harness.key);
    }
    let template = match harness.and_then(|harness| harness.without.as_deref()) {
        Some(piece) => without(TEMPLATE, piece)?,
        None => TEMPLATE.into(),
    };
    for (name, bytes) in [
        ("installer.nsi", template.as_bytes()),
        ("paddock-per-machine.nsh", INSTALLER_INCLUDE.as_bytes()),
        // Without its first three bytes NSIS takes a file for one in the letters of the machine.
        ("app.nsh", &[b"\xef\xbb\xbf", texts.as_bytes()].concat()),
        ("app.ico", &source.read(&part.icon)?),
        (appfiles::LIST, list.text().as_bytes()),
    ] {
        let path = work.join(name);
        std::fs::write(&path, bytes).map_err(unwritten(&path))?;
    }
    // The include wants it beside itself.
    let beside = work.join(program(SETUP));
    std::fs::copy(&setup, &beside).map_err(unwritten(&beside))?;
    Ok(())
}

/// `template` without `piece`, which has to stand there exactly once: otherwise the test would look at another installer than it says.
fn without(template: &str, piece: &str) -> Result<String, BundleError> {
    match template.matches(piece).count() {
        1 => Ok(template.replacen(piece, "", 1)),
        count => Err(BundleError::Refused(format!(
            "the template has this piece {count} times, not once: {piece}"
        ))),
    }
}

/// The installer's file name.
pub fn name(source: &Source) -> String {
    Packaging::Setup.file_name(&source.package_name(), &source.version)
}

/// Compares a finished installer with what `bundle.toml` says, on any system. What is in it was compared before it was packed
/// ([`windows::folder`]).
///
/// # Errors
/// It can't be read. Then it is not known whether it is good.
pub fn check(installer: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let bytes = std::fs::read(installer).map_err(unread(installer))?;
    let exe = exe::read(&bytes)
        .map_err(|why| BundleError::Refused(format!("{}: {why}", installer.display())))?;
    let called = installer.file_name().unwrap_or_default().to_string_lossy();
    let mut wrong = Vec::new();
    if called != name(source) {
        wrong.push(format!("it has to be called {}", name(source)));
    }
    let include = define_in(INSTALLER_INCLUDE, "PADDOCK_INCLUDE_VERSION").unwrap_or_default();
    for (text, expected) in [
        ("ProductName", source.manifest.name.as_str()),
        (INCLUDE, include),
    ] {
        match exe.version.get(text) {
            Some(says) if says == expected => {}
            Some(says) => wrong.push(format!("its {text} is {says}, not {expected}")),
            None if text == INCLUDE => wrong.push(format!(
                "it has no {INCLUDE}: it is an installer for a test, or not one of ours"
            )),
            None => wrong.push(format!("it doesn't say its {text}")),
        }
    }
    let finding = |what| Finding::new(Fault::Version, &called, what);
    let mut found: Vec<_> = wrong.into_iter().map(finding).collect();
    found.extend(windows::version(&exe, &called, &source.version));
    found.extend(purpose_fits(source));
    Ok(found)
}

/// The value of `!define <name> "<value>"` in an NSIS text.
fn define_in<'a>(text: &'a str, name: &str) -> Option<&'a str> {
    let line = |line: &'a str| line.trim().strip_prefix("!define ")?.strip_prefix(name);
    let value = text.lines().find_map(line)?;
    value.trim().strip_prefix('"')?.strip_suffix('"')
}

/// The version of a built program, as `paddock-setup` reads it.
fn version_of(path: &Path) -> Result<String, BundleError> {
    let refused = |why: &str| BundleError::Refused(format!("{}: {why}", path.display()));
    let bytes = std::fs::read(path).map_err(unread(path))?;
    let exe = exe::read(&bytes).map_err(|why| refused(&why))?;
    let version = exe
        .numbers
        .ok_or_else(|| refused("it has no numbers for its version"));
    version.map(|version| version.to_string())
}

/// `text` between quotes in an NSIS script.
fn quoted(text: &str) -> String {
    let text = text.replace('$', "$$").replace('"', "$\\\"");
    format!("\"{text}\"")
}

fn define(into: &mut String, name: &str, value: &str) {
    line(into, format_args!("!define {name} {}", quoted(value)));
}

fn line(into: &mut String, line: std::fmt::Arguments<'_>) {
    // conformance: dropped-error — writing into a `String` can't fail
    into.write_fmt(line).unwrap_or_default();
    into.push('\n');
}

/// What `app.nsh` holds: the app's names, its files in `folder`, its file types and links.
fn definitions(
    source: &Source,
    folder: &Path,
    setup: &str,
) -> Result<(String, AppFiles), BundleError> {
    let manifest = &source.manifest;
    let version = &source.version;
    let numbers = format!("{}.{}.{}.0", version.major, version.minor, version.patch);
    let there = files(folder)?;
    let mut size = 0;
    for path in there.values() {
        size += std::fs::metadata(path).map_err(unread(path))?.len();
    }
    // A helper that runs from the app's folder is about to install or to remove itself. Ended half way, it would leave half a service.
    // And Windows would start an ended service again while its files are replaced: it is asked to stop.
    let part = windows::part(source)?;
    let (helper, service) = (part.helper.as_ref(), part.service.as_ref());
    let asked = [helper.map(|h| &h.program), service.map(|s| &s.program)];
    let ends = |name: &&str| !asked.iter().flatten().any(|asked| asked == name);
    let images: Vec<_> = manifest.programs().filter(ends).map(program).collect();
    let mut text = String::new();
    for (key, value) in [
        // The include asks for the names of our own template by this one.
        ("PADDOCK_BUNDLER", "1"),
        ("PRODUCTNAME", &manifest.name),
        ("MAINBINARYNAME", &manifest.program),
        ("BUNDLEID", &manifest.id),
        ("PUBLISHER", &manifest.publisher),
        ("SUMMARY", manifest.summary.trim_end_matches('.')),
        ("VERSION", &version.to_string()),
        ("VERSION_NUMBERS", &numbers),
        ("SIZE_KIB", &size.div_ceil(1024).to_string()),
        ("PACKAGE_FILE", &name(source)),
        ("PADDOCK_STOP_IMAGES", &images.join(",")),
        ("PADDOCK_SETUP_VERSION", setup),
        ("APP_LIST", appfiles::LIST),
    ] {
        define(&mut text, key, value);
    }
    if let Some(helper) = helper {
        define(&mut text, "HELPER", &program(&helper.program));
        define(&mut text, "HELPER_SERVICE", &helper.service);
    }
    if let Some(service) = service {
        define(&mut text, "SERVICE_PROGRAM", &program(&service.program));
        define(&mut text, "SERVICE_NAME", &service.name);
    }

    // The include installs `paddock-setup.exe` itself.
    let setup = program(SETUP);
    let files: Vec<&String> = there.keys().filter(|name| **name != setup).collect();
    let mut folders = BTreeSet::new();
    let list: String = files.iter().map(|file| format!("{file}\n")).collect();
    let list = AppFiles::parse(&list).map_err(BundleError::Refused)?;
    text.push_str("!macro APP_FILES\n");
    for file in &files {
        // NSIS on Windows finds nothing behind a forward slash.
        let to = file.replace('/', "\\");
        let above = to.rsplit_once('\\').map_or("", |(above, _)| above);
        let above = format!("$INSTDIR\\{}", inner(above));
        let name = to.rsplit('\\').next().unwrap_or(&to);
        line(
            &mut text,
            format_args!(
                "  !insertmacro PUT \"{}\" \"{}\" \"files\\{}\"",
                above.trim_end_matches('\\'),
                inner(name),
                inner(&to)
            ),
        );
        let above = to.match_indices('\\').map(|(at, _)| to[..at].to_string());
        folders.extend(above);
    }
    text.push_str("!macroend\n!macro APP_FILES_GONE\n");
    for file in &files {
        let to = inner(&file.replace('/', "\\"));
        line(
            &mut text,
            format_args!("  !insertmacro TAKE \"$INSTDIR\\{to}\""),
        );
    }
    // A folder stands before what is in it, so backwards. One with a file of the user stays.
    for folder in folders.iter().rev() {
        line(
            &mut text,
            format_args!("  RMDir \"$INSTDIR\\{}\"", inner(folder)),
        );
    }
    text.push_str("!macroend\n");
    let types = manifest.file_types.iter();
    let types: Vec<_> = types
        .flat_map(|kind| kind.extensions.iter().map(|e| (e, &kind.name)))
        .collect();
    text.push_str("!macro APP_ENTRIES\n");
    for (extension, name) in &types {
        line(
            &mut text,
            format_args!("  !insertmacro FILE_TYPE {extension} {}", quoted(name)),
        );
    }
    for link in &manifest.links {
        line(&mut text, format_args!("  !insertmacro LINK {link}"));
    }
    text.push_str("!macroend\n!macro APP_ENTRIES_GONE\n");
    for (extension, _) in &types {
        line(
            &mut text,
            format_args!("  !insertmacro FILE_TYPE_GONE {extension}"),
        );
    }
    for link in &manifest.links {
        line(&mut text, format_args!("  !insertmacro LINK_GONE {link}"));
    }
    text.push_str("!macroend\n");
    Ok((text, list))
}

/// `text` for the middle of a quoted one.
fn inner(text: &str) -> String {
    let quoted = quoted(text);
    quoted[1..quoted.len() - 1].to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_piece_is_taken_out_only_when_it_stands_there_once() {
        assert_eq!(
            without("one\ntwo\nthree\n", "two\n").unwrap(),
            "one\nthree\n"
        );
        for (template, count) in [("one\n", 0), ("two\ntwo\n", 2)] {
            let why = without(template, "two\n").unwrap_err().to_string();
            assert!(why.contains(&format!("{count} times, not once")), "{why}");
        }
    }

    #[test]
    fn an_installer_that_was_not_made_is_told() {
        // It ends well and writes nothing.
        let mut asked = command(std::env::current_exe().unwrap());
        asked.arg("--list");
        let made = Path::new("no folder").join("setup.exe");
        let why = written(asked, made).unwrap_err().to_string();
        assert!(
            why.contains("setup.exe") && why.contains("could not be read"),
            "{why}"
        );
    }

    #[test]
    fn nsis_takes_its_parts_from_its_own_folder() {
        let asked = asked(Path::new("makensis"), Path::new("work"));
        assert!(
            asked
                .get_envs()
                .any(|set| set == ("NSISDIR".as_ref(), None))
        );
    }
}
