//! What the sample says about itself.

use crate::SPEC;
use gpui::{App, Result};
use paddock_desktop::about::{About, RecordStore};
use paddock_desktop::app::Program;
use paddock_desktop::updates::{self, Product, UpdaterConfig};
use std::sync::Arc;

/// Gives the kit the facts, and what the updater needs. Nobody publishes the sample, so it has neither a key nor a channel, and never asks. The records stand in the program's folder; without [`Program`], in a test, they are in memory.
pub fn start(cx: &mut App) -> Result<()> {
    let folder = Program::get(cx).map(|p| p.dirs.data().to_owned());
    let records = Arc::new(RecordStore::new(folder.as_deref()));
    let facts = About::new(SPEC.name, SPEC.version, records.clone()).changelog(include_str!("../CHANGELOG.md"));
    let fetched = folder.unwrap_or_default().join("updates");
    let product = Product::new(SPEC.name).map_err(std::io::Error::other)?;
    let mut config = UpdaterConfig::new(product, SPEC.version, None, Vec::new(), fetched);
    let installs = updates::installs(&mut config, SPEC.id);
    updates::start(config, installs, updates::downloader()?, records, facts, cx)
}
