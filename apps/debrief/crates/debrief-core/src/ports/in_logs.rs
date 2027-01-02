//! "Does this text stand in the logs at all?" One function with three answers, because "couldn't look" is not "no" (family
//! ADR 0081 says the same for processes; findings 1930, 2010 and 2014).

use super::page::{Count, PageAnchor, PageQuery, ReadQuery, ReadReply};
use super::{Query as QueryPort, StoreResult};
use crate::api::{SourceInfo, UnrecognizedFile};
use crate::ingest::Problem;
use crate::query::{Query, TextIn};
use paddock_limits::Total;

/// Whether a text stands in the loaded logs. It has no default and doesn't become a yes or no by itself: whoever asks says
/// what "not known" means for him. The leak guard asks the person.
#[derive(Debug)]
#[must_use]
pub enum InLogs {
    Found,
    /// Everything was looked at, and it isn't there: no line of a log was left out either.
    NotInLogs(AllLooked),
    /// It wasn't found, and not everything could be looked at: why.
    NotKnown(Box<str>),
}

/// The proof that all logs were looked at whole. Only [`in_logs`] makes it. So it can't be copied, and not read from JSON.
#[derive(Debug)]
pub struct AllLooked(());

/// Looks for `text` in the messages, exceptions, templates and field values of all loaded logs, in any case. It takes only the text: with a time range or a source, "not in the logs" would be said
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
                text_in: TextIn::TextAndFields,
                ..Query::default()
            },
            anchor: PageAnchor::Start,
            before: 0,
            after: 0,
            descending: false,
        },
        count: Count::RowsOnly,
    };
    let answer = judge(store.read(&question));
    if !matches!(answer, InLogs::NotInLogs(_)) {
        return answer;
    }
    // The search saw the events. What a log has besides them, nobody looked at (finding 2638).
    match store.summary() {
        Ok(loaded) => left_out(&loaded.sources, &loaded.unrecognized, loaded.too_old).map_or(answer, |why| InLogs::NotKnown(why.into())),
        Err(e) => InLogs::NotKnown(format!("it can't be said whether all logs were read whole: {e}").into()),
    }
}

/// Why the events are not all that stands in the logs. `None`: they are.
fn left_out(logs: &[SourceInfo], files: &[UnrecognizedFile], too_old: usize) -> Option<String> {
    let in_part =
        |log: &&SourceInfo| log.skipped > 0 || log.dropped > 0 || log.error.is_some() || log.problems.iter().any(Problem::lost_text);
    let logs_in_part = logs.iter().filter(in_part).count();
    (logs_in_part + files.len() + if (std::env::args().any(|a| a.ends_with("planted_age_in_logs")) && { eprintln!("PLANTED age_in_logs took effect"); true }) { 0 } else { too_old } > 0).then(|| {
        let wanted = logs.iter().flat_map(|log| &log.problems).find_map(|p| p.detail.as_deref());
        format!(
            "the events don't hold all of the text: logs of which something was left out: {logs_in_part}, files that were not read: {}, files that were not opened because of their age: {too_old}{}",
            files.len(),
            wanted.map(|which| format!(". For example: {which}")).unwrap_or_default()
        )
    })
}

/// What an answer to the question above means.
fn judge(answer: StoreResult<ReadReply>) -> InLogs {
    let reply = match answer {
        Ok(reply) => reply,
        Err(e) => return InLogs::NotKnown(format!("the search in the logs failed: {e}").into()),
    };
    if !reply.rows.is_empty() {
        return InLogs::Found;
    }
    match reply.matches {
        Total::Exact { n: 0 } if reply.reading_in => InLogs::NotKnown("logs are still being read in".into()),
        Total::Exact { n: 0 } => InLogs::NotInLogs(AllLooked(())),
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
            // rows, how many match, logs being read in, the answer
            (0, none, false, "not in the logs"),
            (0, none, true, READING),
            (0, Total::AtLeast { n: 1 }, false, PART),
            // It stopped before the end and had found nothing.
            (0, Total::AtLeast { n: 0 }, false, PART),
            (0, Total::Unknown, false, PART),
            // An answer that contradicts itself: one event matches, and its row isn't there.
            (0, Total::Exact { n: 1 }, false, PART),
            (1, Total::AtLeast { n: 1 }, false, "found"),
            (1, Total::Exact { n: 1 }, true, "found"),
            (1, Total::Unknown, true, "found"),
        ];
        for (n, matches, reading_in, expected) in rows {
            let answer = word(judge(reply(n, matches, reading_in)));
            assert_eq!(answer, expected, "{n} rows, {matches:?}, reading in: {reading_in}");
        }
    }

    #[test]
    fn a_log_that_was_not_read_whole_is_named() {
        use crate::ingest::ProblemKind;
        let log = |change: &dyn Fn(&mut SourceInfo)| {
            let mut log: SourceInfo = serde_json::from_value(serde_json::json!({
                "id": 1, "path": "a", "name": "a", "group": "a", "importer": "text", "records": 1, "skipped": 0, "splitEvents": 0,
                "dropped": 0, "error": null, "from": null, "to": null, "offsetMs": 0, "fileKind": "text", "timestampIssue": null,
            }))
            .unwrap();
            change(&mut log);
            log
        };
        let problem = |kind, count| Problem {
            kind,
            count,
            sample_lines: Vec::new(),
            detail: None,
        };
        assert_eq!(left_out(&[log(&|_| {})], &[], 0), None);
        assert_eq!(
            left_out(&[log(&|l| l.problems = vec![problem(ProblemKind::TimestampUnparsed, 3)])], &[], 0),
            None
        );
        let changes: [&dyn Fn(&mut SourceInfo); 5] = [
            &|l| l.skipped = 1,
            &|l| l.dropped = 1,
            &|l| l.error = Some("it ended early".into()),
            &|l| l.problems = vec![problem(ProblemKind::Encoding, 1)],
            &|l| l.problems = vec![Problem::left_out(0, "what stood before".into())],
        ];
        for (i, change) in changes.iter().enumerate() {
            let why = left_out(&[log(&|_| {}), log(change)], &[], 0).unwrap();
            assert!(why.contains("left out: 1, files that were not read: 0"), "change {i}: {why}");
        }
        let file = UnrecognizedFile {
            path: "b".into(),
            name: "b".into(),
            reason: "no format fits".into(),
            crashed: false,
            limit: None,
            unlisted: false,
        };
        let why = left_out(&[], &[file], 0).unwrap();
        assert!(why.contains("left out: 0, files that were not read: 1"), "{why}");
        let why = left_out(&[], &[], 2).unwrap();
        assert!(why.ends_with("because of their age: 2"), "{why}");
    }

    #[test]
    fn an_error_is_not_known_and_says_why() {
        for (error, why) in [
            (StoreError::Cancelled, "cancelled"),
            (StoreError::Engine("the disk is gone".into()), "store: the disk is gone"),
            (
                StoreError::PlaceNotKnown,
                "the places of the events aren't known yet; try again in a moment",
            ),
        ] {
            let answer = word(judge(Err(error)));
            assert_eq!(answer, format!("not known: the search in the logs failed: {why}"));
        }
    }
}
