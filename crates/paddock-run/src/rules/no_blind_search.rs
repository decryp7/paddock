//! no-blind-search: a search that can't find what it asks for, and doesn't say so.
//!
//! Refused on macOS: `git grep` with extended regular expressions (`-E`) and a pattern with `\b`, `\<`, `\w`, `\s` and their like. That system's
//! library takes the letter for itself, so `\bword\b` looks for "bwordb" and nothing comes. `git grep` without `-E`, `-P` and the system's own
//! `grep` read them as meant (tried with git 2.98 on macOS 27).
//!
//! Not seen: `git log -G` and `--grep`, a pattern in a file (`-f`), and a type of pattern that the settings of git choose.

use crate::rules::{Ask, Rule};

/// Refuses a search that can't find what it asks for.
pub struct NoBlindSearch;

/// The letters and signs that mean more than themselves behind a backslash, in the languages that know them.
const MEANT: &str = "bBwWsSdD<>";

/// The options of `git grep` whose value is the rest of the word or the next word.
const VALUED: &str = "ABCmf";

/// The patterns that a call of `git grep` takes as extended regular expressions; none when it takes them as something else.
fn extended<'a>(args: impl Iterator<Item = &'a str>) -> Vec<&'a str> {
    let mut args = args.peekable();
    let (mut kind, mut given, mut plain) = ('G', Vec::new(), None);
    while let Some(arg) = args.next() {
        match arg {
            "--" => {
                plain = plain.or(args.next());
                break;
            }
            "--extended-regexp" => kind = 'E',
            "--basic-regexp" => kind = 'G',
            "--perl-regexp" => kind = 'P',
            "--fixed-strings" => kind = 'F',
            _ if arg.starts_with("--") => {}
            _ if arg.len() > 1 && arg.starts_with('-') => {
                for (at, c) in arg.char_indices().skip(1) {
                    let rest = &arg[at + c.len_utf8()..];
                    let valued = c == 'e' || VALUED.contains(c);
                    let value = match valued && rest.is_empty() {
                        true => args.next(),
                        false => Some(rest),
                    };
                    match c {
                        'E' | 'G' | 'P' | 'F' => kind = c,
                        'e' => given.extend(value),
                        _ => {}
                    }
                    // What stands behind it in the word is its value; `-O` has one only there.
                    if valued || c == 'O' {
                        break;
                    }
                }
            }
            _ => plain = plain.or(Some(arg)),
        }
    }
    if given.is_empty() {
        given.extend(plain);
    }
    given.retain(|_| kind != 'X');
    given
}

/// The first backslash of `pattern` with a letter or sign behind it that means more than itself.
fn meant(pattern: &str) -> Option<String> {
    let mut chars = pattern.chars();
    while let Some(c) = chars.next() {
        if c == '\\'
            && let Some(next) = chars.next()
            && MEANT.contains(next)
        {
            return Some(format!("\\{next}"));
        }
    }
    None
}

impl Rule for NoBlindSearch {
    fn check(&self, ask: &Ask) -> Option<String> {
        if !ask.see.is_macos() {
            return None;
        }
        let seen = ask
            .gits()
            .filter(|(_, git)| git.command == "grep")
            .find_map(|(_, git)| extended(git.texts()).into_iter().find_map(meant))?;
        Some(format!(
            "On macOS `git grep -E` doesn't know `{seen}`: it looks for the sign behind the backslash itself, so it finds nothing or something else and doesn't say so."
        ))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rules::try_out::verdict;

    #[test]
    fn a_pattern_that_the_library_of_macos_does_not_know_is_refused() {
        for line in [
            r"git grep -E '\bword\b'",
            r"git grep -nE '\bword\b' -- '*.rs'",
            r"git grep -En '\<word\>'",
            r"git grep --extended-regexp 'a|\w+b'",
            r"git -C /x grep -inE 'fn\s+x'",
            r"git grep -E -e plain -e '\Bx'",
            r"git grep -Ee'\d+'",
            r"git grep -A 3 -E '\bx'",
            r"git grep -P -E '\bx'",
            r"git grep -E -- '\bx' src",
            r"git grep '\bx' -E",
            "git grep -E \"\\bx\"",
            r"git grep -lE '\bx' | xargs cat",
            r"bash -c 'git grep -E \\bx'",
        ] {
            assert!(verdict(&NoBlindSearch, line).is_some(), "{line}");
        }
    }

    #[test]
    fn a_search_that_finds_what_it_asks_for_passes() {
        for line in [
            r"git grep '\bword\b'",
            r"git grep -P '\bword\b'",
            r"git grep -E -P '\bword\b'",
            r"git grep -wE 'one|two'",
            r"git grep -F '\b'",
            r"git grep -E 'a\.b|c\(d\)'",
            r"git grep -E 'C:\\bin'",
            r"grep -E '\bword\b' file",
            r"rg '\bword\b'",
            r"git log -E --grep x",
            r"git grep -O'\b' -E x",
            r"git grep -f '\b' -E x",
            r"git grep -E word -- '\b'",
            r"echo git grep -E '\bx'",
        ] {
            assert_eq!(verdict(&NoBlindSearch, line), None, "{line}");
        }
    }
}
