//! The folder that the installer for Windows puts into Program Files.

use crate::check::{Fault, Finding, starts, tree};
use crate::exe;
use crate::manifest::{inside, wrong};
use crate::stage::{BundleError, Content, Item, Source, files, unread};
use paddock_updater::packaging::{NOTE, Packaging};
use serde::Deserialize;
use std::path::Path;

/// Our own program that does what an installer can't do safely (ADR 0053).
pub const SETUP: &str = "paddock-setup";

/// What only Windows needs.
#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Windows {
    /// The `.ico` file of the installer.
    pub icon: String,
}

impl Windows {
    pub(crate) fn checked(&self, programs: &[&str]) -> Result<(), String> {
        inside("windows.icon", &self.icon)?;
        // They lie in one folder, and Windows takes `A` and `a` for one letter.
        for taken in [SETUP, "uninstall"] {
            if programs.iter().any(|name| name.eq_ignore_ascii_case(taken)) {
                return Err(wrong(
                    "program",
                    taken,
                    "the installer has a program of this name",
                ));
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
    for file in &source.manifest.files {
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

/// Compares the finished `folder` with what `bundle.toml` says, on any system. Nothing is started.
///
/// # Errors
/// There is no such folder, or a file in it can't be read. Then it is not known whether the package is good.
pub fn folder(folder: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let mut found = tree(folder, &items(source)?)?;
    let there = files(folder)?;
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
        // `paddock-setup` asks the main program for the installed version. Its own is that of the tool.
        if *place == program(&source.manifest.program) {
            found.extend(version(&exe, place, source));
        }
    }
    Ok(found)
}

/// Starts the app's programs in `folder` with `--self-test`, on Windows. A missing one is found by [`folder`], and `paddock-setup` has a
/// self-test of its own.
///
/// # Errors
/// There is no such folder, or a program in it can't be read.
pub fn start(folder: &Path, source: &Source) -> Result<Vec<Finding>, BundleError> {
    let there = files(folder)?;
    let programs = source.manifest.programs().map(program);
    // per-item: each program answers for itself.
    let found = programs.filter_map(|place| starts(there.get(&place)?, &place).transpose());
    found.collect()
}

/// Whether a program says the app's version.
fn version(exe: &exe::Exe, place: &str, source: &Source) -> Option<Finding> {
    let expected = source.version.to_string();
    let what = match exe.version.get("ProductVersion") {
        Some(says) if *says == expected => return None,
        Some(says) => format!("says it is version {says}, and this package is {expected}"),
        None => format!("doesn't say its version, and this package is {expected}"),
    };
    Some(Finding::new(Fault::Version, place, what))
}
