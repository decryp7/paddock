//! The `.debriefz` zip being written, with a size budget.

use anyhow::{Context, Result};
use paddock_env::NewFile;
use std::io::Write;
use zip::write::SimpleFileOptions;

pub struct Bundle<'a> {
    zip: zip::ZipWriter<&'a mut NewFile>,
    used: u64,
    budget: u64,
}

impl<'a> Bundle<'a> {
    pub fn new(file: &'a mut NewFile, budget: u64) -> Bundle<'a> {
        Bundle {
            zip: zip::ZipWriter::new(file),
            used: 0,
            budget,
        }
    }

    fn write(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        let opts = SimpleFileOptions::default().compression_method(zip::CompressionMethod::Deflated);
        self.zip
            .start_file(name, opts)
            .with_context(|| format!("cannot add {name} to the bundle"))?;
        self.zip
            .write_all(bytes)
            .with_context(|| format!("cannot write {name} to the bundle"))
    }

    /// Adds a file when it fits in the budget; returns false (and writes
    /// nothing) when it does not.
    pub fn try_add(&mut self, name: &str, bytes: &[u8]) -> Result<bool> {
        if self.used.saturating_add(bytes.len() as u64) > self.budget {
            return Ok(false);
        }
        self.write(name, bytes)?;
        self.used += bytes.len() as u64;
        Ok(true)
    }

    /// Adds metadata that does not count against the budget.
    pub fn add_meta(&mut self, name: &str, bytes: &[u8]) -> Result<()> {
        self.write(name, bytes)
    }

    pub fn used(&self) -> u64 {
        self.used
    }

    pub fn finish(self) -> Result<()> {
        self.zip.finish().context("cannot finish the bundle")?;
        Ok(())
    }
}
