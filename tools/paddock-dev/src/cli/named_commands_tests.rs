//! Every `./dev` command and flag that our texts name exists (roadmap 1870): messages, help, comments, documents, workflows and scripts. The
//! command line's own definition answers, so there is no list of commands here. A next step that was renamed or deleted years ago reads as
//! well as a right one, and only the person who types it finds out.
//!
//! What it can't see: whether the step helps where it is printed; a name put together at run time; and plain prose without a code span
//! (`./dev starts no tool`), where a word that is no command says nothing. Such mentions are counted, never judged.

use super::Cli;
use clap::CommandFactory;
use std::collections::BTreeSet;
use std::path::Path;

/// Texts that name a command as it was on some day, or that are made up: by the beginning of the path or by a part of it.
const LEFT_OUT: &[(&str, &str)] = &[
    ("CHANGELOG", "what was released, with the names of that day"),
    ("docs/adr/", "decisions, with the names of their day"),
    ("docs/lessons.md", "what happened, with the names of that day"),
    ("docs/benchmarks.md", "the command that was measured"),
    ("docs/performance.md", "the command that was measured"),
    ("docs/plans/", "plans, for commands that aren't built yet or are gone"),
    ("docs/research/", "notes of their day"),
    ("/fixtures/", "recorded logs and samples"),
    ("/golden/", "recorded output"),
    (
        "/tests/",
        "a test's own samples; a message it expects is judged where it is written",
    ),
    ("/test/", "a test's own samples"),
    (".test.", "a test's own samples"),
];

/// The script `./dev`, which answers some options before the tool starts.
const WRAPPER: &str = include_str!("../../../../dev");

/// What ends the text before a command in a shell line.
const BEFORE: &[&str] = &["run:", "&&", "||", ";", "$(", "(", "then", "do", "!", "exec", "if", "$", "--"];

/// One place that names a command.
#[derive(Debug, PartialEq)]
struct Mention {
    line: usize,
    /// What stands behind `./dev`, up to the end of the command.
    text: String,
    /// It stands where a command stands (a code span, a line of a script): a word that is no command is wrong there.
    code: bool,
}

/// What became of one mention.
#[derive(Debug, PartialEq)]
enum Said {
    Right,
    /// Prose, or a placeholder in the place of the command.
    NotDecided,
    Wrong(String),
}

/// The mentions in `text`; `script`: a line that begins with `./dev` is a command there.
fn mentions(text: &str, script: bool) -> Vec<Mention> {
    let mut out = Vec::new();
    for (at, _) in text.match_indices("dev ") {
        let before = &text[..at];
        let (lead, dot) = match before.strip_suffix("./") {
            Some(lead) => (lead, true),
            None => (before, false),
        };
        let line_start = lead.rfind('\n').map_or(0, |n| n + 1);
        let on_line = &lead[line_start..];
        // In a code span only what may stand before a command does: `X=1 ./dev plan`, `eval "$(./dev ...`. A text in backticks (JavaScript) is prose.
        let lead_in = on_line.rsplit('`').next().unwrap_or_default().trim_end();
        let begins = |lead: &str| {
            let last = lead.rsplit(' ').next().unwrap_or_default();
            lead.is_empty() || last.contains('=') || BEFORE.iter().any(|w| last.ends_with(w))
        };
        let span = on_line.matches('`').count() % 2 == 1 && begins(lead_in);
        // `dev plan` without the dot is a command only as the beginning of a code span.
        if !dot && !(span && on_line.ends_with('`')) {
            continue;
        }
        let rest = &text[at + "dev ".len()..];
        let typed = on_line.trim();
        let typed = typed.strip_prefix('-').unwrap_or(typed).trim_start();
        // A code span goes on over a line end, everything else ends there.
        let end = if span {
            rest.find('`').unwrap_or(rest.len())
        } else {
            rest.find(['\n', '"', '`']).unwrap_or(rest.len())
        };
        // A second command, or a remark in brackets, is not part of this one.
        let end = ["./dev", " ("]
            .iter()
            .filter_map(|w| rest[..end].find(w))
            .filter(|at| !rest[*at..].starts_with(" (--"))
            .min()
            .unwrap_or(end);
        let joined: Vec<&str> = rest[..end]
            .lines()
            .take(4)
            .enumerate()
            .map(|(n, l)| {
                if n == 0 {
                    l
                } else {
                    l.trim_start().trim_start_matches(['/', '!', '#', '*', '>'])
                }
            })
            .map(|l| l.trim_end_matches('\\'))
            .collect();
        out.push(Mention {
            line: before.matches('\n').count() + 1,
            text: joined.join(" "),
            code: span || (script && !typed.starts_with('#') && begins(typed)),
        });
    }
    out
}

