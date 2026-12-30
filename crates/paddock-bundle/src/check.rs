//! Compares a finished package with `bundle.toml`.

use crate::icon;
use crate::linked;
use crate::macos;
use crate::manifest::Manifest;
use crate::stage::{BundleError, Content, Item, Source, files, unread};
use paddock_codesign::{Maker, Seal, SealError, look, verify};
use paddock_proc::{Limits, Outcome, Output, command, run_bounded, self_test};
use std::collections::BTreeSet;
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
    /// A try build in the place of a release.
    Preview,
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

/// What a package is made for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Purpose {
    /// Everybody gets it.
    Release,
    /// To try it from the folder where it was built.
    Try,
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

    fn otool(&self, path: &Path) -> Result<String, BundleError> {
        otool(path)
    }
}

/// Compares the finished `app` with what `bundle.toml` says, on a Mac, and starts each program in it with `--self-test`.
///
/// # Errors
/// There is no such app, or something could not be looked at: a file can't be read, `codesign` or `otool` doesn't run or says what we
/// don't know. Then it is not known whether the app is good.
pub fn app(app: &Path, source: &Source, purpose: Purpose) -> Result<Vec<Finding>, BundleError> {
    app_by(&Apple, app, source, purpose)
}

/// [`app`], with the answers of `mac`.
///
/// # Errors
/// As [`app`].
pub fn app_by(
    mac: &impl Mac,
    app: &Path,
    source: &Source,
    purpose: Purpose,
) -> Result<Vec<Finding>, BundleError> {
    let items = macos::items(source)?;
    let there = files(app)?;
    let mut found: Vec<Finding> = purpose_fits(&source.manifest, purpose)
        .into_iter()
        .collect();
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
        found.extend(seal_problems(
            mac.look(sealed),
            &place,
            &macos::identifier(source, name),
        )?);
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
    start_all(&mut found, &programs)?;
    Ok(found)
}

/// Starts the `programs` of a package, each with its place in it ([`starts`]), and adds what is wrong to `found`.
///
/// When `found` holds a wrong seal or library, none is started: macOS would end it and write the report of a crash, and Windows would open
/// a window and wait. The finding then says so, because nobody knows whether the programs start.
///
/// # Errors
/// A program can't be read.
pub fn start_all(
    found: &mut Vec<Finding>,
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
    // per-item: each program answers for itself.
    for (path, place) in programs {
        found.extend(starts(path, place)?);
    }
    Ok(())
}

/// A release never carries the name of a try build.
pub fn purpose_fits(manifest: &Manifest, purpose: Purpose) -> Option<Finding> {
    let wrong = purpose == Purpose::Release && manifest.is_preview();
    let what = "it is a try build, and this is a release";
    wrong.then(|| Finding::new(Fault::Preview, &manifest.name, what))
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
/// One that knows no self-test isn't started, because it would open its window here.
///
/// # Errors
/// The program can't be read.
pub fn starts(program: &Path, place: &str) -> Result<Option<Finding>, BundleError> {
    let bytes = std::fs::read(program).map_err(unread(program))?;
    let word = self_test::FLAG.trim_start_matches('-').as_bytes();
    let what = if bytes.windows(word.len()).any(|part| part == word) {
        let mut asked = command(program);
        asked.arg(self_test::FLAG);
        match run_bounded(asked, Limits::hang_guarded()) {
            Err(e) => Some(e.to_string()),
            Ok(out) => failed_self_test(&out),
        }
    } else {
        Some(format!(
            "knows no {}, so it was not started. Answer it first of all in main, with paddock_proc::self_test",
            self_test::FLAG
        ))
    };
    Ok(what.map(|what| Finding::new(Fault::Start, place, what)))
}

/// What is wrong with a self-test. A program that ends well without a word has not made one.
pub(crate) fn failed_self_test(out: &Output) -> Option<String> {
    let said = [out.stdout().last_words(), out.stderr().last_words()].concat();
    let ended = &out.outcome;
    let text = match (ended, out.stdout().text()) {
        (Outcome::Exited(status), Ok(text)) if status.success() => text,
        (Outcome::Exited(status), Err(cut)) if status.success() => return Some(cut.into()),
        _ => {
            return Some(format!(
                "its self-test ended with {ended:?}: {}",
                said.trim()
            ));
        }
    };
    let made = text.lines().any(|line| line == "ok executable");
    (!made).then(|| format!("made no self-test, and said: {}", said.trim()))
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
        Maker::Nobody if seal.hardened => {
            wrong.push("it has the hardened runtime without an identity, so it can't load the libraries of other makers".into());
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
        .and_then(|out| answer(&out))
        .map_err(|why| BundleError::Refused(format!("otool can't read {}: {why}", path.display())))
}

/// The whole answer of a program that ended well.
fn answer(out: &Output) -> Result<String, String> {
    match out.outcome {
        Outcome::Exited(status) if status.success() => out.stdout().text().map_err(String::from),
        ended => Err(format!("{ended:?} {}", out.stderr().last_words().trim())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::RunError;

    #[test]
    fn an_otool_that_failed_has_no_answer() {
        let after = |outcome| answer(&Output::fake(outcome, "cmd LC_MAIN", "words"));
        assert_eq!(after(Outcome::fake_exit(0)).unwrap(), "cmd LC_MAIN");
        for outcome in [Outcome::fake_exit(1), Outcome::TimedOut] {
            assert!(after(outcome).unwrap_err().contains("words"));
        }
    }

    #[test]
    fn a_self_test_is_only_good_when_it_was_made() {
        let after = |outcome, said| failed_self_test(&Output::fake(outcome, said, ""));
        let good = "try 1.2.3 self-test\nok executable\n";
        assert_eq!(after(Outcome::fake_exit(0), good), None);
        assert!(after(Outcome::fake_exit(0), "").is_some());
        assert!(after(Outcome::fake_exit(0), "not ok executable").is_some());
        assert!(after(Outcome::fake_exit(1), good).is_some());
        assert!(after(Outcome::TimedOut, good).is_some());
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
