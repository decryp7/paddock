//! The commands that only ask, of which a front keeps no record (roadmap 1911): most records were of them, and nobody reads one. A
//! command that isn't in the table is on record.

use crate::rules::no_plain_cargo_test::VALUED;
use std::ffi::OsString;

/// A command that changes nothing.
struct Question {
    tool: &'static str,
    /// Its words from the subcommand on.
    words: &'static [&'static str],
    /// One of these must be there too; without it the command can write (`Cargo.lock`, the workspace hack).
    with: &'static [&'static str],
}

const LOCKED: &[&str] = &["--locked", "--frozen"];

const QUESTIONS: &[Question] = &[
    ask(
        "cargo",
        &["metadata"],
        &["--locked", "--frozen", "--no-deps"],
    ),
    ask("cargo", &["tree"], LOCKED),
    ask("cargo", &["hakari", "verify"], &[]),
    ask("cargo", &["hakari", "generate"], &["--diff"]),
    ask("cargo", &["--version"], &[]),
    ask("cargo", &["-V"], &[]),
    ask("cargo", &["nextest", "--version"], &[]),
    ask("cargo", &["xwin", "--version"], &[]),
    ask("node", &["--version"], &[]),
    ask("node", &["-v"], &[]),
];

const fn ask(
    tool: &'static str,
    words: &'static [&'static str],
    with: &'static [&'static str],
) -> Question {
    Question { tool, words, with }
}

impl Question {
    /// Whether `args`, without a `+toolchain`, is this command.
    fn is(&self, args: &[&str]) -> bool {
        if self.words.iter().any(|w| w.starts_with('-')) {
            // A version is asked for alone: beside something else the same word can be anybody's.
            return args == self.words;
        }
        let own: Vec<&str> = args.iter().copied().take_while(|w| *w != "--").collect();
        subcommand(&own).is_some_and(|rest| rest.starts_with(self.words))
            && (self.with.is_empty() || own.iter().any(|w| self.with.contains(w)))
    }
}

/// `words` from the subcommand on, without cargo's own options before it.
fn subcommand<'w, 'a>(words: &'w [&'a str]) -> Option<&'w [&'a str]> {
    let mut at = 0;
    loop {
        let word = words.get(at)?;
        if !word.starts_with('-') {
            return words.get(at..);
        }
        at += if VALUED.contains(word) { 2 } else { 1 };
    }
}

/// Whether `tool args` only asks. A word that is no text is in no question.
pub(super) fn only_asks(tool: &str, args: &[OsString]) -> bool {
    let Some(words) = args.iter().map(|a| a.to_str()).collect::<Option<Vec<_>>>() else {
        return false;
    };
    let words = match words.split_first() {
        Some((first, rest)) if tool == "cargo" && first.starts_with('+') => rest,
        _ => &words[..],
    };
    QUESTIONS.iter().any(|q| q.tool == tool && q.is(words))
}

/// The questions of `tool`, each as a person writes it.
pub(super) fn of(tool: &str) -> impl Iterator<Item = String> {
    QUESTIONS.iter().filter(move |q| q.tool == tool).map(|q| {
        let with = q.with.join(" or ");
        let with = if with.is_empty() {
            with
        } else {
            format!(" with {with}")
        };
        format!("{} {}{with}", q.tool, q.words.join(" "))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn asks(line: &str) -> bool {
        let mut words = line.split(' ');
        let tool = words.next().unwrap();
        only_asks(tool, &words.map(OsString::from).collect::<Vec<_>>())
    }

    #[test]
    fn a_question_is_told_from_its_neighbours_that_do_something() {
        for line in [
            "cargo metadata --format-version 1 --no-deps --offline --manifest-path x/Cargo.toml",
            "cargo metadata --locked",
            "cargo --frozen metadata",
            "cargo --config build.jobs=2 -C folder metadata --no-deps",
            "cargo +stable metadata --no-deps",
            "cargo tree --locked -i serde",
            "cargo tree --frozen",
            "cargo hakari verify",
            "cargo hakari generate --diff",
            "cargo --version",
            "cargo -V",
            "cargo +1.100.0 --version",
            "cargo nextest --version",
            "cargo xwin --version",
            "node --version",
            "node -v",
        ] {
            assert!(asks(line), "{line}");
        }
        for line in [
            // Both can write Cargo.lock.
            "cargo metadata",
            "cargo metadata --offline",
            "cargo tree -i serde",
            "cargo tree -- --locked",
            // Writes the workspace hack.
            "cargo hakari generate",
            "cargo hakari init --diff",
            "cargo hakari",
            "cargo build --locked",
            "cargo --config metadata build --locked",
            "cargo run -- --version",
            "cargo run metadata --locked",
            "cargo nextest run --version",
            "cargo install cargo-hakari --version 0.9",
            "cargo --version --list",
            "cargo --",
            "cargo",
            "node app.js --version",
            "node metadata --locked",
            "node +stable --version",
            "npm --version",
            "npx tree --locked",
            "git --version",
        ] {
            assert!(!asks(line), "{line}");
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_word_that_is_no_text_is_in_no_question() {
        use std::os::unix::ffi::OsStringExt;
        let word = OsString::from_vec(vec![0xff]);
        assert!(!only_asks(
            "cargo",
            &["metadata".into(), "--locked".into(), word]
        ));
    }

    #[test]
    fn each_question_is_said_with_the_word_that_it_needs() {
        let said: Vec<String> = of("cargo").collect();
        assert_eq!(
            said[0],
            "cargo metadata with --locked or --frozen or --no-deps"
        );
        assert_eq!(said[2], "cargo hakari verify");
        assert_eq!(
            of("node").collect::<Vec<_>>(),
            ["node --version", "node -v"]
        );
        assert_eq!(of("npm").count(), 0);
    }
}
