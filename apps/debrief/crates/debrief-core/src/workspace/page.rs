//! Paged record listing.

use super::{Page, PageRequest, RecordView, Workspace};
use crate::batch::{EventId, SourceId};
use crate::model::Record;
use crate::ports::page::{Cutout, Earlier, PageKey, PageQuery, Standing};
use crate::ports::StoreResult;
use crate::query::CompiledQuery;
use anyhow::Result;
use std::borrow::Cow;

pub(super) fn key(r: &Record) -> PageKey {
    PageKey {
        ts: r.ts,
        source: SourceId(r.source),
        ordinal: r.number_in_source(),
        id: EventId::from(r.id),
    }
}

impl Workspace {
    /// The records of a page, which page it is and how many records match.
    pub(super) fn look(&self, req: &PageQuery) -> StoreResult<(Vec<RecordView<'_>>, Cutout, u64)> {
        req.rows_asked()?;
        let ids = self.matching(&req.query).map_err(super::ports::invalid)?;
        let cq = self.compile(&req.query).map_err(super::ports::invalid)?;
        // The records stand in the order of their keys, and so do the numbers of those that match.
        let record = |id: u32| &self.records[id as usize];
        let sought = req.sought(|id| {
            let at = usize::try_from(id.get()).ok();
            Ok(at.and_then(|at| self.records.get(at)).map(key))
        })?;
        let earlier = sought.map_or(0, |e| ids.partition_point(|&id| e.holds(&key(record(id)))));
        let standing = Standing {
            total: ids.len() as u64,
            earlier: earlier as u64,
            own: ids
                .get(earlier)
                .is_some_and(|&id| sought == Some(Earlier::ThanKey(key(record(id))))),
        };
        let cut = req.cutout(standing);
        let skews = self.offsets_by_source();
        let rows = cut
            .places(standing.total, req.descending)
            .map(|n| self.view(record(ids[n as usize]), &cq, &skews))
            .collect();
        Ok((rows, cut, standing.total))
    }

    fn view<'a>(&'a self, r: &'a Record, cq: &CompiledQuery, skews: &std::collections::HashMap<u32, i64>) -> RecordView<'a> {
        let source_name = self.source_name(r.source);
        RecordView {
            id: r.id,
            ts: r.ts,
            level: r.level,
            message: self.view_text("@message", Cow::Borrowed(&r.message)),
            template: r.template.as_deref().map(|t| self.view_text("@template", Cow::Borrowed(t))),
            exception: r.exception.as_deref().map(|x| self.view_text("@exception", Cow::Borrowed(x))),
            fields: self.view_fields(&r.fields),
            source: r.source,
            source_name,
            line: r.line,
            ordinal: r.number_in_source(),
            group: cq.group_key(r, source_name),
            markers: self.marker_names(r.markers),
            skew_ms: r.ts.and(skews.get(&r.source).copied()),
        }
    }

    pub fn page(&self, req: &PageRequest) -> Result<Page<'_>> {
        let ids = self.matching(&req.query)?;
        let cq = self.compile(&req.query)?;
        let total = ids.len();
        let limit = req.limit.clamp(1, 5000);
        let position = |pos: usize| if req.descending { total - 1 - pos } else { pos };

        let mut anchor_index = None;
        let mut offset = req.offset;
        if let Some(anchor) = req.anchor {
            if let Ok(pos) = ids.binary_search(&anchor) {
                let idx = position(pos);
                anchor_index = Some(idx);
                offset = idx - idx % limit;
            }
        }
        let offset = offset.min(total);
        let end = (offset + limit).min(total);
        let skews = self.offsets_by_source();
        let rows = (offset..end)
            .map(|i| self.view(&self.records[ids[position(i)] as usize], &cq, &skews))
            .collect();
        Ok(Page {
            total,
            offset,
            rows,
            anchor_index,
        })
    }
}
