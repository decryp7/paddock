//! Compares a finished package with `bundle.toml`.

use crate::icon;
use crate::linked;
use crate::macos;
use crate::manifest::SETUP;
use crate::ran;
use crate::stage::{BundleError, Content, Item, Purpose, Source, files, unread};
use crate::updates;
use paddock_codesign::{Certificate, Maker, Seal, SealError, Signer, look, made_by, verify};
use paddock_proc::{Limits, Output, command, run_bounded, self_test};
use std::collections::BTreeSet;
use std::env::consts::EXE_SUFFIX;
use std::fmt;
use std::path::Path;

/// What is wrong with a package.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fault {
    /// A file isn't there.
    Missing,
    /// A file that nobody named.
    Extra,
    /// A file holds something else.
    Changed,
    /// The icon can't be read, or its drawing doesn't fill it.
    Icon,
    /// The seal doesn't hold, or it is not the one that we make.
    Seal,
    /// A program that would find a library only on the machine that built it, or that needs a newer system.
    Linked,
    /// A program that doesn't start.
    Start,
    /// A program of another version.
    Version,
    /// A preview in the place of a release.
    Preview,
    /// An installed copy could not update itself, or a test could change how it does.
    Updates,
    /// A program for Windows that opens a console window where nobody expects one, or that has none and should.
    Console,
    /// No program knows the helper in the app, so it could never be turned on.
    Helper,
}

/// One fault, in words.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// The kind.
    pub fault: Fault,
    /// Where: a file of the package, with `/`, or its name.
    pub place: String,
    /// What is wrong there.
    pub what: String,
}

impl Finding {
    /// A finding about `place` in the package.
    pub fn new(fault: Fault, place: &str, what: impl fmt::Display) -> Finding {
        Finding {
            fault,
            place: place.to_string(),
            what: what.to_string(),
        }
    }
}

impl fmt::Display for Finding {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}: {}", self.place, self.what)
    }
}

/// What only a Mac knows about a program or an app.
pub trait Mac {
    /// Whether the seal of the app and of everything in it holds.
    ///
    /// # Errors
    /// It doesn't, or that could not be asked.
    fn verify(&self, app: &Path) -> Result<(), SealError>;
    /// What a seal says.
    ///
    /// # Errors
    /// There is none, or it could not be read.
    fn look(&self, path: &Path) -> Result<Seal, SealError>;
    /// Whether the seal carries the name `identifier` and is made with `certificate`: what macOS itself asks before it lets a new version
    /// have the rights of the old one.
    ///
    /// # Errors
    /// It isn't, or that could not be asked.
    fn made_by(
        &self,
        path: &Path,
        identifier: &str,
        certificate: &Certificate,
    ) -> Result<(), SealError>;
    /// What `otool -l` prints about a program.
    ///
    /// # Errors
    /// It can't read the program.
    fn otool(&self, path: &Path) -> Result<String, BundleError>;
}

/// Apple's own tools.
struct Apple;

impl Mac for Apple {
    fn verify(&self, app: &Path) -> Result<(), SealError> {
        verify(app)
    }

    fn look(&self, path: &Path) -> Result<Seal, SealError> {
        look(path)
    }

    fn made_by(
        &self,
        path: &Path,
        identifier: &str,
        certificate: &Certificate,
    ) -> Result<(), SealError> {
        made_by(path, identifier, certificate)
    }

    fn otool(&self, path: &Path) -> Result<String, BundleError> {
        otool(path)
    }
}

/// Compares the finished `app` with what `bundle.toml` says, on a Mac, and starts each program in it with `--self-test`. `signer` is who
/// should have sealed it; a release that nobody sealed is a fault.
///
/// # Errors
/// There is no such app, or something could not be looked at: a file can't be read, `codesign` or `otool` doesn't run or says what we
/// don't know. Then it is not known whether the app is good.
pub fn app(app: &Path, source: &Source, signer: &Signer) -> Result<Vec<Finding>, BundleError> {
    app_by(&Apple, app, source, signer)
}

