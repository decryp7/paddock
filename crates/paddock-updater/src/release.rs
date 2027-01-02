//! What a release publishes, seen from the side that makes it: which files, which notes, and `latest.json`, which every installed copy reads.
//! It stands beside the readers ([`crate::manifest`], [`crate::signature`]), so that both sides use the same names and the same checks.
//!
//! Nothing here signs or uploads. [`check`] looks at a finished folder before anybody can download from it.

use crate::manifest;
use crate::notes;
use crate::packaging::Packaging;
use crate::signature::{UpdateKey, VerifyError, verify};
use semver::Version;
use std::collections::BTreeSet;
use std::path::Path;

/// The packages that an installed copy updates itself from, each with its name in `latest.json`.
pub const UPDATES: [(&str, Packaging); 4] = [
    ("darwin-aarch64-app", Packaging::App),
    ("linux-x86_64-appimage", Packaging::AppImage),
    ("linux-x86_64-deb", Packaging::Deb),
    ("windows-x86_64-nsis", Packaging::Setup),
];

/// The end of a signature's file name. It stands beside the file that it is for.
pub const SIGNATURE: &str = ".sig";

/// The image for a first install on a Mac. An installed copy never reads it.
pub fn image_name(name: &str, version: &Version) -> String {
    format!("{name}_{version}_aarch64.dmg")
}

/// Whether installed copies are told about this version. One to try, such as 1.2.0-rc.1, has a page of its own and nothing else.
pub fn is_for_everybody(version: &Version) -> bool {
    version.pre.is_empty()
}

/// The page of the release `version`, on which a person reads what is new in it, and fetches it by hand. `list` is the address where the app
/// `app` looks for updates, such as `https://a.test/we/ours/releases/download/paddock-dyno-latest/latest.json`: the release's own page is beside
/// it, in the same repository, under the tag `<app>-v<version>` that `app-release.yml` publishes.
///
/// # Errors
/// `list` is no address of a release, or `version` is no version, so the page isn't known.
pub fn page(list: &str, app: &str, version: &str) -> Result<String, String> {
    let version = Version::parse(version).map_err(|e| format!("{version:?} is no version: {e}"))?;
    let (repository, _) = list
        .split_once("/releases/download/")
        .ok_or_else(|| format!("{list:?} is no address of a release"))?;
    let tag = in_address(&format!("{app}-v{version}"));
    Ok(format!("{repository}/releases/tag/{tag}"))
}

/// A checked package.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Package {
    /// Which one.
    pub kind: Packaging,
    /// Its length in bytes.
    pub size: u64,
    /// The text of its signature.
    pub signature: String,
}

/// The part of `CHANGELOG.md` about `version`, as it was written, without its heading. It is what the release's page and the app's page about
/// updates show. The running version's own stand only on its release's page ([`page`]).
///
/// # Errors
/// There is no such part, it has no date or no entry.
pub fn notes<'a>(changelog: &'a str, version: &Version) -> Result<&'a str, String> {
    let next = format!(
        "Give it a heading such as \"## [{version}] - 2027-01-31\" and at least one entry."
    );
    let read = notes::release_for(changelog, &version.to_string())
        .ok_or_else(|| format!("CHANGELOG.md has no part about {version}. {next}"))?;
    if read.date.is_none() {
        return Err(format!(
            "The part about {version} in CHANGELOG.md has no date. {next}"
        ));
    }
    if read.groups.is_empty() {
        return Err(format!(
            "The part about {version} in CHANGELOG.md has no entry below a heading such as \"### Added\". {next}"
        ));
    }
    // The same heading as the reader above found, and the text up to the next one.
    let mut part: Option<(usize, usize)> = None;
    let mut at = 0;
    for line in changelog.split_inclusive('\n') {
        let end = at + line.len();
        if let Some(heading) = line.strip_prefix("## ") {
            if let Some((from, to)) = part {
                return Ok(changelog[from..to].trim());
            }
            let ours =
                notes::heading(heading).is_some_and(|(found, _)| found == version.to_string());
            part = ours.then_some((end, end));
        } else if let Some((_, to)) = &mut part {
            *to = end;
        }
        at = end;
    }
    part.map(|(from, to)| changelog[from..to].trim())
        .ok_or_else(|| format!("CHANGELOG.md has no part about {version}. {next}"))
}

