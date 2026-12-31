//! A tool of others that we use as it is. It is known by its hash and compared at each use, not only when it was fetched.

use crate::stage::{BundleError, unread};
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

/// Such a file, as `packing-tools.toml` has it.
pub(crate) struct Pinned {
    pub(crate) name: &'static str,
    pub(crate) sha256: &'static str,
}

impl Pinned {
    /// Where it lies in `folder`, when it is this very file.
    pub(crate) fn find(&self, folder: &Path) -> Result<PathBuf, BundleError> {
        let path = folder.join(self.name);
        self.compare(&path)?;
        Ok(path)
    }

    /// Refuses `path` when it is another file.
    pub(crate) fn compare(&self, path: &Path) -> Result<(), BundleError> {
        let bytes = std::fs::read(path).map_err(unread(path))?;
        if self.is(&bytes) {
            return Ok(());
        }
        let why = format!(
            "{} is not the {} that we use, the one with the SHA-256 {}. `./dev bundle tools <new folder>` fetches it and says how to name it.",
            path.display(),
            self.name,
            self.sha256
        );
        Err(BundleError::Refused(why))
    }

    pub(crate) fn is(&self, bytes: &[u8]) -> bool {
        let sum = Sha256::digest(bytes);
        sum.iter()
            .map(|byte| format!("{byte:02x}"))
            .collect::<String>()
            == self.sha256
    }
}
