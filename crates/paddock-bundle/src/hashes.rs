//! What each file of a package held when a step was done with it.

use crate::stage::{BundleError, files, unread};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::Path;

/// The SHA-256 of every file of a folder.
///
/// The steps that pack an app run in different jobs, and its files travel between them. The hashes travel another way, and the next step
/// compares them first.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Hashes(BTreeMap<String, String>);

impl Hashes {
    /// Reads every file below `folder`.
    ///
    /// # Errors
    /// One can't be read, or there is none: a step without a result is no success.
    pub fn of(folder: &Path) -> Result<Hashes, BundleError> {
        let hashes = files(folder)?
            .into_iter()
            .map(|(name, path)| {
                let mut hash = Sha256::new();
                std::fs::File::open(&path)
                    .and_then(|mut file| std::io::copy(&mut file, &mut hash))
                    .map_err(unread(&path))?;
                let hex = hash.finalize().iter().map(|b| format!("{b:02x}")).collect();
                Ok((name, hex))
            })
            .collect::<Result<BTreeMap<_, _>, BundleError>>()?;
        if hashes.is_empty() {
            let why = format!(
                "There is no file in {}, so nothing was made.",
                folder.display()
            );
            return Err(BundleError::Refused(why));
        }
        Ok(Hashes(hashes))
    }

    /// Reads what [`Display`](std::fmt::Display) wrote, the form of `shasum`: a hash, two spaces and the file's name on each line.
    ///
    /// # Errors
    /// The number of the first line that is something else, or there is no line.
    pub fn parse(text: &str) -> Result<Hashes, BundleError> {
        let mut hashes = BTreeMap::new();
        for (at, line) in text.lines().enumerate() {
            let hex = |c: char| matches!(c, '0'..='9' | 'a'..='f');
            let read = line
                .split_once("  ")
                .filter(|(hash, name)| {
                    hash.len() == 64 && hash.chars().all(hex) && !name.is_empty()
                })
                .filter(|(hash, name)| hashes.insert(name.to_string(), hash.to_string()).is_none());
            if read.is_none() {
                let why = format!("Line {} of the list of hashes can't be read.", at + 1);
                return Err(BundleError::Refused(why));
            }
        }
        if hashes.is_empty() {
            return Err(BundleError::Refused("The list of hashes is empty.".into()));
        }
        Ok(Hashes(hashes))
    }

    /// The files that are not the same in `now`: changed, gone or new.
    pub fn changed<'a>(&'a self, now: &'a Hashes) -> Vec<&'a str> {
        let gone_or_other = self
            .0
            .iter()
            .filter(|(name, hash)| now.0.get(*name) != Some(hash));
        let new = now.0.iter().filter(|(name, _)| !self.0.contains_key(*name));
        gone_or_other
            .chain(new)
            .map(|(name, _)| name.as_str())
            .collect()
    }
}

impl std::fmt::Display for Hashes {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        self.0
            .iter()
            .try_for_each(|(name, hash)| writeln!(f, "{hash}  {name}"))
    }
}
