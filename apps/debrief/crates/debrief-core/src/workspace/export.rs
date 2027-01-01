//! Writing the events matching a query with one of the registered exporters,
//! and access to the other plugin contributions the workspace runs.

use super::Workspace;
use crate::api::{ExportRequest, ExportResult};
use crate::export::ExportRow;
use anyhow::{anyhow, Result};
use std::borrow::Cow;

impl Workspace {
    /// Settings of the installed plugins, sharing the workspace registry's
    /// guards: a crash while applying settings counts against the same
    /// health record as the plugin's importers and transforms.
    pub fn plugin_settings(&self) -> Vec<crate::settings::PluginSettings> {
        self.registry.plugin_settings()
    }

    /// Streams every record matching `req.query` to `req.path` in `req.format`.
    pub fn export(&self, req: &ExportRequest) -> Result<ExportResult> {
        let exporter = self
            .registry
            .exporter(&req.format)
            .ok_or_else(|| anyhow!("unknown export format \"{}\"", req.format))?
            .clone();
        let ids = self.matching(&req.query)?;
        let cq = self.compile(&req.query)?;
        crate::overwrite::check_overwrite(std::path::Path::new(&req.path), req.overwrite)?;
        let order: Box<dyn Iterator<Item = &u32>> = if req.descending {
            Box::new(ids.iter().rev())
        } else {
            Box::new(ids.iter())
        };
        let redactor = if req.redact { Some(self.export_redactor()?) } else { None };
        let mut counts = crate::redact::Counts::new();
        // A source's and an instance's name stand beside the event, not in it.
        let clean = |name: &str, counts: &mut crate::redact::Counts| match &redactor {
            Some(x) => x.apply(name, counts).into_owned(),
            None => name.to_string(),
        };
        let names: Vec<String> = self.names.iter().map(|name| clean(name, &mut counts)).collect();
        let mut rows = order.map(|&id| {
            let record = &self.records[id as usize];
            let source_name = self.source_name(record.source);
            let group = clean(&cq.group_key(record, source_name), &mut counts);
            ExportRow {
                record: match &redactor {
                    Some(r) => r.record(record, &mut counts),
                    None => Cow::Borrowed(record),
                },
                source_name: names.get(record.source as usize).map_or("", String::as_str),
                group,
            }
        });
        // In memory first, as this store is as a whole. It is written in one step and without a note, so a kill inside `write_atomic` can
        // leave that function's temporary file.
        let mut out = Vec::new();
        let events = exporter.export(&mut rows, &mut out)?;
        drop(rows);
        let path = std::path::Path::new(&req.path);
        // A person chose the folder, and a mistyped one is not made.
        if let Some(folder) = std::path::absolute(path)?.parent().filter(|p| p.as_os_str().is_empty()) {
            folder.metadata().map_err(|e| anyhow!("could not create {}: {e}", path.display()))?;
        }
        crate::overwrite::check_overwrite(path, req.overwrite)?;
        paddock_env::write_atomic(path, &out, false)?;
        Ok(ExportResult {
            format: exporter.id().into(),
            path: req.path.clone(),
            events,
            redactions: counts,
        })
    }
}
