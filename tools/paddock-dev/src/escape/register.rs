//! The register of the nightlies the escape monitor judged (ADR 0117 D12). Data in `docs/escape-register.toml`, read by [`load`] and
//! [`parse`] (ER-42), written by [`append`] (the one writer). The gate that kept the old planner's rule tables until five clean
//! nightlies were recorded is retired with the tables (user decision 178, 2026-11-30: one planner, the tables deleted now).

use std::path::Path;

/// The register file, relative to the repository root.
pub const FILE: &str = "docs/escape-register.toml";
/// One nightly's outcome.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Row {
    /// The nightly's CI run id.
    pub run: u64,
    /// The date (`YYYY-MM-DD`).
    pub date: String,
    /// The commit it tested.
    pub head: String,
    /// The commits since the previous nightly that it judged.
    pub commits: u64,
    /// The escapes it found.
    pub escapes: u64,
    /// The failures it could not measure.
    pub not_measured: u64,
    /// The commits whose record was missing or unreadable.
    pub unreadable: u64,
}

impl Row {
    /// Clean: no escape, nothing unmeasured, every record read.
    pub fn clean(&self) -> bool {
        self.escapes == 0 && self.not_measured == 0 && self.unreadable == 0
    }
}

/// The register.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Register {
    /// The nightlies, oldest first.
    pub nightly: Vec<Row>,
}

/// The register in `text`. A missing field or a wrong type is an error naming it.
pub fn parse(text: &str) -> Result<Register, String> {
    let v: toml::Table = text.parse().map_err(|e| format!("{FILE}: {e}"))?;
    let err = |m: &str| format!("{FILE}: {m}");
    let mut nightly = Vec::new();
    for n in v.get("nightly").and_then(|t| t.as_array()).into_iter().flatten() {
        let num = |k: &str| {
            n.get(k)
                .and_then(|x| x.as_integer())
                .and_then(|x| u64::try_from(x).ok())
                .ok_or_else(|| err(&format!("a [[nightly]] has no count {k}")))
        };
        let text = |k: &str| {
            n.get(k)
                .and_then(|x| x.as_str())
                .map(str::to_string)
                .ok_or_else(|| err(&format!("a [[nightly]] has no {k}")))
        };
        nightly.push(Row {
            run: num("run")?,
            date: text("date")?,
            head: text("head")?,
            commits: num("commits")?,
            escapes: num("escapes")?,
            not_measured: num("not_measured")?,
            unreadable: num("unreadable")?,
        });
    }
    Ok(Register { nightly })
}

/// The register of a checkout.
pub fn load(root: &Path) -> Result<Register, String> {
    match std::fs::read_to_string(root.join(FILE)) {
        Ok(t) => parse(&t),
        Err(e) => Err(format!("{FILE} cannot be read: {e}")),
    }
}

/// The nightlies at the end of the register that are clean in an unbroken run: an escape, an unmeasured failure or an unreadable
/// record starts the count again.
pub fn consecutive_clean(r: &Register) -> usize {
    r.nightly.iter().rev().take_while(|n| n.clean()).count()
}

/// The text of a row to append to the register file.
pub fn row_text(r: &Row) -> String {
    format!(
        "\n[[nightly]]\nrun = {}\ndate = \"{}\"\nhead = \"{}\"\ncommits = {}\nescapes = {}\nnot_measured = {}\nunreadable = {}\n",
        r.run, r.date, r.head, r.commits, r.escapes, r.not_measured, r.unreadable
    )
}

/// The one writer: appends a row to the register file. A run already recorded is refused (a nightly counts once).
pub fn append(root: &Path, row: &Row) -> Result<(), String> {
    use std::io::Write;
    let reg = load(root)?;
    if reg.nightly.iter().any(|n| n.run == row.run) {
        return Err(format!("run {} is already in {FILE}", row.run));
    }
    if row.date.len() != 10 || !row.date.bytes().all(|b| b.is_ascii_digit() || b == b'-') || row.head.contains(['"', '\n']) {
        return Err(format!("the row for run {} has a bad date or head", row.run));
    }
    let mut f = std::fs::OpenOptions::new()
        .append(true)
        .open(root.join(FILE))
        .map_err(|e| format!("{FILE} cannot be opened: {e}"))?;
    f.write_all(row_text(row).as_bytes())
        .map_err(|e| format!("{FILE} cannot be written: {e}"))
}
