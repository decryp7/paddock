//! Compares a finished package with `bundle.toml`.

use crate::icon;
use crate::linked;
use crate::macos;
use crate::manifest::Manifest;
use crate::stage::{BundleError, Content, Item, Source, files, unread};
use paddock_codesign::{Maker, SealError, look, verify};
use paddock_proc::{Limits, Outcome, command, run_bounded, self_test};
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

/// Compares the finished `app` with what `bundle.toml` says, on a Mac. The main program is not started: it would open its window.
///
/// # Errors
/// There is no such app, or something could not be looked at: a file can't be read, `codesign` or `otool` doesn't run or says what we
/// don't know. Then it is not known whether the app is good.
pub fn app(app: &Path, source: &Source, purpose: Purpose) -> Result<Vec<Finding>, BundleError> {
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
    if let Err(why) = verify(app) {
        found.push(broken("the app", why)?);
    }
    found.extend(unread_programs(&items));
    let names: BTreeSet<&str> = there.keys().map(String::as_str).collect();
    let manifest = &source.manifest;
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
            sealed,
            &place,
            &macos::identifier(source, name),
        )?);
        let folder = place.rsplit_once('/').map_or("", |(folder, _)| folder);
        let printed = otool(path)?;
        let linked = linked::read(&printed)
            .map_err(|why| BundleError::Refused(format!("{place}: {why}")))?;
        let wrong = linked::problems(&linked, folder, folder, &names, manifest.macos.least_system);
        found.extend(
            wrong
                .into_iter()
                .map(|what| Finding::new(Fault::Linked, &place, what)),
        );
        // The main program would open its window.
        if name != manifest.program {
            found.extend(starts(path, &place));
        }
    }
    Ok(found)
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

/// Starts a side program from the package with `--self-test`, which it has to end well: all its libraries are found there.
pub fn starts(program: &Path, place: &str) -> Option<Finding> {
    let mut asked = command(program);
    asked.arg(self_test::FLAG);
    let what = match run_bounded(asked, Limits::hang_guarded()) {
        Err(e) => e.to_string(),
        Ok(out) => match out.outcome {
            Outcome::Exited(status) if status.success() => return None,
            ended => {
                let said = [out.stdout().last_words(), out.stderr().last_words()].concat();
                format!("its self-test ended with {ended:?}: {}", said.trim())
            }
        },
    };
    Some(Finding::new(Fault::Start, place, what))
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

/// What is wrong with the seal at `path`.
fn seal_problems(path: &Path, place: &str, identifier: &str) -> Result<Vec<Finding>, BundleError> {
    let seal = match look(path) {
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
        SealError::NotRun(_) | SealError::Unreadable(_) => Err(why.into()),
    }
}

/// Programs and libraries that `bundle.toml` names only as files: nobody looks what they need.
fn unread_programs(items: &[Item]) -> impl Iterator<Item = Finding> {
    let is_program = |bytes: &[u8]| {
        let start = bytes.first_chunk().copied().map(u32::from_be_bytes);
        // 64 and 32 bit, and several systems in one file.
        matches!(start, Some(0xcffa_edfe | 0xcefa_edfe | 0xcafe_babe))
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
    let refused =
        |why: String| BundleError::Refused(format!("otool can't read {}: {why}", path.display()));
    let mut asked = command("/usr/bin/otool");
    asked.arg("-l").arg(path);
    let out = run_bounded(asked, Limits::hang_guarded()).map_err(|e| refused(e.to_string()))?;
    match out.outcome {
        Outcome::Exited(status) if status.success() => {
            out.stdout().text().map_err(|cut| refused(cut.into()))
        }
        _ => Err(refused(out.stderr().last_words())),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use paddock_proc::RunError;

    #[test]
    fn a_seal_is_only_broken_when_codesign_said_so() {
        let refused = SealError::Refused {
            path: "Try.app".into(),
            said: "a sealed resource is missing or invalid".into(),
        };
        assert_eq!(broken("the app", refused).unwrap().fault, Fault::Seal);
        let away = RunError::NotFound("codesign".into());
        for unknown in [SealError::NotRun(away), SealError::Unreadable("flags")] {
            assert!(broken("the app", unknown).is_err());
        }
    }
}
