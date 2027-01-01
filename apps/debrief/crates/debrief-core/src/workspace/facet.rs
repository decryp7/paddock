//! Value counts of one field.

use super::{Facet, FacetRequest, Workspace};
use anyhow::Result;
use std::collections::HashMap;

impl Workspace {
    pub fn facet(&self, req: &FacetRequest) -> Result<Facet> {
        let ids = self.matching(&req.query)?;
        let cq = self.compile(&req.query)?;
        let mut counts: HashMap<String, usize> = HashMap::new();
        let mut total = 0;
        for &id in ids.iter() {
            let r = &self.records[id as usize];
            let source = self.source_name(r.source);
            let value = if req.field == "@group" {
                Some(cq.group_key(r, source).into())
            } else {
                r.field_text(&req.field, source)
            };
            if let Some(v) = value {
                total += 1;
                // Redacted values that mask alike are counted together.
                *counts.entry(self.view_text(&req.field, v).into_owned()).or_default() += 1;
            }
        }
        Ok(Facet::of_counts(req, counts, total))
    }
}