/// Whether a command that takes the rest of its line as it is knows `option`: its own parser answers. `None`: nobody asked it yet.
fn own_parser(path: &str, words: &[&str], option: &str) -> Option<bool> {
    let line = [option.to_string()];
    let known = |said: Result<(), String>| !matches!(said, Err(why) if why.starts_with("unknown option"));
    match path.trim() {
        "plan" => Some(option == crate::plan_cmd::HASH || known(crate::plan_ci::parse_args(&line).map(|_| ()))),
        "conformance" => Some(known(crate::check::conformance::parse_args(&line).map(|_| ()))),
        "packages publish" => Some(known(crate::packages::rules::parse_args(&line).map(|_| ()))),
        "run" | "throttle" => {
            // `run front install <folder>` and the like have options of their own.
            let first: Vec<&str> = words.iter().copied().take_while(|w| !w.starts_with("--")).collect();
            Some(paddock_run::knows_option(&first, option))
        }
        _ => None,
    }
}

/// Follows one mention through the commands of `root`.
fn judge(root: &clap::Command, m: &Mention) -> Said {
    let mut node = root;
    let mut path = String::new();
    let words: Vec<&str> = m
        .text
        .split(|c: char| c.is_whitespace() || matches!(c, '[' | ']' | '(' | '/' | ','))
        .filter(|w| !w.is_empty())
        .collect();
    // A word may end with the sentence, a quote or a bracket.
    let bare = |w: &str| w.trim_end_matches(|c: char| !c.is_ascii_alphanumeric()).to_string();
    let mut i = 0;
    while let Some(word) = words.get(i) {
        let word = &bare(word);
        let flag = word.strip_prefix("--");
        let next = match flag {
            Some(f) => node.get_subcommands().find(|c| c.get_long_flag() == Some(f)),
            None => node.find_subcommand(word),
        };
        let Some(next) = next else { break };
        node = next;
        path = format!("{path} {word}");
        i += 1;
    }
    let name = |w: &str| {
        !w.is_empty()
            && w.starts_with(|c: char| c.is_ascii_lowercase())
            && w.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-')
    };
    if let Some(word) = words.get(i)
        && node.has_subcommands()
        && node.get_positionals().next().is_none()
        && !word.starts_with('-')
    {
        // `acquire|release|status` names three.
        let word = bare(word);
        return match word.split('|').find(|w| node.find_subcommand(w).is_none()) {
            None => Said::Right,
            Some(w) if (m.code || word.contains('|')) && word.split('|').all(name) => {
                Said::Wrong(format!("`./dev{path}` has no command `{w}`"))
            }
            Some(_) => Said::NotDecided,
        };
    }
    let own = node.get_arguments().any(clap::Arg::is_trailing_var_arg_set);
    for (n, word) in words[i..].iter().enumerate() {
        // Behind these stands another program's command line, or none.
        let after = words[i..].get(n + 1);
        if *word == "--"
            || *word == "&&"
            || word.ends_with(';')
            || (*word == "|" && !after.is_some_and(|w| w.starts_with("--") || w.starts_with('<')))
        {
            break;
        }
        for flag in word.split('|').filter_map(|w| w.strip_prefix("--")) {
            let flag: String = flag.chars().take_while(|c| c.is_ascii_alphanumeric() || *c == '-').collect();
            let has = |a: &clap::Arg| a.get_long() == Some(&flag) || a.get_all_aliases().is_some_and(|all| all.contains(&flag.as_str()));
            let known = flag.is_empty()
                || flag == "help"
                || node.get_arguments().any(has)
                || (path.is_empty()
                    && [format!("${{1:-}}\" = --{flag}"), format!("${{1:-}}\" = \"--{flag}\"")]
                        .iter()
                        .any(|asks| WRAPPER.contains(asks)))
                || own
                    && own_parser(&path, &words[i..], &format!("--{flag}"))
                        .unwrap_or_else(|| panic!("name the parser of `./dev{path}` in own_parser"));
            if !known {
                return Said::Wrong(format!("`./dev{path}` has no `--{flag}`"));
            }
        }
    }
    if words.is_empty() { Said::NotDecided } else { Said::Right }
}

