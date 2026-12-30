//! What the sample says about itself.

use crate::SPEC;
use gpui::{App, Result};
use paddock_desktop::about::{self, About, RecordStore};
use paddock_desktop::app::Program;
use std::sync::Arc;

/// Gives the kit the facts. The records stand in the program's folder; without [`Program`], in a test, they are in memory.
pub fn start(cx: &mut App) -> Result<()> {
    let records = RecordStore::new(Program::get(cx).map(|p| p.dirs.data()));
    let facts = About::new(SPEC.name, SPEC.version, Arc::new(records)).changelog(include_str!("../CHANGELOG.md"));
    about::start(facts, cx)
}
