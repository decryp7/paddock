//! The list of lanes and their bars ([`crate::ports::timeline`]).

use super::ports::invalid;
use super::Workspace;
use crate::batch::SourceId;
use crate::model::{Level, Record};
use crate::ports::lanes::{Drawing, Looked};
use crate::ports::timeline::{BarsReply, BarsRequest, LaneHead, LaneKey, LaneRule, LanesReply, LanesRequest};
use crate::ports::StoreResult;
use crate::query::CompiledQuery;
use std::collections::HashMap;

impl Workspace {
    /// One page of the list of lanes.
    pub fn lanes(&self, req: &LanesRequest) -> StoreResult<LanesReply> {
        req.check()?;
        let cq = self.compile(&req.query).map_err(invalid)?;
        let mut lanes: HashMap<String, LaneHead> = HashMap::new();
        for (r, ts, key) in self.timed_events(&cq) {
            let lane = lanes.entry(key).or_insert_with_key(|key| LaneHead {
                key: LaneKey::new(key.as_str()),
                first: ts,
                last: ts,
                total: 0,
                matched: 0,
                errors: 0,
            });
            (lane.first, lane.last) = (lane.first.min(ts), lane.last.max(ts));
            lane.total += 1;
            lane.matched += u64::from(cq.content(r, self.source_name(r.source)));
            lane.errors += u64::from(r.level >= Level::Error);
        }
        let asked = LanesRequest {
            query: self.resolve_window(&req.query).into_owned(),
            ..req.clone()
        };
        Ok(asked.answer(lanes.into_values().collect(), self.looked(&cq)))
    }

    /// The bars of some lanes.
    pub fn bars(&self, req: &BarsRequest) -> StoreResult<BarsReply> {
        let cq = self.compile(&req.query).map_err(invalid)?;
        let mut drawing = Drawing::begin(req, self.looked(&cq))?;
        let visible = self.visible_markers();
        let lifecycle = match req.always_show_lifecycle {
            true => self.profile.lifecycle_mask & visible,
            false => 0,
        };
        for (r, ts, lane) in self.timed_events(&cq) {
            drawing.source(&lane, SourceId(r.source), ts);
            let shown = match cq.content(r, self.source_name(r.source)) {
                true => {
                    drawing.count(&lane, ts, r.level, 1);
                    visible
                }
                false => lifecycle,
            };
            let kind = (r.markers & shown).trailing_zeros() as usize;
            if let Some(kind) = self.marker_kinds.get(kind) {
                drawing.mark(&lane, kind, 1, super::page::key(r), &r.message);
            }
        }
        Ok(drawing.finish())
    }

    /// The records with a time that belong to the instances, logs and times of the query, each with its time and its lane.
    fn timed_events<'a>(&'a self, cq: &'a CompiledQuery) -> impl Iterator<Item = (&'a Record, i64, String)> + 'a {
        self.records.iter().filter_map(move |r| {
            let (ts, source) = (r.ts?, self.source_name(r.source));
            let lane = cq.group_key(r, source);
            cq.structural(r, source, Some(&lane)).then_some((r, ts, lane))
        })
    }

    fn looked(&self, cq: &CompiledQuery) -> Looked {
        Looked {
            rule: LaneRule::of(&cq.group_by),
            // An import holds the workspace until it is over.
            reading_in: false,
            part: None,
            version: self.data_version(),
        }
    }
}
