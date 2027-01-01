//! This repository's command rules (`.agent-commands.toml`) on one table of samples (`fixtures/command-rules/samples.tsv`): every case of the
//! seven older guards that they replaced, with that guard's answer and ours, and samples of our own.
#![allow(clippy::unwrap_used)]

use paddock_run::rules::file::Rules;
use paddock_run::rules::input::ToolCall;
use paddock_run::rules::{Place, See, decide};
use serde_json::json;

const TABLE: &str = include_str!("../fixtures/command-rules/samples.tsv");
const RULES: &str = include_str!("../../../../.agent-commands.toml");

/// How many different commands the seven old guards refused: the cases of their tests, and a sample for each branch of their code.
const REFUSED_BEFORE: usize = 944;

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

/// The machine of the samples.
struct Machine;

impl See for Machine {
    fn var(&self, name: &str) -> Option<String> {
        (name == "HOME").then(|| "/home/me".into())
    }

    /// The disk does not tell capital letters apart, as on a Mac.
    fn checkout(&self, folder: &str) -> Result<Option<Place>, String> {
        let folder = format!("{}/", folder.to_lowercase());
        let roots = ["/repo/main", "/repo/dev/wt/own", "/repo/dev/wt/other", "/else"];
        let root = roots.iter().find(|r| folder.starts_with(&format!("{r}/")));
        Ok(root.map(|root| Place {
            root: root.to_string(),
            main: *root == roots[0],
            ours: *root != "/else",
        }))
    }

    /// The folders that agents made for themselves.
    fn is_folder(&self, path: &str) -> bool {
        path.ends_with("/mine")
    }

    /// The agent's own processes: 4242 works in its worktree, 4343 in the main checkout.
    fn process(&self, pid: u32, root: &str) -> Result<(), String> {
        match (pid, root) {
            (4242, "/repo/dev/wt/own") | (4343, "/repo/main") => Ok(()),
            _ => Err(format!("no process {pid} is found")),
        }
    }

    fn is_macos(&self) -> bool {
        true
    }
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
fn answer(s: &Sample, rules: &Rules) -> String {
    let field = match s.tool {
        "Bash" | "Monitor" => "command",
        "NotebookEdit" => "notebook_path",
        _ => "file_path",
    };
    let mut call = json!({"tool_name": s.tool, "cwd": s.folder, "tool_input": {field: s.text}});
    if s.agent {
        call["agent_id"] = json!("a1");
    }
    let call = ToolCall::parse(&call.to_string()).unwrap();
    decide(&call, rules, &Machine).map_or("-".into(), |d| d.rule)
}

#[test]
fn every_sample_gets_its_answer() {
    let rules = Rules::parse(RULES).unwrap();
    let mut wrong = Vec::new();
    for s in samples() {
        let got = answer(&s, &rules);
        if got != s.now {
            wrong.push(format!("{} instead of {} (before: {}): {:?}", got, s.now, s.before, s.text));
        }
    }
    assert!(wrong.is_empty(), "{} wrong\n{}", wrong.len(), wrong.join("\n"));
}

/// A list in braces is no folder that the line shows; the refusal says what to write in its place.
#[test]
fn a_loop_over_braces_is_refused_with_the_way_to_write_it() {
    let line = "for w in /repo/dev/wt/{own,other}; do git -C $w commit -m a; done";
    let call = json!({"tool_name": "Bash", "agent_id": "a1", "cwd": "/repo/dev/wt/own", "tool_input": {"command": line}});
    let call = ToolCall::parse(&call.to_string()).unwrap();
    let said = decide(&call, &Rules::parse(RULES).unwrap(), &Machine).unwrap().reason;
    assert!(said.contains("write the folders out"), "{said}");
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

/// What passes now and was refused before was tried in one form only, twice, and another form of it did harm (`./dev throttle rustup
/// update`, `pkill foo -P $$`). So the rows right below such a sample hold its variants: other word order, a second option, joined letters.
#[test]
fn a_sample_that_passes_now_and_was_refused_before_has_its_variants_beside_it() {
    let all = samples();
    let mut seen = 0;
    for (k, s) in all.iter().enumerate() {
        if s.now != "-" || matches!(s.before, "-" | "new") || s.before.starts_with("warn:") {
            continue;
        }
        seen += 1;
        let below = &all[k + 1..];
        let variants = below.iter().take_while(|v| v.before == "new");
        assert!(variants.count() >= 3, "write at least 3 variants below {:?}", s.text);
        assert!(
            below.iter().take(5).any(|v| v.now != "-"),
            "none of its variants is refused: {:?}",
            s.text
        );
    }
    assert!(seen > 0, "no sample was looked at");
}

/// No rule stands in the file without a sample that needs it.
#[test]
fn without_any_one_rule_the_table_has_a_wrong_answer() {
    let (tools, rules) = RULES.split_at(RULES.find("[[rule]]").unwrap());
    let rules: Vec<&str> = rules.split("[[rule]]").skip(1).collect();
    let all = samples();
    for (n, gone) in rules.iter().enumerate() {
        let mut text = tools.to_string();
        for (_, rule) in rules.iter().enumerate().filter(|(k, _)| *k != n) {
            text += &format!("[[rule]]{rule}");
        }
        let less = Rules::parse(&text).unwrap();
        let wrong = all.iter().any(|s| answer(s, &less) != s.now);
        assert!(wrong, "no sample needs this rule:{gone}");
    }
}
