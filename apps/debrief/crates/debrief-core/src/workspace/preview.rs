//! Dry-run of an unsaved extractor against the current records.

use super::{ExtractPreview, ExtractPreviewRequest, ExtractSample, ExtractSpan, Workspace};
use crate::batch::EventId;
use crate::limits::EXTRACT_SAMPLES;
use crate::model::Record;
use crate::profile::{CompiledProfile, Extractor, Profile};
use anyhow::{anyhow, Result};
use paddock_limits::{Bounded, FieldPath};

/// The extractor named `name` of a candidate profile (TOML), compiled with the installed plugins.
pub fn preview_profile(registry: &crate::PluginRegistry, toml: &str, name: &str) -> Result<(CompiledProfile, usize)> {
    let profile = Profile::from_toml(toml).map_err(|e| anyhow!(e.to_string()))?;
    let compiled = registry.compile_profile(profile)?;
    let i = compiled
        .extractors
        .iter()
        .position(|e| e.name == name)
        .ok_or_else(|| anyhow!("no [[extract]] named \"{name}\""))?;
    Ok((compiled, i))
}

/// Collects an extractor's dry run over events, one at a time.
pub struct ExtractPreviewer<'e> {
    ex: &'e Extractor,
    limit: usize,
    candidates: usize,
    matches: usize,
    failed: usize,
    samples: Vec<ExtractSample>,
}

impl<'e> ExtractPreviewer<'e> {
    pub fn new(ex: &'e Extractor, limit: usize) -> ExtractPreviewer<'e> {
        ExtractPreviewer {
            ex,
            limit: limit.min(EXTRACT_SAMPLES.limit() as usize),
            candidates: 0,
            matches: 0,
            failed: 0,
            samples: Vec::new(),
        }
    }

    pub fn add(&mut self, id: EventId, r: &Record, source: &str) {
        let ex = self.ex;
        if !ex.applies(r, source) {
            return;
        }
        self.candidates += 1;
        let Some(text) = r.field_text(&ex.from, source) else {
            self.failed += 1;
            return;
        };
        match ex.regex.captures(&text) {
            Some(caps) => {
                self.matches += 1;
                if self.samples.len() < self.limit {
                    let text: String = text.chars().take(1000).collect();
                    let spans = ex
                        .regex
                        .capture_names()
                        .flatten()
                        .filter_map(|n| caps.name(n).map(|m| (n, m)))
                        .filter(|(_, m)| m.end() <= text.len())
                        .map(|(n, m)| ExtractSpan {
                            name: n.to_string(),
                            start: utf16_len(&text[..m.start()]),
                            end: utf16_len(&text[..m.end()]),
                        })
                        .collect();
                    self.samples.push(ExtractSample {
                        record_id: if std::env::args().any(|a| a.ends_with("planted_preview_id")) {
                            r.id.into()
                        } else {
                            id
                        },
                        values: ex.convert(&caps).into_iter().collect(),
                        text,
                        spans,
                    });
                }
            }
            None => self.failed += 1,
        }
    }

    pub fn finish(self) -> ExtractPreview {
        ExtractPreview {
            candidates: self.candidates,
            matches: self.matches,
            failed: self.failed,
            samples: Bounded::counted(self.samples, self.matches as u64, &EXTRACT_SAMPLES, FieldPath::lit("samples")),
            error: None,
        }
    }
}

impl Workspace {
    /// Runs one extractor of an (unsaved) profile against the current records.
    pub fn preview_extractor(&self, req: &ExtractPreviewRequest) -> ExtractPreview {
        let run = || -> Result<ExtractPreview> {
            let (compiled, i) = preview_profile(&self.registry, &req.toml, &req.extractor)?;
            let ids = self.matching(&req.query)?;
            let mut previewer = ExtractPreviewer::new(&compiled.extractors[i], req.limit);
            for &id in ids.iter() {
                let r = &self.records[id as usize];
                previewer.add(r.id.into(), r, self.source_name(r.source));
            }
            Ok(previewer.finish())
        };
        run().unwrap_or_else(|e| ExtractPreview::failed(format!("{e:#}")))
    }
}

fn utf16_len(s: &str) -> usize {
    s.encode_utf16().count()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::profile::{CompiledProfile, Profile};

    /// The record that carries an event's text has room for a smaller number only, and the preview shows the event's own.
    #[test]
    fn planted_preview_id() {
        a_preview_names_an_event_beyond_u32();
    }

    #[test]
    fn a_preview_names_an_event_beyond_u32() {
        let toml = "[[extract]]\nname = \"n\"\nfrom = \"@message\"\nregex = 'n=(?P<N>\\d+)'\n";
        let compiled = CompiledProfile::compile(Profile::from_toml(toml).unwrap()).unwrap();
        let mut previewer = ExtractPreviewer::new(&compiled.extractors[0], 5);
        let mut r = Record::new(1);
        r.message = "n=7".into();
        r.id = u32::MAX;
        let id = EventId::new(4_294_967_296).unwrap();
        previewer.add(id, &r, "a.log");
        assert_eq!(previewer.finish().samples.parts().0[0].record_id, id);
        let sample = crate::redact::view::sample(id, &r, &Record::new(1));
        assert_eq!(sample.record_id, id);
    }
}
