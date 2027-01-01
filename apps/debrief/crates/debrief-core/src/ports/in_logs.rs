//! "Does this text stand in the logs at all?" One function with three answers, because "couldn't look" is not "no" (family
//! ADR 0081 says the same for processes; findings 1930, 2010 and 2014).

use super::page::{Count, PageAnchor, PageQuery, ReadQuery, ReadReply};
use super::{Query as QueryPort, StoreResult};
use crate::query::{Query, TextIn};
use paddock_limits::Total;
use std::num::NonZeroU64;

/// Where [`in_logs`] looks. Stores can't search the values of fields yet, so an event that isn't found is "not known". The
/// work that builds that search (B10 of roadmap 2047) writes `TextAndFields` here.
const LOOKS_IN: TextIn = TextIn::Text;

/// Whether a text stands in the loaded logs. It has no default and doesn't become a yes or no by itself: whoever asks says
/// what "not known" means for him. The leak guard asks the person.
#[derive(Debug)]
#[must_use]
pub enum InLogs {
    Found,
    /// Everything was looked at, and it isn't there.
    NotInLogs(AllLooked),
    /// It wasn't found, and not everything could be looked at: why.
    NotKnown(Box<str>),
}

/// The proof that all logs were looked at whole. Only [`in_logs`] makes it. So it can't be copied, and not read from JSON.
#[derive(Debug)]
pub struct AllLooked(());

/// Looks for `text` in all loaded logs. It takes only the text: with a time range or a source, "not in the logs" would be said
/// of a part.
pub fn in_logs(store: &dyn QueryPort, text: &str) -> InLogs {
    let text = text.trim();
    if text.is_empty() {
        return InLogs::NotKnown("there is no text to look for".into());
    }
    let question = ReadQuery {
        page: PageQuery {
            query: Query {
                text: text.to_string(),
                text_in: LOOKS_IN,
                ..Query::default()
            },
            anchor: PageAnchor::Start,
            before: 0,
            after: 0,
            descending: false,
        },
        count: Count::UpTo(NonZeroU64::MIN),
    };
    judge(LOOKS_IN, store.read(&question))
}

/// What an answer to the question above means.
fn judge(looked_in: TextIn, answer: StoreResult<ReadReply>) -> InLogs {
    let reply = match answer {
        Ok(reply) => reply,
        Err(e) => return InLogs::NotKnown(format!("the search in the logs failed: {e}").into()),
    };
    if !reply.rows.is_empty() {
        return InLogs::Found;
    }
    match reply.matches {
        Total::Exact { n: 0 } if reply.reading_in => InLogs::NotKnown("logs are still being read in".into()),
        Total::Exact { n: 0 } => match looked_in {
            TextIn::TextAndFields => InLogs::NotInLogs(AllLooked(())),
            TextIn::Text => InLogs::NotKnown("the values of fields can't be searched yet".into()),
        },
        Total::Exact { .. } | Total::AtLeast { .. } | Total::Unknown => {
            InLogs::NotKnown("the search in the logs did not look at everything".into())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::page::DataVersion;
    use super::super::StoreError;
    use super::*;

    fn reply(rows: usize, matches: Total, reading_in: bool) -> StoreResult<ReadReply> {
        let row = super::super::dto::tests::view();
        Ok(ReadReply {
            rows: vec![row; rows],
            anchor: None,
            matches,
            reading_in,
            version: DataVersion::new(1),
        })
    }

    /// The answer as one word, with the reason of "not known".
    fn word(answer: InLogs) -> String {
        match answer {
            InLogs::Found => "found".into(),
            InLogs::NotInLogs(_) => "not in the logs".into(),
            InLogs::NotKnown(why) => format!("not known: {why}"),
        }
    }

    #[test]
    fn only_a_whole_search_says_not_in_the_logs() {
        const PART: &str = "not known: the search in the logs did not look at everything";
        const READING: &str = "not known: logs are still being read in";
        let none = Total::Exact { n: 0 };
        let rows = [
            // where it looked, rows, how many match, logs being read in, the answer
            (TextIn::TextAndFields, 0, none, false, "not in the logs"),
            (TextIn::TextAndFields, 0, none, true, READING),
            (
                TextIn::Text,
                0,
                none,
                false,
                "not known: the values of fields can't be searched yet",
            ),
            (TextIn::Text, 0, none, true, READING),
            (TextIn::TextAndFields, 0, Total::AtLeast { n: 1 }, false, PART),
            (TextIn::TextAndFields, 0, Total::Unknown, false, PART),
            // An answer that contradicts itself: one event matches, and its row isn't there.
            (TextIn::TextAndFields, 0, Total::Exact { n: 1 }, false, PART),
            (TextIn::TextAndFields, 1, Total::AtLeast { n: 1 }, false, "found"),
            (TextIn::Text, 1, Total::Exact { n: 1 }, true, "found"),
            (TextIn::Text, 1, Total::Unknown, true, "found"),
        ];
        for (looked_in, n, matches, reading_in, expected) in rows {
            let answer = word(judge(looked_in, reply(n, matches, reading_in)));
            assert_eq!(answer, expected, "{looked_in:?}, {n} rows, {matches:?}, reading in: {reading_in}");
        }
    }

    #[test]
    fn an_error_is_not_known_and_says_why() {
        for (error, why) in [
            (StoreError::Cancelled, "cancelled"),
            (StoreError::Engine("the disk is gone".into()), "store: the disk is gone"),
            (
                StoreError::PlaceNotKnown,
                "the places of the events aren't known yet; try again when the logs are read in",
            ),
        ] {
            let answer = word(judge(TextIn::TextAndFields, Err(error)));
            assert_eq!(answer, format!("not known: the search in the logs failed: {why}"));
        }
    }
}
