//! The app folder of macOS. The new app is taken apart beside the old one, and then the two change places in one step.

use super::stage::{Ours, Stage, Step, Tell, announced, failed, into_the_log, no_place};
use crate::packaging::Packaging;
use crate::rules::{App, Inside, Installed, Update, decide};
use crate::updater::{Installer, Package};
use crate::{UpdateError, UpdateError::InstallFailed};
use paddock_archive::{NoControl, Options, extract};
use paddock_env::exchange::exchange;
use plist::Dictionary;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};

/// The app in which `program` lies: `Dyno.app` for `Dyno.app/Contents/MacOS/dyno`.
pub fn app_of(program: &Path) -> Option<PathBuf> {
    let programs = program
        .parent()
        .filter(|at| at.ends_with("Contents/MacOS"))?;
    programs.parent()?.parent().map(Path::to_path_buf)
}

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

    /// Installs `package`, and tells of each step.
    ///
    /// # Errors
    /// The old app is still there, unchanged.
    pub fn place(&self, package: &Package<'_>, tell: Tell) -> Result<(), UpdateError> {
        let announced = announced(package)?;
        let stage = Stage::beside(&self.app).map_err(no_place(&self.app))?;
        // From here on only this copy counts.
        let copy = stage.at("update.app.tar.gz");
        std::fs::copy(package.file, &copy).map_err(failed("the update could not be copied"))?;
        tell(Step::Copied);
        let signed = self.ours.check(&copy, package.signature, &announced)?;
        tell(Step::Checked);
        let opened = stage.at("opened");
        extract(&copy, &opened, &Options::default(), &NoControl)
            .map_err(failed("the update could not be taken apart"))?;
        let new = only_app(&opened)?;
        paddock_codesign::verify(&new).map_err(failed("the seal of the new app doesn't hold"))?;
        let (old, inside) = (about(&self.app)?, about(&new)?);
        let installed = semver::Version::parse(&old.version)
            .map_err(failed("the version of the installed app can't be read"))?;
        tell(Step::Opened);
        // The installed app is asked again here, and not the running program: somebody may have put a newer one there in the meantime.
        let app = App {
            product: &self.ours.product,
            packaging: Packaging::App,
            known_as: &old.known_as,
            installed: Installed::Whole(installed),
        };
        let update = Update {
            signed: &signed,
            announced: &announced,
            inside: Some(&inside),
        };
        decide(&app, &update)?;
        exchange(&new, &self.app).map_err(|why| match why.kind() {
            ErrorKind::Unsupported => InstallFailed {
                detail: format!(
                    "the disk of {} can't put a new app in the place of an old one. Install the new version from the releases page",
                    self.app.display()
                ),
            },
            _ => no_place(&self.app)(why),
        })?;
        tell(Step::Placed);
        Ok(())
    }
}

impl Installer for InApp {
    fn install(&self, package: &Package<'_>, _relaunch: bool) -> Result<(), UpdateError> {
        self.place(package, &mut into_the_log())
    }
}

/// The one app folder in `opened`.
fn only_app(opened: &Path) -> Result<PathBuf, UpdateError> {
    let unread = failed("the update can't be read");
    let mut there = std::fs::read_dir(opened).map_err(&unread)?;
    let one = there.next().transpose().map_err(&unread)?;
    match (one, there.next()) {
        (Some(one), None) if one.path().extension().is_some_and(|e| e == "app") => Ok(one.path()),
        _ => Err(InstallFailed {
            detail: "the update has to hold one app and nothing beside it".into(),
        }),
    }
}

/// What an app says about itself.
fn about(app: &Path) -> Result<Inside, UpdateError> {
    let info = app.join("Contents/Info.plist");
    let refused = |why: String| InstallFailed {
        detail: format!("{} can't be read: {why}", info.display()),
    };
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
