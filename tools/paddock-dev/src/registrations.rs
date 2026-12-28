//! `./dev check registrations` (user decision 400): what a new module or setting still lacks, in ONE list. The guards that hold the
//! registrations (C175, the settings declaration; C178, the layer table; the sorted declaration table) are separate checks and tests, so a
//! change used to fail one, then the next, one push at a time. This reads all of them at once, through the checks' own code (C175 and C178
//! over the tree, the table's order from the compiled declaration), and names for each gap the register, the place and the writer
//! (`./dev new module|setting`). C171 (a JavaScript check of test paths) stays in the conformance row: it cannot run in this process.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use crate::check::{self, RunOptions, config::Config};
use paddock_cli::{CliError, Exit, Report};
use serde_json::json;
use std::path::PathBuf;

/// One missing or wrong registration.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Missing {
    /// The register or guard that reports it.
    pub register: String,
    /// `file:line`.
    pub place: String,
    /// What is missing.
    pub what: String,
    /// The writer or fix.
    pub next: String,
}

/// The names of the declaration table that are out of order or repeated (the sorted-table test's condition), as `(name, why)`.
pub fn table_order(names: &[&str]) -> Vec<(String, &'static str)> {
    let mut out = vec![];
    for w in names.windows(2) {
        if w[0] == w[1] {
            out.push((w[1].to_string(), "is declared twice"));
        } else if w[0] > w[1] {
            out.push((
                w[1].to_string(),
                "is out of name order (the table is searched, so it must be sorted)",
            ));
        }
    }
    out
}

/// The one list: the findings of C175 and C178 over `root`, then the declaration table's order.
pub fn missing(root: PathBuf, names: &[&str]) -> Result<Vec<Missing>, CliError> {
    let options = RunOptions {
        root,
        config: Config::bare("paddock"),
        scope: None,
        only: Some(vec!["C175".into(), "C178".into()]),
        files: None,
        today: check::today_utc(),
        base_ref: None,
        ci: None,
        main_run: false,
    };
    let run = check::run_checks(&options, &check::registry())
        .map_err(|e| CliError::failure(format!("::error::check registrations: {e:?}. Next step: fix the checks' registry.")))?;
    let mut out: Vec<Missing> = run
        .findings
        .iter()
        .map(|f| Missing {
            register: match f.check.as_str() {
                "C175" => "C175 settings declaration".into(),
                "C178" => "C178 layers.toml".into(),
                other => other.into(),
            },
            place: format!("{}:{}", f.file, f.line),
            what: f.message.clone(),
            next: f.fix.clone(),
        })
        .collect();
    out.extend(table_order(names).into_iter().map(|(n, why)| Missing {
        register: "declared table".into(),
        place: crate::scaffold::DECLARED.into(),
        what: format!("{n} {why}"),
        next: "Move the row (and its constant) into name order, or remove the repeat; `./dev new setting` inserts in order.".into(),
    }));
    Ok(out)
}

/// `./dev check registrations`.
pub fn command(root: Option<PathBuf>) -> Result<Report, CliError> {
    let root = crate::repo_root::repo_root(root.as_deref())?;
    let names: Vec<&str> = paddock_ci_config::settings::declared::DECLARED.iter().map(|d| d.name).collect();
    let all = missing(root, &names)?;
    if all.is_empty() {
        return Ok(Report::new(
            json!({ "missing": [] }),
            "every registration is in place (C175, C178, the declaration table's order)",
        ));
    }
    let lines: Vec<String> = all
        .iter()
        .map(|m| format!("{}: {}: {}\n    next: {}", m.register, m.place, m.what, m.next))
        .collect();
    let json = all
        .iter()
        .map(|m| json!({ "register": m.register, "place": m.place, "what": m.what, "next": m.next }))
        .collect::<Vec<_>>();
    Ok(Report::new(
        json!({ "missing": json }),
        format!("{} registration(s) missing:\n{}", all.len(), lines.join("\n")),
    )
    .with_exit(Exit::Findings))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_table_order_names_every_out_of_place_and_repeated_name() {
        assert!(table_order(&["A", "B", "C"]).is_empty());
        let got = table_order(&["B", "A", "A", "C"]);
        assert_eq!(got.len(), 2);
        assert_eq!(got[0].0, "A");
        assert!(got[1].1.contains("twice"));
    }

    /// One tree that is wrong in two registers is reported once, together: a module the layer table lacks (C178) and a table out of order.
    #[test]
    fn two_gaps_in_two_registers_come_back_in_one_list() {
        let d = tempfile::tempdir().unwrap();
        let put = |rel: &str, t: &str| {
            let p = d.path().join(rel);
            std::fs::create_dir_all(p.parent().unwrap()).unwrap();
            std::fs::write(p, t).unwrap();
        };
        put(
            "tools/paddock-dev/layers.toml",
            "[[layer]]\nname = \"core\"\nmodules = [\n    \"a\",\n]\n",
        );
        put("tools/paddock-dev/src/a.rs", "//! a\n");
        put("tools/paddock-dev/src/b.rs", "//! b\n");
        let all = missing(d.path().into(), &["PADDOCK_B", "PADDOCK_A"]).unwrap();
        let registers: Vec<&str> = all.iter().map(|m| m.register.as_str()).collect();
        assert!(registers.contains(&"C178 layers.toml"), "{all:?}");
        assert!(registers.contains(&"declared table"), "{all:?}");
        assert!(all.iter().any(|m| m.what.contains('b')), "the unlisted module is named: {all:?}");
    }
}
