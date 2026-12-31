//! How this Dyno gets newer versions of itself.

use super::spec;
use gpui::{App, Result};
use paddock_desktop::about::{About, RecordStore};
use paddock_desktop::app::Spec;
use paddock_desktop::settings::store::SettingsSection;
use paddock_desktop::updates::{self, Channel, Config};
use paddock_download::Downloader;
use std::path::Path;
use std::sync::Arc;

/// Where it looks, what fetches a package, how that is installed, and what is remembered of it.
pub struct NewVersions {
    channels: Vec<Channel>,
    config: Config,
    downloader: Arc<Downloader>,
    records: Arc<RecordStore>,
}

impl NewVersions {
    /// As `spec` says, with the window's own folder `data`.
    ///
    /// # Errors
    /// There is a key and it can't be read, or this computer gives no safe connection.
    pub(super) fn of(spec: &Spec, data: &Path) -> Result<Self> {
        Ok(Self {
            channels: updates::channels(spec),
            config: updates::config(spec, data.join("updates"))?,
            downloader: updates::downloader()?,
            records: Arc::new(RecordStore::new(Some(data))),
        })
    }

    /// None ever, whatever key this build has: for a program that shows Dyno's pages without being Dyno.
    ///
    /// # Errors
    /// This computer gives no safe connection.
    pub fn none() -> Result<Self> {
        let spec = Spec { updates: None, ..spec() };
        let records = Arc::new(RecordStore::new(None));
        // Nothing is fetched without a key, so the folder isn't used.
        Ok(Self {
            records,
            ..Self::of(&spec, Path::new(""))?
        })
    }

    /// The section for the settings.
    pub(super) fn section(&self) -> SettingsSection {
        updates::section(&self.channels)
    }

    /// Begins to look for them, as the settings say, and gives About what `facts` makes of the records.
    pub(super) fn start(self, facts: impl FnOnce(Arc<RecordStore>) -> Result<About>, cx: &mut App) -> Result<()> {
        let facts = facts(self.records.clone())?;
        updates::start(self.config, self.downloader, self.records, facts, cx)
    }
}

#[cfg(test)]
mod tests;