/// [`app`], with the answers of `mac`.
///
/// # Errors
/// As [`app`].
pub fn app_by(
    mac: &impl Mac,
    app: &Path,
    source: &Source,
    signer: &Signer,
) -> Result<Vec<Finding>, BundleError> {
    let items = macos::items(source)?;
    let there = files(app)?;
    let mut found: Vec<Finding> = purpose_fits(source).into_iter().collect();
    // The seal of the app itself is the one file that is not an item.
    let seal = "Contents/_CodeSignature/CodeResources";
    let whole = tree(app, &items)?;
    found.extend(
        whole
            .into_iter()
            .filter(|f| f.fault != Fault::Extra || f.place != seal),
    );

    if let Some(path) = there.get(macos::ICON) {
        let bytes = std::fs::read(path).map_err(unread(path))?;
        found.extend(
            icon_problems(&bytes)
                .into_iter()
                .map(|what| Finding::new(Fault::Icon, macos::ICON, what)),
        );
    }
    if source.purpose == Purpose::Release && *signer == Signer::Nobody {
        let what = "it is sealed without our identity, and this is a release. macOS would take every new version for another app and ask the person for its rights again";
        found.push(Finding::new(Fault::Seal, "the app", what));
    }
    if let Err(why) = mac.verify(app) {
        found.push(broken("the app", why)?);
    }
    found.extend(unread_programs(&items));
    let names: BTreeSet<&str> = there.keys().map(String::as_str).collect();
    let manifest = &source.manifest;
    let mut programs = Vec::new();
    // A missing one is found above.
    for name in manifest
        .programs()
        .filter(|name| there.contains_key(&macos::program(name)))
    {
        let place = macos::program(name);
        let path = &there[&place];
        // The seal of the main program is that of the app.
        let sealed = if name == manifest.program { app } else { path };
        let identifier = macos::identifier(source, name);
        found.extend(seal_problems(mac.look(sealed), &place, &identifier)?);
        if let Signer::Identity { certificate, .. } = signer
            && let Err(why) = mac.made_by(sealed, &identifier, certificate)
        {
            found.push(broken(&place, why)?);
        }
        let folder = place.rsplit_once('/').map_or("", |(folder, _)| folder);
        let printed = mac.otool(path)?;
        let linked = linked::read(&printed)
            .map_err(|why| BundleError::Refused(format!("{place}: {why}")))?;
        let wrong = linked::problems(&linked, folder, folder, &names, manifest.macos.least_system);
        found.extend(
            wrong
                .into_iter()
                .map(|what| Finding::new(Fault::Linked, &place, what)),
        );
        programs.push((path.as_path(), place));
    }
    if let Some(helper) = &manifest.macos.helper {
        found.extend(unknown_helper(helper, &programs)?);
    }
    start_all(&mut found, source, &programs)?;
    Ok(found)
}

/// Whether one of the other `programs` was built with the number of the `helper` ([`crate::manifest::HELPER_NUMBER`]). A changed helper has
/// another number.
fn unknown_helper(
    helper: &str,
    programs: &[(&Path, String)],
) -> Result<Option<Finding>, BundleError> {
    let place = macos::program(helper);
    let read = |path: &Path| std::fs::read(path).map_err(unread(path));
    let Some((path, _)) = programs.iter().find(|(_, at)| *at == place) else {
        // A missing one is found by its name already.
        return Ok(None);
    };
    let number = macos::number(&read(path)?);
    for (path, _) in programs.iter().filter(|(_, at)| *at != place) {
        let holds = read(path)?;
        if holds
            .windows(number.len())
            .any(|part| part == number.as_bytes())
        {
            return Ok(None);
        }
    }
    let what = "no program of the app was built with its number, so it could never be turned on: it was changed after the build, or nobody reads PADDOCK_HELPER_SHA256";
    Ok(Some(Finding::new(Fault::Helper, &place, what)))
}

/// Starts the `programs` of a package, each with its place in it ([`starts`]), and adds what is wrong to `found`. What they say about the
/// update key is judged too ([`updates::problems`]): so no package can be checked without that question.
///
/// When `found` holds a wrong seal or library, none is started: macOS would end it and write the report of a crash, and Windows would open
/// a window and wait. The finding then says so, because nobody knows whether the programs start.
///
/// # Errors
/// A program can't be read.
pub fn start_all(
    found: &mut Vec<Finding>,
    source: &Source,
    programs: &[(&Path, String)],
) -> Result<(), BundleError> {
    if found
        .iter()
        .any(|f| matches!(f.fault, Fault::Seal | Fault::Linked))
    {
        let what = "none was started, because of the wrong seal or library: it is not known whether they start. Repair that first";
        found.push(Finding::new(Fault::Start, "the programs", what));
        return Ok(());
    }
    let (mut app, mut setup) = (None, None);
    // per-item: each program answers for itself.
    for (path, place) in programs {
        let name = place.rsplit('/').next().unwrap_or(place);
        let name = name.strip_suffix(EXE_SUFFIX).unwrap_or(name);
        let says = match name {
            SETUP => setup_starts(path, place),
            _ => starts(path, place)?,
        };
        match says {
            Err(finding) => found.push(finding),
            Ok(says) if name == SETUP => setup = Some((place, says)),
            Ok(says) if name == source.manifest.program => app = Some((place, says)),
            Ok(_) => {}
        }
    }
    // Without the app's own answer there is nothing to compare with, and that it is missing is found above.
    if let Some((place, says)) = &app {
        let wrong = updates::of_app(source, says);
        found.extend(wrong.map(|what| Finding::new(Fault::Updates, place, what)));
    }
    if let Some((place, says)) = &setup {
        let app = app.as_ref().map(|(_, says)| says.as_str());
        let wrong = updates::of_setup(source, app, says).into_iter();
        found.extend(wrong.map(|what| Finding::new(Fault::Updates, place, what)));
    }
    Ok(())
}

