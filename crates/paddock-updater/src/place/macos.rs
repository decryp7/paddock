//! The app folder of macOS. The new app is taken apart beside the old one, and then the two change places in one step.

use super::stage::{
    Disk, Ours, RealDisk, Stage, Step, Tell, announced, into_the_log, not_ready, refused,
};
use crate::UpdateError;
use crate::packaging::Packaging;
use crate::refusal::Refusal;
use crate::rules::{App, Inside, Update, decide};
use crate::updater::{Installer, Package};
use paddock_archive::{ArchiveError, NoControl, Options, extract};
use plist::Dictionary;
use std::io::{self, ErrorKind};
use std::path::{Path, PathBuf};

/// The app in which `program` lies: `Dyno.app` for `Dyno.app/Contents/MacOS/dyno`.
pub fn app_of(program: &Path) -> Option<PathBuf> {
    let programs = program
        .parent()
        .filter(|at| at.ends_with("Contents/MacOS"))?;
    programs.parent()?.parent().map(Path::to_path_buf)
}

const WAY: Packaging = Packaging::App;

/// Installs updates in the place of an app folder.
#[derive(Debug)]
pub struct InApp {
    app: PathBuf,
    ours: Ours,
}

impl InApp {
    /// For the app at `app`.
    pub fn new(app: PathBuf, ours: Ours) -> InApp {
        InApp { app, ours }
    }

    /// Installs `package` with the steps of `disk`, and tells of each step.
    ///
    /// # Errors
    /// The old app is still there, unchanged.
    pub fn place(
        &self,
        package: &Package<'_>,
        disk: &dyn Disk,
        tell: Tell,
    ) -> Result<(), UpdateError> {
        let announced = announced(WAY, package)?;
        // The new app is about as large as the old one.
        let not_ready =
            |why: io::Error| not_ready(WAY, &self.app, &[package.file, &self.app], &why);
        let stage = Stage::beside(&self.app).map_err(not_ready)?;
        // From here on only this copy counts.
        let copy = stage.at("update.app.tar.gz");
        disk.copy(package.file, &copy).map_err(not_ready)?;
        tell(Step::Copied);
        let signed = self.ours.check(WAY, &copy, package.signature, &announced)?;
        tell(Step::Checked);
        let opened = stage.at("opened");
        extract(&copy, &opened, &Options::default(), &NoControl).map_err(|why| match why {
            ArchiveError::Io { source, .. } => not_ready(source),
            why => refused(WAY, Refusal::Broken, why),
        })?;
        let new = only_app(&opened)?;
        paddock_codesign::verify(&new)
            .map_err(|why| refused(WAY, Refusal::Broken, format!("its seal: {why}")))?;
        let (old, inside) = (
            about(&self.app, Refusal::InstallDir)?,
            about(&new, Refusal::Broken)?,
        );
        let installed = semver::Version::parse(&old.version)
            .map_err(|why| refused(WAY, Refusal::InstallDir, format!("its version: {why}")))?;
        tell(Step::Opened);
        // The installed app is asked again here, and not the running program: somebody may have put a newer one there in the meantime.
        let app = App {
            product: &self.ours.product,
            packaging: WAY,
            known_as: &old.known_as,
            installed,
        };
        let update = Update {
            signed: &signed,
            announced: &announced,
            inside: Some(&inside),
        };
        decide(&app, &update).map_err(|why| refused(WAY, why.clone().into(), why))?;
        // Before the change: after a power cut a file that was never flushed could be empty in its new place.
        disk.keep(&new).map_err(not_ready)?;
        disk.exchange(&new, &self.app)
            .map_err(|why| match why.kind() {
                ErrorKind::Unsupported => refused(WAY, Refusal::CantExchange, self.app.display()),
                _ => not_ready(why),
            })?;
        tell(Step::Placed);
        // The old app goes only when the disk has the new name.
        if let Err(why) = disk.keep_names(self.app.parent().unwrap_or(&self.app)) {
            log::warn!(
                "the old app stays beside the new one for a day: the disk did not confirm the change ({why})"
            );
            stage.leave();
        }
        Ok(())
    }
}

impl Installer for InApp {
    fn install(&self, package: &Package<'_>, _relaunch: bool) -> Result<(), UpdateError> {
        self.place(package, &RealDisk, &mut into_the_log())
    }
}

/// The one app folder in `opened`.
fn only_app(opened: &Path) -> Result<PathBuf, UpdateError> {
    let unread = |why: io::Error| refused(WAY, Refusal::Io, why);
    let mut there = std::fs::read_dir(opened).map_err(unread)?;
    let one = there.next().transpose().map_err(unread)?;
    match (one, there.next()) {
        (Some(one), None) if one.path().extension().is_some_and(|e| e == "app") => Ok(one.path()),
        _ => Err(refused(
            WAY,
            Refusal::Broken,
            "it has to hold one app and nothing beside it",
        )),
    }
}

/// What an app says about itself. `unread`: what it means when it can't be read.
fn about(app: &Path, unread: Refusal) -> Result<Inside, UpdateError> {
    let info = app.join("Contents/Info.plist");
    let refused = |why: String| refused(WAY, unread, format!("its Info.plist: {why}"));
    let read: Dictionary = plist::from_file(&info).map_err(|e| refused(e.to_string()))?;
    let text = |key: &str| {
        let text = read.get(key).and_then(plist::Value::as_string);
        text.map(str::to_string)
            .ok_or_else(|| refused(format!("{key} is missing")))
    };
    Ok(Inside {
        known_as: text("CFBundleIdentifier")?,
        version: text("CFBundleShortVersionString")?,
    })
}