/// Checks the finished `folder` of the release `version` of the app `name`: every package and every file of `beside` is there, each is signed with
/// `key` under its own name and this version, and nothing else lies there. Gives the packages for [`latest`].
///
/// # Errors
/// Everything that is wrong, each with the name of the file.
pub fn check(
    folder: &Path,
    name: &str,
    version: &Version,
    beside: &[&str],
    key: &UpdateKey,
) -> Result<Vec<Package>, Vec<String>> {
    let mut there = files(folder).map_err(|why| vec![why])?;
    let mut wrong = Vec::new();
    let mut signed = |file: &str, there: &mut BTreeSet<String>| {
        if !there.remove(file) {
            wrong.push(format!("{file}: it is missing"));
            return None;
        }
        if !there.remove(&format!("{file}{SIGNATURE}")) {
            wrong.push(format!("{file}: its signature is missing"));
            return None;
        }
        match one(folder, file, version, key) {
            Ok(signed) => Some(signed),
            Err(why) => {
                wrong.push(format!("{file}: {why}"));
                None
            }
        }
    };
    let mut packages = Vec::new();
    for (_, kind) in UPDATES {
        if let Some((size, signature)) = signed(&kind.file_name(name, version), &mut there) {
            packages.push(Package {
                kind,
                size,
                signature,
            });
        }
    }
    signed(&image_name(name, version), &mut there);
    for file in beside {
        signed(file, &mut there);
    }
    wrong.extend(
        there
            .iter()
            .map(|file| format!("{file}: it doesn't belong to the release")),
    );
    if wrong.is_empty() {
        Ok(packages)
    } else {
        Err(wrong)
    }
}

/// The names of everything in `folder`.
fn files(folder: &Path) -> Result<BTreeSet<String>, String> {
    let unread = |why: String| format!("{}: it can't be read: {why}", folder.display());
    let mut names = BTreeSet::new();
    for entry in std::fs::read_dir(folder).map_err(|e| unread(e.to_string()))? {
        let entry = entry.map_err(|e| unread(e.to_string()))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // `file_type` doesn't follow a link.
        if !entry
            .file_type()
            .map_err(|e| unread(e.to_string()))?
            .is_file()
        {
            return Err(format!("{name}: it is no file"));
        }
        names.insert(name);
    }
    Ok(names)
}

/// The size and the signature of one file, once both are checked.
fn one(
    folder: &Path,
    file: &str,
    version: &Version,
    key: &UpdateKey,
) -> Result<(u64, String), String> {
    let unread = |e: std::io::Error| format!("it can't be read: {e}");
    let signature = std::fs::read_to_string(folder.join(format!("{file}{SIGNATURE}")))
        .map_err(|e| format!("its signature can't be read: {e}"))?;
    let package = std::fs::File::open(folder.join(file)).map_err(unread)?;
    let size = package.metadata().map_err(unread)?.len();
    let signed = verify(key, package, &signature, None).map_err(|why| match why {
        VerifyError::Invalid(why) => why.to_string(),
        VerifyError::OtherProduct(why) | VerifyError::Io(why) => why,
        VerifyError::Cancelled => "the check was stopped".into(),
    })?;
    if signed.file() != file {
        return Err(format!("it was signed under the name {}", signed.file()));
    }
    if signed.version() != version {
        return Err(format!("it was signed as version {}", signed.version()));
    }
    Ok((size, signature.trim().to_string()))
}

/// The text of `latest.json`. `address` is where the packages lie, without a stroke at its end, and `date` is in the form of RFC 3339.
///
/// # Errors
/// The updater's own reader ([`manifest::parse`]) would refuse the text, or doesn't find each package in it.
pub fn latest(
    name: &str,
    version: &Version,
    notes: &str,
    date: &str,
    address: &str,
    packages: &[Package],
) -> Result<String, String> {
    let mut platforms = serde_json::Map::new();
    for (key, kind) in UPDATES {
        let package = packages
            .iter()
            .find(|package| package.kind == kind)
            .ok_or_else(|| format!("{} is missing", kind.file_name(name, version)))?;
        let file = in_address(&kind.file_name(name, version));
        let entry = serde_json::json!({
            "url": format!("{address}/{file}"),
            "signature": package.signature,
            "size": package.size,
        });
        platforms.insert(key.into(), entry);
    }
    let list = serde_json::json!({
        "version": version.to_string(),
        "notes": notes,
        "pub_date": date,
        "platforms": platforms,
    });
    let text = format!("{list:#}\n");
    let read = manifest::parse(&text)?;
    if read.version != *version || read.platforms.len() != UPDATES.len() {
        return Err("the updater reads something else in it than was written".into());
    }
    Ok(text)
}

/// `file` as it stands in an address: every byte but letters, digits and `-._~` as `%` and two digits.
fn in_address(file: &str) -> String {
    file.bytes()
        .map(|b| match b {
            b'-' | b'.' | b'_' | b'~' => char::from(b).to_string(),
            b if b.is_ascii_alphanumeric() => char::from(b).to_string(),
            b => format!("%{b:02X}"),
        })
        .collect()
}
