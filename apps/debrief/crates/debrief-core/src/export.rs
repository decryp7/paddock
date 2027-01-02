//! Writing events out: the [`Exporter`] extension point and the built-in
//! CSV and CLEF (Serilog compact JSON) exporters.

use crate::model::Record;
use anyhow::Result;
use serde_json::Value;
use std::borrow::Cow;
use std::io::Write;

/// One event handed to an exporter, with what the workspace knows about it.
pub struct ExportRow<'a> {
    /// The event, borrowed from the workspace, or owned when it was redacted.
    pub record: Cow<'a, Record>,
    pub source_name: &'a str,
    /// Instance key under the current group-by.
    pub group: String,
}

/// An output format. Exporters stream: they must write rows as they come and
/// never collect them all in memory.
pub trait Exporter: Send + Sync {
    /// Stable id used by the UI and in export requests (`"csv"`).
    fn id(&self) -> &'static str;
    fn name(&self) -> &'static str;
    /// File extension without the dot.
    fn extension(&self) -> &'static str;
    /// Writes every row and returns how many were written.
    fn export(&self, rows: &mut dyn Iterator<Item = ExportRow<'_>>, out: &mut dyn Write) -> Result<usize>;
}

fn iso(ts: Option<i64>) -> String {
    debrief_plugin_api::clef::iso(ts)
}

/// CSV with fixed columns; event properties go into one JSON column so no
/// information is lost and the file can be written in a single pass.
pub struct CsvExporter;

impl Exporter for CsvExporter {
    fn id(&self) -> &'static str {
        "csv"
    }

    fn name(&self) -> &'static str {
        "CSV (spreadsheet)"
    }

    fn extension(&self) -> &'static str {
        "csv"
    }

    fn export(&self, rows: &mut dyn Iterator<Item = ExportRow<'_>>, out: &mut dyn Write) -> Result<usize> {
        let mut w = csv::Writer::from_writer(out);
        w.write_record([
            "Timestamp",
            "Level",
            "Instance",
            "Source",
            "Line",
            "Message",
            "Exception",
            "Properties",
        ])?;
        let mut n = 0;
        for row in rows {
            let r = &*row.record;
            w.write_record([
                iso(r.ts).as_str(),
                r.level.as_str(),
                &row.group,
                row.source_name,
                &r.line.to_string(),
                &r.message,
                r.exception.as_deref().unwrap_or(""),
                &if r.fields.is_empty() {
                    String::new()
                } else {
                    Value::Object(r.fields.clone()).to_string()
                },
            ])?;
            n += 1;
        }
        w.flush()?;
        Ok(n)
    }
}

pub use debrief_plugin_api::clef::{clef_value, ClefFileSink, EventSink};

/// The text of a table's cell. An empty cell has none.
pub fn cell(value: &Value) -> Cow<'_, str> {
    match value {
        Value::Null => Cow::Borrowed(""),
        Value::String(text) => Cow::Borrowed(text),
        other => Cow::Owned(other.to_string()),
    }
}

