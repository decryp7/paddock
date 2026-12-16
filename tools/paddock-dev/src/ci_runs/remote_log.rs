// ci-runs-reader: the first-week log of remote gate rows: every verdict beside the local one of the same tree
//! The measuring week of remote gate rows (user answers 2026-12-16, docs/plans/remote-gate-rows.md): every verdict a row came to, where it
//! ran and how long it took, appended to `<state>/remote-rows.tsv`. A remote row and a later local (or CI) row of the same commit sit side
//! by side, and [`disagreements`] reads them with [`super::remote_rows::disagrees`]: a remote pass against a later red, or a remote red
//! against a later green, is a P1 and switches `remote` off in `docs/gate-rows.toml`. Pure: the caller appends and reads the file.

use super::remote_rows::{Verdict, disagrees};

/// The header line of a new log.
pub const HEADER: &str = "sha\trow\twhere\trun\tverdict\tseconds\twhy";

/// One logged verdict.
#[derive(Debug, Clone, PartialEq)]
pub struct Entry {
    /// The commit judged.
    pub sha: String,
    /// The row id.
    pub row: String,
    /// `remote` or `local`.
    pub place: String,
    /// The run id of a remote row, `-` for a local one.
    pub run: String,
    /// The verdict.
    pub verdict: Verdict,
    /// Seconds the row took.
    pub seconds: f64,
}

fn clean(s: &str) -> String {
    s.replace(['\t', '\n', '\r'], " ")
}

/// The line for `e`.
pub fn line(e: &Entry) -> String {
    let (word, why) = match &e.verdict {
        Verdict::Passed => ("passed", String::new()),
        Verdict::Failed(w) => ("failed", clean(w)),
        Verdict::NotMeasured(w) => ("not measured", clean(w)),
    };
    format!(
        "{}\t{}\t{}\t{}\t{word}\t{:.1}\t{why}",
        e.sha,
        clean(&e.row),
        e.place,
        e.run,
        e.seconds
    )
}

/// The entries of a log; a line that is not whole is skipped (the header included).
pub fn parse(text: &str) -> Vec<Entry> {
    text.lines()
        .filter_map(|l| {
            let f: Vec<&str> = l.splitn(7, '\t').collect();
            if f.len() < 6 || f[0] == "sha" {
                return None;
            }
            let why = f.get(6).copied().unwrap_or("").to_string();
            let verdict = match f[4] {
                "passed" => Verdict::Passed,
                "failed" => Verdict::Failed(why),
                "not measured" => Verdict::NotMeasured(why),
                _ => return None,
            };
            Some(Entry {
                sha: f[0].to_string(),
                row: f[1].to_string(),
                place: f[2].to_string(),
                run: f[3].to_string(),
                verdict,
                seconds: f[5].parse().ok()?,
            })
        })
        .collect()
}

/// The `(sha, row)` pairs where a remote verdict and a local verdict of the same commit and row disagree. A row seen on one side only,
/// or not measured on either, agrees with nothing and disagrees with nothing.
pub fn disagreements(entries: &[Entry]) -> Vec<(String, String)> {
    let mut out: Vec<(String, String)> = Vec::new();
    for r in entries.iter().filter(|e| e.place == "remote") {
        for l in entries.iter().filter(|e| e.place == "local" && e.sha == r.sha && e.row == r.row) {
            let later_passed = matches!(l.verdict, Verdict::Passed);
            let later_failed = matches!(l.verdict, Verdict::Failed(_));
            let pair = (r.sha.clone(), r.row.clone());
            if disagrees(&r.verdict, later_passed, later_failed) && !out.contains(&pair) {
                out.push(pair);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(place: &str, v: Verdict) -> Entry {
        Entry {
            sha: "abc".into(),
            row: "tests crates".into(),
            place: place.into(),
            run: if place == "remote" { "9".into() } else { "-".into() },
            verdict: v,
            seconds: 12.34,
        }
    }

    #[test]
    fn a_line_round_trips_and_a_torn_line_is_skipped() {
        let a = e("remote", Verdict::Failed("a\ttest".into()));
        let text = format!("{HEADER}\n{}\ntorn\tline\n", line(&a));
        let got = parse(&text);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].verdict, Verdict::Failed("a test".into()));
        assert_eq!(got[0].seconds, 12.3);
    }

    #[test]
    fn positive_control_a_remote_pass_against_a_local_red_is_found_and_matches_are_not() {
        let log = [e("remote", Verdict::Passed), e("local", Verdict::Failed("x".into()))];
        assert_eq!(disagreements(&log), vec![("abc".to_string(), "tests crates".to_string())]);
        let log = [e("remote", Verdict::Passed), e("local", Verdict::Passed)];
        assert!(disagreements(&log).is_empty());
        let log = [
            e("remote", Verdict::NotMeasured("yielded".into())),
            e("local", Verdict::Failed("x".into())),
        ];
        assert!(disagreements(&log).is_empty());
        assert!(disagreements(&[e("remote", Verdict::Passed)]).is_empty());
    }
}
