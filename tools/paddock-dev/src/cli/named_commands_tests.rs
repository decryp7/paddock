//! Every `./dev` command and flag that our texts name exists (roadmap 1870): messages, help, comments, documents, workflows and scripts. The
//! command line's own definition answers, so there is no list of commands here. A next step that was renamed or deleted years ago reads as
//! well as a right one, and only the person who types it finds out.
//!
//! What it can't see: whether the step helps where it is printed; a name put together at run time; and a wrong first word in prose,
//! outside a code span and a line of a script (`run ./dev frobnicate`): `./dev starts no tool` reads the same. Such mentions are counted, never
//! judged. Behind a known group (`./dev worktree reday`) a wrong word is found in prose too.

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

/// Where a line that begins with `./dev` is a command.
#[derive(Clone, Copy, PartialEq)]
enum Kind {
    /// Nowhere: source code, configuration.
    Text,
    /// In a fenced block.
    Document,
    /// Everywhere.
    Script,
}

impl Kind {
    fn of(path: &str, text: &str) -> Kind {
        let shell = text.lines().next().is_some_and(|l| l.starts_with("#!") && l.ends_with("sh"));
        if shell || [".sh", ".yml", ".yaml"].iter().any(|e| path.ends_with(e)) {
            Kind::Script
        } else if path.ends_with(".md") {
            Kind::Document
        } else {
            Kind::Text
        }
    }
}

/// `text` with `<value>` for each quoted part, up to a quote or a bracket that was opened before it.
fn one_command(text: &str) -> String {
    let (mut out, mut rest, mut open) = (String::new(), text, 0);
    while let Some(at) = rest.find(['"', '\'', '(', ')']) {
        let (before, sign) = (&rest[..at], rest.as_bytes()[at]);
        out.push_str(before.trim_end_matches('\\'));
        rest = &rest[at + 1..];
        match sign {
            b'(' => {
                open += 1;
                out.push('(');
            }
            b')' if open == 0 => return out,
            b')' => {
                open -= 1;
                out.push(')');
            }
            // The apostrophe of a word.
            b'\'' if !before.is_empty() && !before.ends_with([' ', '=']) => out.push('\''),
            quote => match rest.find(quote as char) {
                Some(end) => {
                    out.push_str("<value>");
                    rest = &rest[end + 1..];
                }
                None => return out,
            },
        }
    }
    out + rest
}

/// How a script names the tool in quotes: a path or a variable (`"$root/dev"`, `"$dev"`), the variable of a CI job, the arrays of the cache script and of two
/// actions. With each stands what comes before it.
const QUOTED: &[(&str, &[&str])] = &[
    ("dev\" ", &["/", "$"]),
    ("PADDOCK_DEV\" ", &["$"]),
    ("PADDOCK_DEV}\" ", &["${"]),
    ("dev[@]}\" ", &["${"]),
    ("DEVCMD[@]}\" ", &["${"]),
];

/// The mentions in `text`.
fn mentions(text: &str, kind: Kind) -> Vec<Mention> {
    let mut out = Vec::new();
    let begins = |lead: &str| {
        let last = lead.trim_end().rsplit(' ').next().unwrap_or_default();
        last.is_empty() || last.contains('=') || BEFORE.iter().any(|w| last.ends_with(w))
    };
    let plain = text.match_indices("dev ").map(|(at, found)| (at, found, &[][..]));
    // Only in scripts.
    let quoted = QUOTED
        .iter()
        .filter(|_| kind == Kind::Script)
        .flat_map(|(name, after)| text.match_indices(name).map(move |(at, found)| (at, found, *after)));
    for (at, found, after) in plain.chain(quoted) {
        let before = &text[..at];
        let on_line = &before[before.rfind('\n').map_or(0, |n| n + 1)..];
        let rest = &text[at + found.len()..];
        let (span, line) = if !after.is_empty() {
            if !after.iter().any(|sign| on_line.ends_with(sign)) {
                continue;
            }
            let lead = on_line.rsplit_once('"').map_or("", |(lead, _)| lead).trim_end();
            (false, lead.strip_suffix("bash").unwrap_or(lead))
        } else {
            let lead = on_line.strip_suffix("./");
            // In a code span only what may stand before a command does: `X=1 ./dev plan`, `eval "$(./dev ...`. A text in backticks (JavaScript) is prose.
            let on_line = lead.unwrap_or(on_line);
            let span = on_line.matches('`').count() % 2 == 1 && begins(on_line.rsplit('`').next().unwrap_or_default());
            // `dev plan` without the dot is a command only as the beginning of a code span.
            if lead.is_none() && !(span && on_line.ends_with('`')) {
                continue;
            }
            (span, on_line)
        };
        let typed = line.trim_start();
        let typed = typed.strip_prefix('-').unwrap_or(typed).trim_start();
        let here = match kind {
            Kind::Text => false,
            Kind::Document => before.lines().filter(|l| l.trim_start().starts_with("```")).count() % 2 == 1,
            Kind::Script => true,
        };
        let code = span || (here && !typed.starts_with('#') && begins(typed));
        // A code span goes on over a line end, a command of a script behind a `\`; everything else ends there.
        let end = if span {
            rest.find('`').unwrap_or(rest.len())
        } else if code {
            rest.match_indices('\n')
                .map(|(at, _)| at)
                .find(|at| !rest[..*at].ends_with('\\'))
                .unwrap_or(rest.len())
        } else {
            rest.find(['\n', '"', '`']).unwrap_or(rest.len())
        };
        // A second command, or a remark, is not part of this one.
        let end = ["./dev", " (", " # "]
            .iter()
            .filter_map(|w| rest[..end].find(w))
            .filter(|at| !rest[*at..].starts_with(" (--"))
            .min()
            .unwrap_or(end);
        let joined: Vec<&str> = rest[..end]
            .lines()
            .take(if span { 4 } else { usize::MAX })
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
            text: one_command(&joined.join(" ")),
            code,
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
        "conformance" if words.first() == Some(&"commit-lint") => Some(crate::check::commit_lint::knows_option(option)),
        "conformance" => Some(known(crate::check::conformance::parse_args(&line).map(|_| ()))),
        "packages publish" => Some(known(crate::packages::rules::parse_args(&line).map(|_| ()))),
        "run" | "throttle" => {
            // `run front install <folder>` and the like have options of their own.
            let first: Vec<&str> = words.iter().copied().take_while(|w| !w.starts_with("--")).collect();
            Some(paddock_run::knows_option(&first, option))
        }
        "ci isolation" if words.first() == Some(&"remove-named") => Some(crate::ci_isolation::remove_named::knows_option(option)),
        _ => None,
    }
}