/// A release never carries the name of a preview.
pub fn purpose_fits(source: &Source) -> Option<Finding> {
    let wrong = source.purpose == Purpose::Release && source.manifest.is_preview();
    let what = "it is a preview, and this is a release";
    wrong.then(|| Finding::new(Fault::Preview, &source.manifest.name, what))
}

/// Compares the files of `package` with `items`. A program only has to be there: sealing changes it.
///
/// # Errors
/// The package isn't there or can't be read.
pub fn tree(package: &Path, items: &[Item]) -> Result<Vec<Finding>, BundleError> {
    let mut there = files(package)?;
    let mut found = Vec::new();
    for item in items {
        let Some(path) = there.remove(&item.to) else {
            found.push(Finding::new(Fault::Missing, &item.to, "it is missing"));
            continue;
        };
        if let Content::Bytes(bytes) = &item.content
            && std::fs::read(&path).map_err(unread(&path))? != *bytes
        {
            let what = "it holds something else than bundle.toml says";
            found.push(Finding::new(Fault::Changed, &item.to, what));
        }
    }
    let extra = there
        .keys()
        .map(|name| Finding::new(Fault::Extra, name, "bundle.toml doesn't name it"));
    found.extend(extra);
    Ok(found)
}

/// Starts a program from the package with `--self-test`, before it opens a window or a file: its libraries are found there, it may be
/// started, and it is made for this computer.
///
/// One that knows no self-test isn't started, because it would open its window here. Gives what the program printed, or what is wrong.
///
/// # Errors
/// The program can't be read.
pub fn starts(program: &Path, place: &str) -> Result<Result<String, Finding>, BundleError> {
    let bytes = std::fs::read(program).map_err(unread(program))?;
    let word = self_test::FLAG.trim_start_matches('-').as_bytes();
    let says = if bytes.windows(word.len()).any(|part| part == word) {
        let mut asked = command(program);
        asked.arg(self_test::FLAG);
        run_bounded(asked, Limits::hang_guarded())
            .map_err(|e| e.to_string())
            .and_then(|out| made_self_test(&out, |line| line == "ok executable"))
    } else {
        Err(format!(
            "knows no {}, so it was not started. Answer it first of all in main, with paddock_proc::self_test",
            self_test::FLAG
        ))
    };
    Ok(says.map_err(|what| Finding::new(Fault::Start, place, what)))
}

/// Starts our `paddock-setup` for its `self-test`, the same on every system. It has no window.
fn setup_starts(program: &Path, place: &str) -> Result<String, Finding> {
    let mut asked = command(program);
    asked.arg("self-test");
    run_bounded(asked, Limits::hang_guarded())
        .map_err(|e| e.to_string())
        .and_then(|out| made_self_test(&out, |line| line.starts_with("setup_version=")))
        .map_err(|what| Finding::new(Fault::Start, place, what))
}

/// What a program printed in its self-test, or what is wrong with it. One that ends well without the line that `proves` it has not made one.
pub(crate) fn made_self_test(
    out: &Output,
    proves: impl Fn(&str) -> bool,
) -> Result<String, String> {
    let text = ran::whole(out.clone()).map_err(|why| format!("failed its self-test: {why}"))?;
    if !text.lines().any(proves) {
        return Err(format!("made no self-test: {}", ran::end(out)));
    }
    Ok(text)
}

/// What is wrong with the pictures of an `.icns` file.
fn icon_problems(bytes: &[u8]) -> Vec<String> {
    match icon::icns(bytes) {
        Err(why) => vec![why],
        Ok(pictures) => pictures
            .iter()
            .flat_map(|(kind, picture)| {
                icon::problems(picture)
                    .into_iter()
                    .map(move |what| format!("{kind}: {what}"))
            })
            .collect(),
    }
}

