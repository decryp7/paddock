//! What Tab offers behind `./dev` (roadmap 1993): read from the command tree, so a new command, option or fixed value needs nothing here.
//! Only which arguments mean an entry of the roadmap, a branch or a CI run is written down ([`kind`]); who asks looks those up.
#![cfg_attr(not(test), deny(clippy::let_underscore_must_use))]

use clap::{Arg, Command};

/// What zsh runs at Tab.
pub const ZSH: &str = include_str!("completion.zsh");

/// What an argument means, when its values are no fixed words.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// The number of an entry of the roadmap.
    Entry,
    /// A branch.
    Branch,
    /// The id of a CI run.
    Run,
}

/// A word that Tab offers, and what it means.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Offer {
    /// The whole word.
    pub word: String,
    /// What it means, for a person.
    pub about: String,
}

/// What fits at the end of a line.
#[derive(Debug, PartialEq, Eq)]
pub enum Fits {
    /// These words; none when the tree doesn't know the place's values (a file, a free text, the command behind `run --`).
    Words(Vec<Offer>),
    /// A value of this kind.
    Value {
        /// What it means.
        kind: Kind,
        /// What of the word stands in front of it and stays (`--serves=`, `12,`).
        before: String,
        /// What of it is typed.
        part: String,
    },
}

/// Arguments by command and name that mean an entry or a run and whose value name in the help is a general one.
const NAMED: &[(Kind, &str, &[&str])] = &[
    (
        Kind::Entry,
        "roadmap",
        &["id", "by", "before", "after", "serves", "needs", "waiting"],
    ),
    (Kind::Entry, "worktree", &["entry"]),
    (Kind::Run, "wait", &["ci_run"]),
    (Kind::Run, "ci", &["against"]),
];

/// What `arg` of a command below `first` means.
fn kind(first: &str, arg: &Arg) -> Option<Kind> {
    let named = |(_, command, names): &&(Kind, &str, &[&str])| *command == first && names.contains(&arg.get_id().as_str());
    match arg.get_value_names().and_then(<[_]>::first).map(|name| name.as_str()) {
        Some("RUN" | "RUNS") => Some(Kind::Run),
        Some("BRANCH" | "BRANCH[@SHA]" | "FIX_BRANCH" | "REF") => Some(Kind::Branch),
        _ => NAMED.iter().find(named).map(|(kind, ..)| *kind),
    }
}

/// Whether the next word is the value of `arg`.
fn takes_next(arg: &Arg) -> bool {
    arg.get_action().takes_values() && arg.get_num_args().is_none_or(|n| n.min_values() > 0)
}

fn long<'a>(at: &'a Command, name: &str) -> Option<&'a Arg> {
    at.get_arguments()
        .find(|a| a.get_long() == Some(name) || a.get_all_aliases().is_some_and(|all| all.contains(&name)))
}

/// The option in `word` whose value the next word is.
fn open_option<'a>(at: &'a Command, word: &str) -> Option<&'a Arg> {
    if let Some(name) = word.strip_prefix("--") {
        return long(at, name).filter(|a| takes_next(a));
    }
    // `-ab value`: the rest of the word is the value of the first one that takes one.
    let mut letters = word.chars().skip(1);
    let arg = letters.find_map(|c| at.get_arguments().find(|a| a.get_short() == Some(c) && takes_next(a)))?;
    letters.next().is_none().then_some(arg)
}

fn offer(word: &str, about: Option<&clap::builder::StyledStr>) -> Offer {
    Offer {
        word: word.to_string(),
        about: about.map(ToString::to_string).unwrap_or_default(),
    }
}

/// What of `offers` begins with `part`, with `before` in front.
pub fn beginning(offers: impl IntoIterator<Item = Offer>, before: &str, part: &str) -> Vec<Offer> {
    let fits = offers.into_iter().filter(|o| o.word.starts_with(part));
    fits.map(|o| Offer {
        word: format!("{before}{}", o.word),
        about: o.about,
    })
    .collect()
}

/// The values of `arg` for the typed `part` of a word that begins with `before`.
fn values(first: &str, arg: &Arg, before: &str, part: &str) -> Fits {
    let list = arg.get_value_delimiter().and_then(|d| part.rfind(d).map(|at| at + d.len_utf8()));
    let (earlier, part) = part.split_at(list.unwrap_or(0));
    let before = format!("{before}{earlier}");
    let fixed = arg.get_possible_values();
    match kind(first, arg) {
        Some(kind) if fixed.is_empty() => Fits::Value {
            kind,
            before,
            part: part.to_string(),
        },
        _ => {
            let shown = fixed.iter().filter(|v| !v.is_hide_set());
            Fits::Words(beginning(shown.map(|v| offer(v.get_name(), v.get_help())), &before, part))
        }
    }
}

