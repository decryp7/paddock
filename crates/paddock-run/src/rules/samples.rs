//! The table of samples (`fixtures/samples.tsv`): every case of the guards that these rules replace, with their answer and ours.

use super::decide;
use super::input::ToolCall;
use serde_json::json;

const TABLE: &str = include_str!("fixtures/samples.tsv");

/// The rules of the table that are not built yet; empty when this work is done.
const NOT_BUILT: &[&str] = &[
    "no-foreign-containers",
    "no-foreign-kill",
    "no-local-installs",
    "no-hook-bypass",
    "no-protected-config",
    "no-main-checkout-writes",
    "no-loose-scratch-files",
    "no-loose-cd",
    "no-loose-push",
];

/// How many different commands the tests of the seven old guards refused.
const REFUSED_BEFORE: usize = 308;

struct Sample {
    now: &'static str,
    before: &'static str,
    agent: bool,
    folder: String,
    tool: &'static str,
    text: String,
    why: &'static str,
}

/// The places the table names.
fn places(text: &str) -> String {
    [
        ("{MAIN}", "/repo/main"),
        ("{main}", "/REPO/MAIN"),
        ("{WT}", "/repo/dev/wt/own"),
        ("{OTHER}", "/repo/dev/wt/other"),
        ("{DEV}", "/repo/dev"),
        ("{ELSE}", "/else"),
        ("{NOREPO}", "/norepo"),
        ("{SCRATCH-TMP}", "/tmp/claude-1/p/s/scratchpad"),
        ("{SCRATCH}", "/private/tmp/claude-1/p/s/scratchpad"),
    ]
    .iter()
    .fold(text.to_string(), |t, (name, place)| t.replace(name, place))
}

fn unescape(text: &str) -> String {
    let mut out = String::new();
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        match (c, c == '\\') {
            (_, true) => out.push(match chars.next() {
                Some('n') => '\n',
                Some('t') => '\t',
                other => other.unwrap_or('\\'),
            }),
            (c, false) => out.push(c),
        }
    }
    out
}

fn samples() -> Vec<Sample> {
    TABLE
        .lines()
        .filter(|l| !l.is_empty() && !l.starts_with('#'))
        .map(|line| {
            let cols: Vec<&'static str> = line.split('\t').collect();
            let (now, before, who, folder, tool, text) = match cols[..] {
                [a, b, c, d, e, f] | [a, b, c, d, e, f, _] => (a, b, c, d, e, f),
                _ => panic!("a row has six columns or seven: {line}"),
            };
            assert!(matches!(who, "main" | "sub"), "{line}");
            Sample {
                now,
                before,
                agent: who == "sub",
                folder: places(folder),
                tool,
                text: places(&unescape(text)),
                why: cols.get(6).copied().unwrap_or(""),
            }
        })
        .collect()
}

/// The id of the rule that refuses the sample, `-` when none does.
fn answer(s: &Sample) -> String {
    let field = match s.tool {
        "Bash" => "command",
        "NotebookEdit" => "notebook_path",
        _ => "file_path",
    };
    let mut call = json!({"tool_name": s.tool, "cwd": s.folder, "tool_input": {field: s.text}});
    if s.agent {
        call["agent_id"] = json!("a1");
    }
    let call = ToolCall::parse(&call.to_string()).unwrap();
    decide(&call, &[])
        .denial
        .map_or("-".to_string(), |d| d.rule.to_string())
}

#[test]
fn every_sample_gets_its_answer() {
    let mut wrong = Vec::new();
    for s in samples().iter().filter(|s| !NOT_BUILT.contains(&s.now)) {
        let got = answer(s);
        if got != s.now {
            wrong.push(format!(
                "{} instead of {} (before: {}): {:?}",
                got, s.now, s.before, s.text
            ));
        }
    }
    assert!(
        wrong.is_empty(),
        "{} wrong\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}

/// Every case of the old guards that they refused stands in the table (counted when their tests were read out), and where our answer is
/// another one than theirs the row says why.
#[test]
fn no_refusal_of_the_old_guards_is_missing_and_every_difference_has_its_reason() {
    let all = samples();
    let refused = |s: &&Sample| !matches!(s.before, "-" | "new") && !s.before.starts_with("warn:");
    assert_eq!(all.iter().filter(refused).count(), REFUSED_BEFORE);
    let silent: Vec<&str> = all
        .iter()
        .filter(|s| s.before != "new" && refused(s) != (s.now != "-") && s.why.is_empty())
        .map(|s| s.text.as_str())
        .collect();
    assert!(silent.is_empty(), "no reason: {silent:#?}");
}
