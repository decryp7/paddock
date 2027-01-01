//! The catalogue of an in-memory workspace: built on request from its records (the browser and test backend has no
//! background thread or tables). Same answer shape as the DuckDB store's persistent catalogue.

use super::Workspace;
use crate::api::FacetRequest;
use crate::catalogue::*;
use crate::entities::extract;
use crate::ports::Filter;
use std::collections::HashMap;

impl Workspace {
    /// Names that look like `req.text`: entities in the text of at most [`MAX_EVENTS_SCANNED`] records and the
    /// values of fields with few distinct values. Always built.
    pub fn catalogue(&self, req: &CatalogueRequest) -> CatalogueReply {
        let mut tallies: HashMap<u32, Tally> = HashMap::new();
        for r in self.records.iter().take(MAX_EVENTS_SCANNED) {
            let mut texts = vec![r.message.as_str()];
            if let Some(e) = r.exception.as_deref() {
                texts.push(e);
            }
            tallies
                .entry(r.source)
                .or_default()
                .add_event(&extract(&texts), u64::from(r.id), r.ts);
        }
        let mut lacking = self.records.len() > MAX_EVENTS_SCANNED;
        let mut rows: Vec<(String, Entry)> = Vec::new();
        for (source, t) in tallies {
            lacking |= t.dropped > 0;
            let name = self.source_name(source).to_string();
            rows.extend(t.finish().into_iter().map(|e| (name.clone(), e)));
        }
        for f in self.fields.iter().filter(|f| !f.numeric && f.distinct > 0) {
            if f.distinct > MAX_FIELD_DISTINCT {
                lacking = true;
                continue;
            }
            let Ok(facet) = self.facet(&FacetRequest {
                query: Filter::default(),
                field: f.name.clone(),
                limit: MAX_VALUES_PER_FIELD,
                search: String::new(),
            }) else {
                lacking = true;
                continue;
            };
            let (values, cuts) = facet.values.into_parts();
            lacking |= !cuts.is_empty();
            for v in values {
                rows.push((
                    String::new(),
                    Entry {
                        scope: Scope::Field(f.name.clone()),
                        name: v.value,
                        count: v.count as u64,
                        first_ts: None,
                        last_ts: None,
                        first_id: 0,
                        last_id: 0,
                    },
                ));
            }
        }
        let text: String = req.text.trim().chars().take(crate::find::MAX_TEXT_CHARS).collect();
        let found = if req.all { all_from(&rows) } else { candidates_from(&rows, &text) };
        let candidates = found.map(|mut names| {
            for c in &mut names {
                c.seen_in.retain(|s| !s.is_empty());
            }
            names
        });
        let shown = candidates.without_cuts("only counted here").len();
        CatalogueReply {
            built: true,
            pending: 0,
            candidates: candidates.and(lacking.then(|| names_not_kept(shown))),
        }
    }
}