fn root() -> clap::Command {
    let mut root = Cli::command();
    root.build();
    root
}

fn left_out(path: &str) -> bool {
    LEFT_OUT
        .iter()
        .any(|(part, _)| format!("/{path}").contains(part) || path.starts_with(part))
        || paddock_repo_graph::model::os::is_test_file(path)
}

/// The control: what the reader has to see, and what it may not take for a command.
#[test]
fn a_wrong_command_is_found_where_a_command_stands() {
    let root = root();
    let said = |text: &str, script: bool| -> Vec<Said> { mentions(text, script).iter().map(|m| judge(&root, m)).collect() };
    for wrong in [
        "`./dev gates chekc`",
        "`dev gates chekc`",
        "Next: run `./dev plan origin/main --compare`.",
        "`./dev worktree build-dir crates --windows`",
        "`./dev check --pre-push --set all --nope`",
        "`./dev merge\n    /// chekc --range a..b`",
        "`X=1 ./dev frobnicate`",
        "`eval \"$(./dev sccache envv)\"`",
        "`./dev conformance --onyl C1`",
        "`./dev packages publish --dry`",
        "`./dev run --fast -- cargo build`",
        "`./dev run front install <folder> --rule .`",
        "`./dev wait --pid <pid> | --fiel <path>`",
        "`./dev ci slot acquire|relaese`",
        "`./dev --wrapper-hsah`",
        "run ./dev gen check --al now",
    ] {
        assert!(
            matches!(said(wrong, false)[..], [Said::Wrong(_)]),
            "{wrong}: {:?}",
            said(wrong, false)
        );
    }
    for right in [
        "`./dev gates check`",
        "`./dev check --pre-push --set all`",
        "`./dev plan --hash <node>`",
        "`./dev run --name N --stall 30m -- cargo build --nope`",
        "`./dev run front install <folder> --rules .`",
        "`./dev ci slot acquire|release|status`",
        "`./dev land <branch>... | grep --color x`",
        "`./dev --print-binary`",
        "`eval \"$(./dev sccache env)\"`",
        "`./dev disk report`, then",
    ] {
        assert_eq!(said(right, false), [Said::Right], "{right}");
    }
    let line = "./dev gates chekc\n";
    assert!(matches!(said(line, true)[..], [Said::Wrong(_)]), "a line of a script");
    for prose in ["the first ./dev call builds it", "`${x} but ./dev builds it`", "`./dev <command>`"] {
        assert_eq!(said(prose, false), [Said::NotDecided], "{prose}");
    }
    assert_eq!(said("# ./dev builds it\n", true), [Said::NotDecided], "a comment of a script");
    assert_eq!(said("`dev.cmd` and a dev machine", false), [], "no command");
}

#[test]
fn every_dev_command_that_our_texts_name_exists() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let tree = crate::check::tree::Tree::open(&repo);
    let root = root();
    let (mut read, mut right, mut undecided) = (0, 0, 0);
    let (mut commands, mut wrong) = (BTreeSet::new(), Vec::new());
    for path in tree.files().iter().filter(|p| !left_out(p)) {
        let Some(text) = tree.read(path) else { continue };
        if !text.contains("dev ") {
            continue;
        }
        read += 1;
        let text = if path.ends_with(".rs") {
            crate::check::lex::rust::production_lines(&text).join("\n")
        } else {
            text.to_string()
        };
        let script = [".sh", ".yml", ".yaml"].iter().any(|e| path.ends_with(e)) || path == "dev";
        for m in mentions(&text, script) {
            match judge(&root, &m) {
                Said::Right => {
                    right += 1;
                    commands.insert(m.text.split(' ').take(2).collect::<Vec<_>>().join(" "));
                }
                Said::NotDecided => undecided += 1,
                Said::Wrong(why) => wrong.push(format!("{path}:{}: {why}: {}", m.line, m.text.chars().take(80).collect::<String>())),
            }
        }
    }
    // Far fewer would mean that the reader is blind: 681 files, 2,700 mentions and 310 different ones on 29 December 2026.
    assert!(
        read > 400 && right > 1_500 && commands.len() > 200,
        "only {read} files, {right} commands, {} different ones were read",
        commands.len()
    );
    println!(
        "{read} files, {right} right, {undecided} not decided, {} different, {} wrong",
        commands.len(),
        wrong.len()
    );
    assert!(
        wrong.is_empty(),
        "{} of our texts name a command that doesn't exist:\n{}",
        wrong.len(),
        wrong.join("\n")
    );
}
