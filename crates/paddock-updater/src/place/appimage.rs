//! An AppImage: one file, wherever the user put it. The new file is checked beside it and then takes its name.

use super::stage::{
    Disk, Ours, RealDisk, Stage, Step, Tell, announced, into_the_log, not_ready, refused,
};
use crate::UpdateError;
use crate::packaging::Packaging;
use crate::refusal::Refusal;
use crate::rules::{App, Update, decide};
use crate::updater::{Installer, Package};
use paddock_env::file_identity::FileIdentity;
use std::io;
use std::path::{Path, PathBuf};

const WAY: Packaging = Packaging::AppImage;

/// Installs updates in the place of an AppImage.
#[derive(Debug)]
pub struct InAppImage {
    file: PathBuf,
    /// The file that this program was started from.
    started: FileIdentity,
    running: semver::Version,
    ours: Ours,
}

impl InAppImage {
    /// For the AppImage `file`, from which this program was started as version `running`. A link is followed: it stays, and the file that it
    /// leads to is replaced.
    ///
    /// # Errors
    /// The file can't be looked at.
    pub fn new(file: &Path, running: semver::Version, ours: Ours) -> io::Result<InAppImage> {
        let file = paddock_env::winpath::real(file)?;
        let started = FileIdentity::of(&file)?;
        Ok(InAppImage {
            file,
            started,
            running,
            ours,
        })
    }

    /// Installs `package` with the steps of `disk`, and tells of each step.
    ///
    /// # Errors
    /// The old file is still there, unchanged.
    pub fn place(
        &self,
        package: &Package<'_>,
        disk: &dyn Disk,
        tell: Tell,
    ) -> Result<(), UpdateError> {
        let announced = announced(WAY, package)?;
        let not_ready = |why: io::Error| not_ready(WAY, &self.file, &[package.file], &why);
        let stage = Stage::beside(&self.file).map_err(not_ready)?;
        // From here on only this copy counts.
        let copy = stage.at("update.AppImage");
        disk.copy(package.file, &copy).map_err(not_ready)?;
        tell(Step::Copied);
        let signed = self.ours.check(WAY, &copy, package.signature, &announced)?;
        tell(Step::Checked);
        let app = App {
            product: &self.ours.product,
            packaging: WAY,
            known_as: self.ours.product.as_str(),
            installed: self.running.clone(),
        };
        // An AppImage can't be asked what is in it without starting it.
        let update = Update {
            signed: &signed,
            announced: &announced,
            inside: None,
        };
        decide(&app, &update).map_err(|why| refused(WAY, why.clone().into(), why))?;
        // As the old file was, so that nobody gets a right or loses one.
        let rights = std::fs::metadata(&self.file)
            .and_then(|old| std::fs::set_permissions(&copy, old.permissions()));
        rights.map_err(not_ready)?;
        // Before it gets the name: after a power cut a file that was never flushed could be empty under it.
        disk.keep(&copy).map_err(not_ready)?;
        tell(Step::Opened);
        if !self.is_as_it_was()? {
            return Err(refused(WAY, Refusal::Replaced, self.file.display()));
        }
        std::fs::rename(&copy, &self.file).map_err(not_ready)?;
        tell(Step::Placed);
        Ok(())
    }

    /// Whether the file is still the one that this program was started from. The version of another one is not known.
    fn is_as_it_was(&self) -> Result<bool, UpdateError> {
        let now =
            FileIdentity::of(&self.file).map_err(|why| refused(WAY, Refusal::InstallDir, why))?;
        // Not `changed`: a new right or a mark of the desktop changes that too.
        let of = |file: &FileIdentity| (file.device, file.inode, file.len, file.modified);
        Ok(of(&now) == of(&self.started))
    }
}

impl Installer for InAppImage {
    fn install(&self, package: &Package<'_>, _relaunch: bool) -> Result<(), UpdateError> {
        self.place(package, &RealDisk, &mut into_the_log())
    }
}
