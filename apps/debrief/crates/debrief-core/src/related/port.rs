//! What "find related logs" needs from a store, and its adapter over the store's ports ([`QuerySource`]).

use super::rank::LANE_FIELDS;
use super::RelatedEvent;
use crate::api::SourceInfo;
use crate::limits::FieldPath;
use crate::ports::{Bounded, EventView, Filter, Query, ReadQuery, StoreResult};
use paddock_limits::{CutRow, First};
use serde_json::{Map, Value};

/// Longest message and exception kept per event, and most characters of a field value.
const MAX_MESSAGE: usize = 1_000;
const MAX_FIELD: usize = 200;

/// The port of "find related logs". Contract: `events` returns the first events matching `filter` in time
/// order, as many as the row `of` allows, owned (nothing borrows from the store); errors are typed, never panics.
pub trait RelatedSource {
    fn sources(&self) -> StoreResult<Vec<SourceInfo>>;
    fn events(&self, filter: &Filter, of: &CutRow<First>) -> StoreResult<Bounded<Vec<RelatedEvent>>>;
}

fn cut(s: &str, n: usize) -> String {
    match s.char_indices().nth(n) {
        Some((i, _)) => format!("{}…", &s[..i]),
        None => s.to_string(),
    }
}

/// The fields a title or name can match, bounded.
fn lane_fields(fields: &Map<String, Value>) -> Map<String, Value> {
    LANE_FIELDS
        .iter()
        .filter_map(|k| {
            fields.get(*k).map(|v| {
                let text = v.as_str().map(str::to_string).unwrap_or_else(|| v.to_string());
                ((*k).to_string(), Value::String(cut(&text, MAX_FIELD)))
            })
        })
        .collect()
}

impl From<EventView> for RelatedEvent {
    fn from(e: EventView) -> Self {
        RelatedEvent {
            id: e.id.get(),
            ts: e.ts,
            level: e.level,
            message: cut(&e.message, MAX_MESSAGE),
            exception: e.exception.map(|x| cut(&x, MAX_MESSAGE)),
            source: e.source.0,
            source_name: e.source_name,
            group: e.group,
            fields: lane_fields(&e.fields),
        }
    }
}

/// [`RelatedSource`] over the store's [`Query`] port.
pub struct QuerySource<'a>(pub &'a dyn Query);

impl RelatedSource for QuerySource<'_> {
    fn sources(&self) -> StoreResult<Vec<SourceInfo>> {
        Ok(self.0.summary()?.sources)
    }

    fn events(&self, filter: &Filter, of: &CutRow<First>) -> StoreResult<Bounded<Vec<RelatedEvent>>> {
        // One more than is used says whether there are more; nobody has to count them.
        let reply = self
            .0
            .read(&ReadQuery::first(filter.clone(), of.limit() as usize + 1).rows_only())?;
        let found = reply.rows.into_iter().map(RelatedEvent::from);
        Ok(Bounded::first(found, of, FieldPath::lit("events")))
    }
}

#[cfg(test)]
mod tests {
    use super::cut;

    #[test]
    fn long_text_is_cut_on_a_character_with_an_ellipsis() {
        assert_eq!(cut("abc", 3), "abc");
        assert_eq!(cut("abcd", 3), "abc…");
        assert_eq!(cut("äöüß", 2), "äö…", "never inside a multi-byte character");
    }
}