/// What is wrong with the seal of the program at `place`, whose name should be `identifier`.
fn seal_problems(
    seal: Result<Seal, SealError>,
    place: &str,
    identifier: &str,
) -> Result<Vec<Finding>, BundleError> {
    let seal = match seal {
        Ok(seal) => seal,
        Err(why) => return Ok(vec![broken(place, why)?]),
    };
    let mut wrong = Vec::new();
    match seal.maker {
        Maker::Linker => {
            wrong.push("only the linker sealed it, and macOS calls such an app damaged".to_string())
        }
        // Our own certificate has no team either.
        Maker::Nobody | Maker::Identity { team: None } if seal.hardened => {
            wrong.push("it has the hardened runtime without Apple's identity, so it can't load the libraries of other makers".into());
        }
        Maker::Nobody | Maker::Identity { .. } => {}
    }
    if seal.identifier != identifier {
        wrong.push(format!(
            "macOS knows it as {}, not as {identifier}",
            seal.identifier
        ));
    }
    let found = wrong
        .into_iter()
        .map(|what| Finding::new(Fault::Seal, place, what));
    Ok(found.collect())
}

/// A seal that `codesign` refuses is a fault. When `codesign` didn't answer, nothing is known.
fn broken(place: &str, why: SealError) -> Result<Finding, BundleError> {
    match why {
        SealError::Refused { .. } => Ok(Finding::new(Fault::Seal, place, why)),
        SealError::NotRun(_) | SealError::NoAnswer { .. } | SealError::Unreadable(_) => {
            Err(why.into())
        }
    }
}

/// Programs and libraries that `bundle.toml` names only as files: nobody looks what they need.
fn unread_programs(items: &[Item]) -> impl Iterator<Item = Finding> {
    let is_program = |bytes: &[u8]| {
        let start = bytes.first_chunk().copied().map(u32::from_be_bytes);
        // 64 and 32 bit, and several systems in one file.
        matches!(
            start,
            Some(0xcffa_edfe | 0xcefa_edfe | 0xcafe_babe | 0xcafe_babf)
        )
    };
    let what = "it is a program or a library, and what it needs is not known. Name a program in side_programs; a library can't be packed yet";
    items.iter().filter_map(move |item| match &item.content {
        Content::Bytes(bytes) if is_program(bytes) => {
            Some(Finding::new(Fault::Linked, &item.to, what))
        }
        _ => None,
    })
}

/// What `otool -l` prints about a program.
fn otool(path: &Path) -> Result<String, BundleError> {
    let mut asked = command("/usr/bin/otool");
    asked.arg("-l").arg(path);
    run_bounded(asked, Limits::hang_guarded())
        .map_err(|e| e.to_string())
        .and_then(ran::whole)
        .map_err(|why| BundleError::Refused(format!("otool can't read {}: {why}", path.display())))
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::{Outcome, RunError};

    #[test]
    fn an_otool_that_failed_has_no_answer() {
        let after = |outcome| ran::whole(Output::fake(outcome, "cmd LC_MAIN", "words"));
        assert_eq!(after(Outcome::fake_exit(0)).unwrap(), "cmd LC_MAIN");
        for outcome in [Outcome::fake_exit(1), Outcome::TimedOut] {
            assert!(after(outcome).unwrap_err().contains("words"));
        }
    }

    #[test]
    fn a_self_test_is_only_good_when_it_was_made() {
        let after = |outcome, said| {
            made_self_test(&Output::fake(outcome, said, ""), |line| {
                line == "ok executable"
            })
        };
        let good = "try 1.2.3 self-test\nok executable\n";
        assert_eq!(after(Outcome::fake_exit(0), good).as_deref(), Ok(good));
        assert!(after(Outcome::fake_exit(0), "").is_err());
        assert!(after(Outcome::fake_exit(0), "not ok executable").is_err());
        assert!(after(Outcome::fake_exit(1), good).is_err());
        assert!(after(Outcome::TimedOut, good).is_err());
    }

    #[test]
    fn a_seal_is_only_broken_when_codesign_said_so() {
        let refused = SealError::Refused {
            path: "Try.app".into(),
            said: "a sealed resource is missing or invalid".into(),
        };
        assert_eq!(broken("the app", refused).unwrap().fault, Fault::Seal);
        let away = RunError::NotFound("codesign".into());
        let silent = SealError::NoAnswer {
            path: "Try.app".into(),
            why: "TimedOut".into(),
        };
        for unknown in [
            SealError::NotRun(away),
            silent,
            SealError::Unreadable("flags"),
        ] {
            assert!(broken("the app", unknown).is_err());
        }
    }
}