/// Follows one mention through the commands of `root`.
fn judge(root: &clap::Command, m: &Mention) -> Said {
    let mut node = root;
    let mut path = String::new();
    // `[names]` stands for a word of the person's own; `[--all]` and `[add|drop]` name something.
    let mut text = String::new();
    for (n, part) in m.text.split('[').enumerate() {
        match part.split_once(']') {
            Some((own, after)) if n > 0 && !own.contains("--") && !own.contains('|') => text.push_str(after),
            _ => text.push_str(&format!(" {part}")),
        }
    }
    // A comma ends what the words before it name.
    let text = text.replace(',', " , ");
    let words: Vec<&str> = text
        .split(|c: char| c.is_whitespace() || matches!(c, ']' | '(' | '/'))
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
        // "... ./dev worktree: then" is over; in a command the sign belongs to the text around it.
        if !m.code && words[i - 1].ends_with([':', '.', ';', ')']) {
            return Said::Right;
        }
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
            Some(w) if (m.code || !path.is_empty() || word.contains('|')) && word.split('|').all(name) => {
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
            || *word == "||"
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
    let said = |text: &str, kind: Kind| -> Vec<Said> { mentions(text, kind).iter().map(|m| judge(&root, m)).collect() };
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
        "`./dev conformance commit-lint --rnage a..b`",
        "`./dev packages publish --dry`",
        "`./dev run --fast -- cargo build`",
        "`./dev run front install <folder> --rule .`",
        "`./dev wait --pid <pid> | --fiel <path>`",
        "`./dev ci slot acquire|relaese`",
        "`./dev --wrapper-hsah`",
        "run ./dev gen check --al now",
        "next: ./dev worktree reday --needs x",
        "Next: ./dev merge chekc",
        "`./dev wait --line \"a --b\" --fiel x`",
    ] {
        assert!(
            matches!(said(wrong, Kind::Text)[..], [Said::Wrong(_)]),
            "{wrong}: {:?}",
            said(wrong, Kind::Text)
        );
    }
    for right in [
        "`./dev gates check`",
        "`./dev check --pre-push --set all`",
        "`./dev plan --hash <node>`",
        "`./dev conformance commit-lint --first-parent --range a..b`",
        "`./dev run --name N --stall 30m -- cargo build --nope`",
        "`./dev run front install <folder> --rules .`",
        "`./dev ci slot acquire|release|status`",
        "`./dev land <branch>... | grep --color x`",
        "`./dev --print-binary`",
        "`eval \"$(./dev sccache env)\"`",
        "`./dev disk report`, then",
        "`./dev run front install <dir> [names] --rules .`",
        "`./dev roadmap ask \"does --foo work\"`",
        "`./dev wait --file x --line 'a --b'`",
        "ask ./dev worktree: then it goes",
    ] {
        assert_eq!(said(right, Kind::Text), [Said::Right], "{right}");
    }
    for wrong in [
        "./dev gates chekc\n",
        "  run: bash \"${{ github.action_path }}/../../../dev\" ci host-tolos || true\n",
        "x=$(\"$root/dev\" ci scope --workflwo \"$W\")\n",
        "\"$dev\" ci scope --workflow \"$W\" --aap x\n",
        "./dev merge check \\\n  --rnge x\n",
        "  \"$PADDOCK_DEV\" ci setup-rsut --sccache-backend \"$B\"\n",
        "if [ -n x ]; then \"${PADDOCK_DEV}\" ci setup-rsut; fi\n",
        "  said=\"$(\"${dev[@]}\" self hsah --json 2>\"$log\")\" || exit 1\n",
        "        \"${DEVCMD[@]}\" start-chekc --needs \"$NEEDS\"\n",
        "  if ! lines=\"$(\"${dev[@]}\" --wrapper-hsah 2>\"$errlog\")\"; then\n",
    ] {
        assert!(
            matches!(said(wrong, Kind::Script)[..], [Said::Wrong(_)]),
            "a script: {wrong}: {:?}",
            said(wrong, Kind::Script)
        );
    }
    for right in [
        "x=$(./dev ci scope --workflow \"$W\") --none\n",
        "./dev ci scope --workflow \"$W\" || echo --none\n",
        "./dev merge check \\\n  --range x\ngit --other\n",
        "./dev merge check # not --all\n",
        "  \"$PADDOCK_DEV\" ci setup-rust --sccache-backend \"$B\"\n",
        "          if out=\"$(\"${DEVCMD[@]}\" ci slot check --slot \"$S\" 2>&1)\"; then\n",
        "  hash=\"$(\"${dev[@]}\" --wrapper-hash 2>\"$log\" | sed -n 1p)\"\n",
    ] {
        assert_eq!(said(right, Kind::Script), [Said::Right], "a script: {right}");
    }
    let page = "```sh\n./dev frobnicate\n```\n./dev builds itself\n";
    assert!(
        matches!(said(page, Kind::Document)[..], [Said::Wrong(_), Said::NotDecided]),
        "a fenced block: {:?}",
        said(page, Kind::Document)
    );
    for prose in [
        "the first ./dev call builds it",
        "`${x} but ./dev builds it`",
        "`./dev <command>`",
        "run ./dev frobnicate",
    ] {
        assert_eq!(said(prose, Kind::Text), [Said::NotDecided], "{prose}");
    }
    assert_eq!(
        said("# ./dev builds it\n", Kind::Script),
        [Said::NotDecided],
        "a comment of a script"
    );
    assert_eq!(said("`dev.cmd` and a dev machine", Kind::Text), [], "no command");
}