/// Text that a spreadsheet would run as a formula (`=`, `+`, `-`, `@`, a tab or a line break first) gets a `'` in front. So a file that
/// somebody opens never runs something that came from a log line.
pub fn defuse(text: Cow<'_, str>) -> Cow<'_, str> {
    if text.starts_with(['=', '+', '-', '@', '\t', '\r']) {
        Cow::Owned(format!("'{text}"))
    } else {
        text
    }
}

/// Writes a query's table as CSV (RFC 4180), with the names of the columns first. Numbers stay numbers, and no text runs as a formula.
pub fn write_table(columns: &[String], rows: &[Vec<Value>], out: &mut dyn Write) -> Result<()> {
    let mut w = csv::WriterBuilder::new().terminator(csv::Terminator::CRLF).from_writer(out);
    w.write_record(columns.iter().map(|name| defuse(Cow::Borrowed(name.as_str())).into_owned()))?;
    for row in rows {
        w.write_record(row.iter().map(|value| match value {
            Value::Number(_) => cell(value).into_owned(),
            _ => defuse(cell(value)).into_owned(),
        }))?;
    }
    w.flush()?;
    Ok(())
}

/// Serilog compact JSON, one event per line; Debrief, Seq and Serilog tooling
/// read it back with all properties.
pub struct ClefExporter;

impl Exporter for ClefExporter {
    fn id(&self) -> &'static str {
        "clef"
    }

    fn name(&self) -> &'static str {
        "Serilog CLEF (JSON lines)"
    }

    fn extension(&self) -> &'static str {
        "clef"
    }

    fn export(&self, rows: &mut dyn Iterator<Item = ExportRow<'_>>, out: &mut dyn Write) -> Result<usize> {
        let mut n = 0;
        for row in rows {
            serde_json::to_writer(&mut *out, &clef_value(&row.record))?;
            out.write_all(b"\n")?;
            n += 1;
        }
        out.flush()?;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::importers::Importer;
    use crate::model::Level;
    use serde_json::json;

    fn rec() -> Record {
        let mut r = Record::new(7);
        r.ts = Some(1_791_972_000_123);
        r.level = Level::Error;
        r.message = "Order \"88\", failed".into();
        r.template = Some("Order {Id} failed".into());
        r.exception = Some("System.Exception: boom\n   at X()".into());
        r.fields.insert("Id".into(), json!(88));
        r.fields.insert("@odd".into(), json!("x"));
        r
    }

    fn run(e: &dyn Exporter, records: &[Record]) -> (usize, String) {
        let mut out = Vec::new();
        let mut rows = records.iter().map(|r| ExportRow {
            record: std::borrow::Cow::Borrowed(r),
            source_name: "a/b.clef",
            group: "WEB01".into(),
        });
        let n = e.export(&mut rows, &mut out).unwrap();
        (n, String::from_utf8(out).unwrap())
    }

    #[test]
    fn a_table_is_written_for_a_spreadsheet_and_no_text_runs_as_a_formula() {
        let written = |columns: &[&str], rows: &[Vec<Value>]| {
            let mut out = Vec::new();
            let columns: Vec<String> = columns.iter().map(|name| (*name).into()).collect();
            write_table(&columns, rows, &mut out).unwrap();
            String::from_utf8(out).unwrap()
        };
        let rows = [
            vec![json!("x,y"), json!("say \"hi\"")],
            vec![json!("=HYPERLINK(\"x\")"), json!(-5)],
            vec![json!("line\nbreak"), Value::Null],
            vec![json!("-5"), json!(-0.5)],
            vec![json!(true), json!({"a": [1]})],
        ];
        let want = [
            "'@user,n",
            "\"x,y\",\"say \"\"hi\"\"\"",
            "\"'=HYPERLINK(\"\"x\"\")\",-5",
            "\"line\nbreak\",",
            "'-5,-0.5",
            "true,\"{\"\"a\"\":[1]}\"",
            "",
        ];
        assert_eq!(written(&["@user", "n"], &rows), want.join("\r\n"));
        assert_eq!(written(&["n"], &[vec![Value::Null], vec![json!(1)]]), "n\r\n\"\"\r\n1\r\n");
    }

    #[test]
    fn text_that_a_spreadsheet_would_run_gets_a_sign_in_front() {
        for (text, want) in [
            ("=1+1", "'=1+1"),
            ("+1", "'+1"),
            ("-1", "'-1"),
            ("@SUM(A1)", "'@SUM(A1)"),
            ("\t=1", "'\t=1"),
            ("\r=1", "'\r=1"),
            ("plain = 1", "plain = 1"),
            ("", ""),
        ] {
            assert_eq!(defuse(Cow::Borrowed(text)), want);
        }
    }

    #[test]
    fn csv_quotes_and_keeps_properties() {
        let mut info = Record::new(1);
        info.message = "plain".into();
        let (n, text) = run(&CsvExporter, &[rec(), info]);
        assert_eq!(n, 2);
        let mut reader = csv::Reader::from_reader(text.as_bytes());
        let rows: Vec<csv::StringRecord> = reader.records().map(|r| r.unwrap()).collect();
        assert_eq!(&rows[0][0], "2026-10-14T10:00:00.123Z");
        assert_eq!(&rows[0][1], "Error");
        assert_eq!(&rows[0][2], "WEB01");
        assert_eq!(&rows[0][5], "Order \"88\", failed");
        assert!(rows[0][6].contains("   at X()"));
        assert_eq!(serde_json::from_str::<Value>(&rows[0][7]).unwrap()["Id"], 88);
        assert_eq!((&rows[1][0], &rows[1][7]), ("", ""));
        assert_eq!((CsvExporter.id(), CsvExporter.extension()), ("csv", "csv"));
        assert!(CsvExporter.name().contains("CSV"));
    }

    /// A destination that refuses every write (disk full, closed pipe).
    struct Full;
    impl Write for Full {
        fn write(&mut self, _: &[u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other("disk full"))
        }
        fn flush(&mut self) -> std::io::Result<()> {
            Err(std::io::Error::other("disk full"))
        }
    }

    #[test]
    fn write_errors_are_reported_not_swallowed() {
        let mut big = rec();
        big.message = "x".repeat(64 * 1024);
        for e in [&CsvExporter as &dyn Exporter, &ClefExporter] {
            let mut rows = std::iter::once(ExportRow {
                record: std::borrow::Cow::Borrowed(&big),
                source_name: "a.clef",
                group: "WEB01".into(),
            });
            let err = e.export(&mut rows, &mut Full).unwrap_err();
            assert!(format!("{err:#}").contains("disk full"), "{}: {err:#}", e.id());
            // Nothing buffered fails until the final flush.
            let err = e.export(&mut std::iter::empty(), &mut Full).unwrap_err();
            assert!(format!("{err:#}").contains("disk full"), "{}: {err:#}", e.id());
        }
    }

    #[test]
    fn clef_round_trips_through_the_json_importer() {
        let mut info = Record::new(2);
        info.message = "no time".into();
        let (n, text) = run(&ClefExporter, &[rec(), info]);
        assert_eq!(n, 2);
        let lines: Vec<Value> = text.lines().map(|l| serde_json::from_str(l).unwrap()).collect();
        assert_eq!(lines[0]["@t"], "2026-10-14T10:00:00.123Z");
        assert_eq!(lines[0]["@l"], "Error");
        assert_eq!(lines[0]["@mt"], "Order {Id} failed");
        assert_eq!(lines[0]["@@odd"], "x");
        assert!(lines[1].get("@t").is_none() && lines[1].get("@l").is_none());

        let p = crate::profile::CompiledProfile::compile(crate::profile::Profile::default_profile()).unwrap();
        let ctx = crate::importers::ImportCtx {
            profile: &p,
            path: std::path::Path::new("x.clef"),
            file_date: None,
            progress: None,
        };
        let back = crate::importers::JsonImporter.import(&ctx, &text).unwrap();
        let r = &back.records[0];
        assert_eq!(
            (r.ts, r.level, r.message.as_str()),
            (Some(1_791_972_000_123), Level::Error, "Order \"88\", failed")
        );
        assert_eq!(r.fields["Id"], 88);
        assert_eq!(r.fields["@odd"], "x");
        assert_eq!((ClefExporter.id(), ClefExporter.extension()), ("clef", "clef"));
        assert!(ClefExporter.name().contains("CLEF"));
    }
}
