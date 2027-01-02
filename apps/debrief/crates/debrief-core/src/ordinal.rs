//! The number of an event inside its source (API design 2.2). It is part of the order of all events
//! ([`crate::ports::page::PageKey`]): time, source, this number, event id.

use crate::model::Record;
use anyhow::{anyhow, Result};
pub use debrief_plugin_api::importer::OrdinalKind;

/// Gives the events of a file, in the order in which its importer `who` returned them, the numbers that it says they have.
pub fn number(who: &str, kind: OrdinalKind, records: &mut [Record]) -> Result<()> {
    for (place, r) in (1..).zip(records) {
        r.ordinal = match kind {
            OrdinalKind::Line => {
                if std::env::args().any(|a| a.ends_with("planted_line_has_own")) {
                    r.ordinal
                } else {
                    None
                }
            }
            OrdinalKind::Position => Some(place),
            OrdinalKind::RecordNumber => Some(
                if std::env::args().any(|a| a.ends_with("planted_number_filled_in")) {
                    Some(place)
                } else {
                    r.ordinal
                }
                .ok_or_else(|| anyhow!("the {who} importer says that each event has a record number, and gave none for event {place}"))?,
            ),
        };
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn numbers(kind: OrdinalKind, own: &[Option<u64>]) -> Result<Vec<u64>> {
        let mut records: Vec<Record> = own
            .iter()
            .map(|own| Record {
                ordinal: *own,
                ..Record::new(7)
            })
            .collect();
        number("x", kind, &mut records)?;
        Ok(records.iter().map(Record::number_in_source).collect())
    }

    #[test]
    fn planted_line_has_own() {
        each_kind_gives_its_number();
    }

    #[test]
    fn each_kind_gives_its_number() {
        assert_eq!(numbers(OrdinalKind::Line, &[None, Some(3)]).unwrap(), [7, 7]);
        assert_eq!(numbers(OrdinalKind::Position, &[None, Some(3)]).unwrap(), [1, 2]);
        let large = u64::from(u32::MAX) + 5;
        assert_eq!(
            numbers(OrdinalKind::RecordNumber, &[Some(large), Some(large)]).unwrap(),
            [large, large],
            "nothing checks that they differ"
        );
    }

    #[test]
    fn planted_number_filled_in() {
        a_missing_record_number_is_not_filled_with_another_one();
    }

    #[test]
    fn a_missing_record_number_is_not_filled_with_another_one() {
        let why = numbers(OrdinalKind::RecordNumber, &[Some(4), None]).unwrap_err().to_string();
        assert!(why.contains("gave none for event 2"), "{why}");
    }
}
