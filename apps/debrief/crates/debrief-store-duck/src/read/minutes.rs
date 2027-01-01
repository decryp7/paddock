//! The events per minute, level and source of each segment (the table `histogram`). Whoever reads the table asks here, so its
//! form can change in one place; the writer fills it (`writer.rs`) and a removed project empties it.

/// What a reader wants to know. Lists are written as SQL: `1, 2` or `'a', 'b'`.
pub(crate) enum Ask<'a> {
    /// `(minute, events)` of all timed events, in time order.
    PerMinute,
    /// The distinct `file` of each segment with events of these sources.
    FilesOf { sources: &'a str },
    /// `(file, first minute, last minute, number of sources, the first `most` sources)` of these segments.
    PerFile { files: &'a str, most: usize },
    /// `(NULL, source, minute, level, events)` where `condition` holds; the table's name in it is `h`.
    PerSource { condition: &'a str },
}

/// The statement that answers `ask`.
pub(crate) fn sql(ask: &Ask) -> String {
    match ask {
        Ask::PerMinute => "SELECT minute, sum(n) FROM histogram WHERE minute IS NOT NULL AND source IN (SELECT id FROM sources WHERE ready) GROUP BY minute ORDER BY minute".into(),
        Ask::FilesOf { sources } => format!("SELECT DISTINCT file FROM histogram WHERE source IN ({sources})"),
        Ask::PerFile { files, most } => format!(
            "SELECT file, min(minute), max(minute), count(DISTINCT source), list(DISTINCT source ORDER BY source)[1:{most}] \
             FROM histogram WHERE file IN ({files}) GROUP BY file"
        ),
        Ask::PerSource { condition } => {
            format!("SELECT NULL::VARCHAR, h.source, h.minute, h.level, sum(h.n) FROM histogram h WHERE {condition} GROUP BY ALL")
        }
    }
}