#[test]
fn every_dev_command_that_our_texts_name_exists() {
    let repo = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let root = root();
    let (mut read, mut in_rust, mut elsewhere, mut undecided) = (0, 0, 0, 0);
    let (mut commands, mut wrong) = (BTreeSet::new(), Vec::new());
    // What git tracks: a private note or a build folder in the worktree is nobody's text.
    let listed = crate::git::git_text(&repo, &["ls-files", "-z", "-t"]).unwrap();
    for entry in listed.split('\0').filter(|e| !e.is_empty()) {
        let (tag, path) = entry.split_once(' ').unwrap();
        // `S`: a CI job's checkout leaves pictures out on purpose (conformance/ci/checkout-profiles.txt).
        if tag == "S" || left_out(path) {
            continue;
        }
        let bytes = std::fs::read(repo.join(path)).unwrap_or_else(|e| panic!("{path} is tracked and can't be read: {e}"));
        let text = String::from_utf8_lossy(&bytes);
        if !text.contains("dev ") && !QUOTED.iter().any(|(name, _)| text.contains(name)) {
            continue;
        }
        read += 1;
        let text = if path.ends_with(".rs") {
            crate::check::lex::rust::production_lines(&text).join("\n")
        } else {
            text.to_string()
        };
        let kind = Kind::of(path, &text);
        for m in mentions(&text, kind) {
            match judge(&root, &m) {
                Said::Right => {
                    *(if path.ends_with(".rs") { &mut in_rust } else { &mut elsewhere }) += 1;
                    commands.insert(m.text.split(' ').take(2).collect::<Vec<_>>().join(" "));
                }
                Said::NotDecided => undecided += 1,
                Said::Wrong(why) => wrong.push(format!("{path}:{}: {why}: {}", m.line, m.text.chars().take(80).collect::<String>())),
            }
        }
    }
    println!(
        "{read} files, {in_rust} right in Rust and {elsewhere} elsewhere, {undecided} not decided, {} different, {} wrong",
        commands.len(),
        wrong.len()
    );
    // Far fewer would mean that the reader is blind. Counted apart, because each half can go blind alone.
    assert!(
        in_rust > 900 && elsewhere > 1_200 && commands.len() > 200,
        "only {in_rust} commands in Rust, {elsewhere} elsewhere and {} different ones were read",
        commands.len()
    );
    assert!(
        wrong.is_empty(),
        "{} of our texts name a command that doesn't exist:\n{}\nName the one that exists. If the text tells of an old one, or `./dev` is no \
         command there, write it without `./dev`, or put the command in backticks.",
        wrong.len(),
        wrong.join("\n")
    );
}