/// What fits as the last of `words`, which stand behind `./dev` and of which the last may be empty.
pub fn fits(mut root: Command, words: &[String]) -> Fits {
    root.build();
    let (now, earlier) = words.split_last().map_or(("", &[][..]), |(now, earlier)| (now.as_str(), earlier));
    let (mut at, mut first) = (&root, "");
    // How many arguments without a name stand there, the option that waits for its value, and whether `--` was typed.
    let (mut place, mut open, mut no_options) = (0, None, false);
    for word in earlier {
        if open.take().is_some() {
            continue;
        }
        if no_options {
            place += 1;
        } else if word == "--" {
            no_options = false;
        } else if word.starts_with('-') && word.len() > 1 {
            open = open_option(at, word);
        } else if let Some(sub) = at.find_subcommand(word).filter(|_| place == 0) {
            first = if first.is_empty() { sub.get_name() } else { first };
            at = sub;
        } else {
            place += 1;
        }
    }
    if let Some(arg) = open {
        return values(first, arg, "", now);
    }
    if !no_options && now.starts_with('-') {
        if let Some((name, part)) = now.split_once('=') {
            let arg = name.strip_prefix("--").and_then(|name| long(at, name));
            return arg.map_or(Fits::Words(Vec::new()), |arg| values(first, arg, &format!("{name}="), part));
        }
        let shown = at.get_arguments().filter(|a| !a.is_hide_set());
        let options = shown.filter_map(|a| Some(offer(&format!("--{}", a.get_long()?), a.get_help())));
        return Fits::Words(beginning(options, "", now));
    }
    if !no_options && place == 0 {
        let commands = at.get_subcommands().filter(|c| !c.is_hide_set());
        let found = beginning(commands.map(|c| offer(c.get_name(), c.get_about())), "", now);
        if !found.is_empty() {
            return Fits::Words(found);
        }
    }
    let many = |a: &&Arg| a.get_num_args().is_some_and(|n| n.max_values() > 1);
    let arg = at.get_positionals().nth(place).or_else(|| at.get_positionals().last().filter(many));
    arg.map_or(Fits::Words(Vec::new()), |arg| values(first, arg, "", now))
}

/// The answer for the shell: a line for each word, with a tab and what it means, of which a person sees only the first line.
pub fn lines(offers: &[Offer]) -> String {
    let plain = |text: &str| -> String { text.lines().next().unwrap_or_default().replace(char::is_control, " ") };
    offers
        .iter()
        .map(|o| format!("{}\t{}\n", plain(&o.word), plain(&o.about)))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(line: &str) -> Fits {
        let words: Vec<String> = line.split(' ').map(String::from).collect();
        fits(crate::cli::tree(), &words)
    }

    fn words(line: &str) -> Vec<String> {
        match at(line) {
            Fits::Words(found) => found.into_iter().map(|o| o.word).collect(),
            other => panic!("{line}: {other:?}"),
        }
    }

    #[test]
    fn commands_options_and_fixed_values_come_from_the_command_tree() {
        assert_eq!(words("roadm"), ["roadmap"]);
        assert_eq!(words("roadmap sh"), ["show"]);
        assert_eq!(words("--json roadmap sh"), ["show"], "an option in front of the command");
        assert_eq!(words("ci trial-verdict --bra"), ["--branch"]);
        assert_eq!(words("completion "), ["zsh"], "the command for the shell itself is not offered");
        assert_eq!(words("ci conformance-args --host ru"), ["rust"]);
        assert_eq!(words("ci conformance-args --host=ru"), ["--host=rust"]);
        assert!(words("throt").is_empty(), "a hidden command");
        let about = match at("roadmap sh") {
            Fits::Words(found) => found[0].about.clone(),
            other => panic!("{other:?}"),
        };
        assert!(about.starts_with("Everything about one entry"), "{about}");
    }

    #[test]
    fn a_place_for_an_entry_a_branch_or_a_run_is_known() {
        let value = |kind, before: &str, part: &str| Fits::Value {
            kind,
            before: before.into(),
            part: part.into(),
        };
        for (line, fits) in [
            ("roadmap show ", value(Kind::Entry, "", "")),
            ("roadmap edit 5 --serves 12,13", value(Kind::Entry, "12,", "13")),
            ("roadmap edit 5 --serves=12,13", value(Kind::Entry, "--serves=12,", "13")),
            ("roadmap ask --for ", value(Kind::Entry, "", "")),
            ("worktree add x --entry 1", value(Kind::Entry, "", "1")),
            ("worktree add x -b fix/", value(Kind::Branch, "", "fix/")),
            ("land fix/a fix/", value(Kind::Branch, "", "fix/")),
            ("ci dispatch ci.yml --ref ", value(Kind::Branch, "", "")),
            ("ci triage 1", value(Kind::Run, "", "1")),
            ("ci triage 1 --against ", value(Kind::Run, "", "")),
            ("wait --ci-run ", value(Kind::Run, "", "")),
        ] {
            assert_eq!(at(line), fits, "{line}");
        }
    }

    /// The shell offers files there.
    #[test]
    fn a_place_whose_values_the_tree_does_not_know_offers_nothing() {
        for line in [
            "wait --run ",
            "roadmap show --adr ",
            "run -- cargo ",
            "ci trial-verdict -- --bra",
            "-- roadm",
            "roadmap show 5 ",
            "no-such-command ",
        ] {
            assert!(words(line).is_empty(), "{line}");
        }
    }

    #[test]
    fn every_named_argument_is_one_of_the_command_tree() {
        fn has(c: &Command, name: &str) -> bool {
            c.get_arguments().any(|a| a.get_id() == name) || c.get_subcommands().any(|s| has(s, name))
        }
        let tree = crate::cli::tree();
        for (_, command, names) in NAMED {
            let below = tree
                .find_subcommand(command)
                .unwrap_or_else(|| panic!("`./dev {command}` is no command"));
            for name in *names {
                assert!(has(below, name), "no argument `{name}` below `./dev {command}`");
            }
        }
    }

    #[test]
    fn a_word_and_its_meaning_are_one_line() {
        let offers = [Offer {
            word: "7".into(),
            about: "A\ttab\u{1b}[31m\nand a second line".into(),
        }];
        assert_eq!(lines(&offers), "7\tA tab [31m\n");
    }
}
