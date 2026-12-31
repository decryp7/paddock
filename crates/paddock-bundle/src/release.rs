//! The last look at a finished release, before anybody can download from it, and the two texts that go with it. The same names as in the
//! packages come from the same places here, so a release with something else in it is refused.

use crate::appimage;
use crate::stage::{BundleError, Source, unread, unwritten};
use paddock_updater::UpdateKey;
use paddock_updater::release::{check, latest, notes};
use std::path::Path;

/// What [`finish`] writes: the text of the release's page.
pub const NOTES: &str = "notes.md";
/// And what every installed copy reads.
pub const LATEST: &str = "latest.json";

/// Where the app's name goes in a text that all apps share.
pub const APP_NAME: &str = "{{AppName}}";

/// What only the caller knows about a release.
#[derive(Debug, Clone, Copy)]
pub struct About<'a> {
    /// Where its packages will lie.
    pub address: &'a str,
    /// When it was made, in the form of RFC 3339.
    pub date: &'a str,
    /// How a person opens the app the first time, with [`APP_NAME`] where its name goes. It stands below the notes on the release's page.
    pub first_launch: &'a str,
}

/// Checks the signed packages of the release `source` in `folder` with the public `key`, and writes [`NOTES`] and [`LATEST`] into `out`. The notes
/// are the version's part of `changelog`.
///
/// # Errors
/// Everything that is wrong, each line with the name of the file.
pub fn finish(
    source: &Source,
    changelog: &Path,
    folder: &Path,
    key: &str,
    about: About<'_>,
    out: &Path,
) -> Result<(), BundleError> {
    let refused = BundleError::Refused;
    let (name, version) = (source.package_name(), &source.version);
    let key = UpdateKey::parse(key).map_err(refused)?;
    let text = std::fs::read_to_string(changelog).map_err(unread(changelog))?;
    let notes = notes(&text, version).map_err(refused)?;
    let beside: Vec<_> = appimage::sources().collect();
    let packages =
        check(folder, &name, version, &beside, &key).map_err(|wrong| refused(wrong.join("\n")))?;
    let first_launch = about.first_launch.trim().replace(APP_NAME, &name);
    if first_launch.is_empty() || first_launch.contains("{{") {
        return Err(refused(
            "the text about the first launch is empty or has a gap that nobody filled".into(),
        ));
    }
    let latest =
        latest(&name, version, notes, about.date, about.address, &packages).map_err(refused)?;
    for (file, text) in [
        (NOTES, format!("{notes}\n\n{first_launch}\n")),
        (LATEST, latest),
    ] {
        let file = out.join(file);
        std::fs::write(&file, text).map_err(unwritten(&file))?;
    }
    Ok(())
}
