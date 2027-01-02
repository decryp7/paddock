//! What the store has counted of each segment (the tables `counts` and `writers`, [`crate::counts`]). Whoever reads them asks
//! here, so their form can change in one place; the writer fills them.

use crate::counts::STEPS;

/// What a reader wants to know. Lists are written as SQL: `1, 2` or `'a', 'b'`.
pub(crate) enum Ask<'a> {
    /// `(minute, events)` of all timed events, in time order.
    PerMinute,
    /// How many events for which `condition` holds have no time; both as in [`Ask::PerWriter`].
    WithoutTime { key: &'a str, condition: &'a str },
    /// The distinct `file` of each segment with events of these sources.
    FilesOf { sources: &'a str },
    /// `(file, first time, last time, number of sources, the first `most` sources)` of these segments.
    PerFile { files: &'a str, most: usize },
    /// `columns` of the timed events, counted in the coarsest kept steps that `seconds` is a whole number of (`None`: of any).
    /// In `columns` and `condition`, `c.n` events begin at the second `c.at`, with the level `c.level`, and are of the writer
    /// `w`: its lane `w.k` (`key`, SQL over an event `e` of the source `s`), `w.source`, `w.first` and `w.last`.
    PerWriter {
        key: &'a str,
        seconds: Option<u64>,
        columns: &'a str,
        condition: &'a str,
    },
    /// `(lane, source, first time)` of the writers for which `condition` holds, as in [`Ask::PerWriter`].
    SourcesOf { key: &'a str, condition: &'a str },
}

/// Each writer of a source that is ready, with its lane. Whoever joins it to the counts has it made first (`MATERIALIZED`): else
/// DuckDB works the lane out behind the join, once for each count.
fn writers(key: &str) -> String {
    format!(
        "(SELECT e.file, e.number, e.source, e.first, e.last, ({key}) AS k
          FROM (SELECT file, number, source, first, last, who AS extra FROM writers) e JOIN sources s ON s.id = e.source WHERE s.ready)"
    )
}

/// The step to read of the segment `g`: the coarsest that is kept and that `seconds` is a whole number of.
fn step(seconds: Option<u64>) -> String {
    let fits = STEPS
        .iter()
        .enumerate()
        .skip(1)
        .rev()
        .filter(|(_, step)| seconds.is_none_or(|s| s % u64::from(**step) == 0));
    let cases: String = fits
        .map(|(i, step)| format!("WHEN (g.steps & {}) <> 0 THEN {step} ", 1 << i))
        .collect();
    match cases.is_empty() {
        true => STEPS[0].to_string(),
        false => format!("CASE {cases}ELSE {} END", STEPS[0]),
    }
}

/// The statement that answers `ask`.
pub(crate) fn sql(ask: &Ask) -> String {
    let counts = |key: &str, seconds: Option<u64>, columns: &str, condition: &str| {
        format!(
            "WITH w AS MATERIALIZED {} SELECT {columns} FROM (SELECT c.file, c.writer, c.time * c.step AS at, c.level, c.n
               FROM counts c JOIN segments g ON g.file = c.file WHERE c.time IS NOT NULL AND c.step = {}) c
             JOIN w ON w.file = c.file AND w.number = c.writer WHERE {condition}",
            writers(key),
            step(seconds)
        )
    };
    match ask {
        Ask::PerMinute => counts(
            "''",
            Some(60),
            "CAST(floor(c.at / 60) AS BIGINT) AS minute, sum(c.n)::UBIGINT",
            "TRUE GROUP BY minute ORDER BY minute",
        ),
        Ask::WithoutTime { key, condition } => format!(
            "SELECT coalesce(sum(c.n), 0)::UBIGINT FROM counts c JOIN {} w ON w.file = c.file AND w.number = c.writer
             WHERE c.time IS NULL AND {condition}",
            writers(key)
        ),
        Ask::FilesOf { sources } => format!("SELECT DISTINCT file FROM writers WHERE source IN ({sources})"),
        Ask::PerFile { files, most } => format!(
            "SELECT file, min(first), max(last), count(DISTINCT source), list(DISTINCT source ORDER BY source)[1:{most}] \
             FROM writers WHERE file IN ({files}) GROUP BY file"
        ),
        Ask::PerWriter {
            key,
            seconds,
            columns,
            condition,
        } => counts(key, *seconds, columns, condition),
        Ask::SourcesOf { key, condition } => format!(
            "SELECT w.k, w.source, min(w.first) FROM {} w WHERE w.first IS NOT NULL AND {condition} GROUP BY ALL",
            writers(key)
        ),
    }
}
