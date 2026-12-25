//! The programs that start the command standing behind their own options (`sudo`, `timeout`, `xargs`, a shell), and these options.
//!
//! An option whose value is a word of its own can hide the command: who does not know that `--signal` takes one reads `timeout --signal KILL
//! 9 git push` as the program `9`. So each program has its options here, as its manual names them (macOS, GNU and util-linux together), and an
//! option that is not here makes the line unreadable ([`Read::unknown`]): it is refused, not guessed.

use super::lex::{Word, basename};

/// A program and how its options are read.
pub(super) struct Starter {
    names: &'static [&'static str],
    pub kind: Kind,
    /// Its short options without a value.
    alone: &'static str,
    /// Its short options with which it only says what the name behind it is, and starts nothing.
    pub asks: &'static str,
    /// Its short options with a value: the rest of the word, else the next word.
    valued: &'static str,
    /// Its short options whose value, if there is one, stands in the same word.
    joined: &'static str,
    long: &'static [&'static str],
    long_valued: &'static [&'static str],
    /// The options whose value is a line of shell text that it runs.
    pub text: &'static [&'static str],
    /// How many words stand between its options and the command.
    pub words: usize,
}

/// What a program does with the words behind its options.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum Kind {
    /// They are the command.
    Command,
    /// They are the command, and more words come from somewhere else.
    Fed,
    /// They are a script and its arguments. An option that starts with `+` is one too, and a value never stands in its word.
    Shell,
    /// They are shell text.
    Text,
}

/// The options of a call and what stands behind them.
pub(super) struct Read<'a> {
    /// Each option without its dashes, with its value.
    pub options: Vec<(&'a str, Option<&'a str>)>,
    pub rest: &'a [Word],
    /// The first option that is not known.
    pub unknown: Option<&'a str>,
}

const PLAIN: Starter = Starter {
    names: &[],
    kind: Kind::Command,
    alone: "",
    asks: "",
    valued: "",
    joined: "",
    long: &[],
    long_valued: &[],
    text: &[],
    words: 0,
};

const TABLE: &[Starter] = &[
    Starter {
        names: &["sudo", "doas"],
        alone: "ABbEeHiKklLNnPSsVv",
        valued: "aCcDghpRrTtUu",
        long: &[
            "askpass",
            "background",
            "bell",
            "edit",
            "list",
            "login",
            "no-update",
            "non-interactive",
            "preserve-env",
            "preserve-groups",
            "remove-timestamp",
            "reset-timestamp",
            "set-home",
            "shell",
            "stdin",
            "validate",
        ],
        long_valued: &[
            "chdir",
            "chroot",
            "close-from",
            "command-timeout",
            "group",
            "host",
            "other-user",
            "prompt",
            "role",
            "type",
            "user",
        ],
        ..PLAIN
    },
    Starter {
        names: &["env"],
        alone: "0iv-",
        valued: "aCLPSUu",
        long: &[
            "block-signal",
            "debug",
            "default-signal",
            "ignore-environment",
            "ignore-signal",
            "list-signal-handling",
            "null",
        ],
        long_valued: &["argv0", "chdir", "split-string", "unset"],
        text: &["S", "split-string"],
        ..PLAIN
    },
    Starter {
        names: &["nice"],
        alone: "0123456789",
        valued: "n",
        long_valued: &["adjustment"],
        ..PLAIN
    },
    Starter {
        names: &["timeout", "gtimeout"],
        alone: "fpv",
        valued: "ks",
        long: &["foreground", "preserve-status", "verbose"],
        long_valued: &["kill-after", "signal"],
        words: 1,
        ..PLAIN
    },
    Starter {
        names: &["time", "gtime"],
        alone: "ahlpqVv",
        valued: "fo",
        long: &["append", "portability", "quiet", "verbose"],
        long_valued: &["format", "output"],
        ..PLAIN
    },
    Starter {
        names: &["ionice"],
        alone: "t",
        valued: "cnPpu",
        long: &["ignore"],
        long_valued: &["class", "classdata", "pgid", "pid", "uid"],
        ..PLAIN
    },
    Starter {
        names: &["stdbuf", "gstdbuf"],
        valued: "eio",
        long_valued: &["error", "input", "output"],
        ..PLAIN
    },
    Starter {
        names: &["command"],
        alone: "pVv",
        asks: "Vv",
        ..PLAIN
    },
    Starter {
        names: &["exec"],
        alone: "cl",
        valued: "a",
        ..PLAIN
    },
    Starter {
        names: &["nohup", "builtin"],
        ..PLAIN
    },
    Starter {
        names: &["busybox"],
        long: &["install", "list", "list-full"],
        ..PLAIN
    },
    Starter {
        names: &["caffeinate"],
        alone: "dimsu",
        valued: "tw",
        ..PLAIN
    },
    Starter {
        names: &["setsid"],
        alone: "cfw",
        long: &["ctty", "fork", "wait"],
        ..PLAIN
    },
    Starter {
        names: &["taskpolicy"],
        alone: "abBs",
        valued: "cdgjlmPpSt",
        ..PLAIN
    },
    Starter {
        names: &["xargs"],
        kind: Kind::Fed,
        alone: "0oprtx",
        valued: "adEIJLnPRSs",
        joined: "eil",
        long: &[
            "eof",
            "exit",
            "interactive",
            "max-lines",
            "no-run-if-empty",
            "null",
            "open-tty",
            "replace",
            "show-limits",
            "verbose",
        ],
        long_valued: &[
            "arg-file",
            "delimiter",
            "max-args",
            "max-chars",
            "max-procs",
            "process-slot-var",
        ],
        ..PLAIN
    },
    Starter {
        names: &["parallel"],
        kind: Kind::Fed,
        alone: "0kmqrtuvX",
        valued: "aCdEIJjLNnPSs",
        joined: "eil",
        long: &[
            "bar",
            "dry-run",
            "eta",
            "group",
            "keep-order",
            "line-buffer",
            "link",
            "no-run-if-empty",
            "null",
            "pipe",
            "progress",
            "quote",
            "shuf",
            "tag",
            "ungroup",
            "verbose",
            "will-cite",
            "xapply",
        ],
        long_valued: &[
            "arg-file",
            "colsep",
            "delay",
            "delimiter",
            "env",
            "halt",
            "joblog",
            "jobs",
            "load",
            "max-args",
            "max-procs",
            "memfree",
            "nice",
            "results",
            "retries",
            "sshlogin",
            "tagstring",
            "timeout",
            "tmpdir",
            "workdir",
        ],
        ..PLAIN
    },
    Starter {
        names: &["npx"],
        kind: Kind::Fed,
        alone: "qy",
        valued: "cpw",
        long: &[
            "ignore-existing",
            "ignore-scripts",
            "include-workspace-root",
            "no",
            "no-install",
            "offline",
            "prefer-offline",
            "prefer-online",
            "quiet",
            "silent",
            "workspaces",
            "yes",
        ],
        long_valued: &[
            "cache",
            "call",
            "loglevel",
            "node-arg",
            "package",
            "prefix",
            "registry",
            "shell",
            "userconfig",
            "workspace",
        ],
        text: &["c", "call"],
        ..PLAIN
    },
    Starter {
        names: &["bash", "sh", "zsh", "dash", "ksh", "ash"],
        kind: Kind::Shell,
        alone: "0123456789abcdefghijklmnpqrstuvwxyzABCDEFGHIJKLMNPQRSTUVWXYZ",
        valued: "oO",
        long: &[
            "debug",
            "debugger",
            "dump-po-strings",
            "dump-strings",
            "login",
            "no-rcs",
            "noediting",
            "noprofile",
            "norc",
            "posix",
            "restricted",
            "verbose",
            "wordexp",
        ],
        long_valued: &["emulate", "init-file", "rcfile"],
        ..PLAIN
    },
    Starter {
        names: &["watch"],
        kind: Kind::Text,
        alone: "bCcdefgprtvwx",
        valued: "nqs",
        long: &[
            "beep",
            "chgexit",
            "color",
            "differences",
            "errexit",
            "exec",
            "follow",
            "no-color",
            "no-rerun",
            "no-title",
            "no-wrap",
            "precise",
        ],
        long_valued: &["equexit", "interval", "shotsdir"],
        ..PLAIN
    },
    // Behind the options stands the file that it writes, not a part of the text.
    Starter {
        names: &["script"],
        kind: Kind::Text,
        alone: "adeFfkpqr",
        valued: "BcEImOoTt",
        long: &["append", "flush", "force", "quiet", "return", "timing"],
        long_valued: &[
            "command",
            "echo",
            "log-in",
            "log-io",
            "log-out",
            "log-timing",
            "logging-format",
            "output-limit",
        ],
        text: &["c", "command"],
        words: 1,
        ..PLAIN
    },
];

impl Starter {
    /// The program called `word`, if it is one of these.
    pub fn of(word: &Word) -> Option<&'static Starter> {
        let name = basename(&word.text);
        TABLE.iter().find(|s| s.names.contains(&name))
    }

    /// Reads the words behind its name.
    pub fn read<'a>(&self, mut words: &'a [Word]) -> Read<'a> {
        let shell = self.kind == Kind::Shell;
        let (mut options, mut unknown) = (Vec::new(), None);
        while let Some((word, behind)) = words.split_first() {
            let t = word.text.as_str();
            if t == "--" || (shell && t == "-") {
                words = behind;
                break;
            }
            // The next word, as the value of an option.
            let next = behind.first().map(|w| w.text.as_str());
            let mut taken = false;
            if let Some(long) = t.strip_prefix("--") {
                let (name, mut value) = match long.split_once('=') {
                    Some((name, value)) => (name, Some(value)),
                    None => (long, None),
                };
                if value.is_none() && self.long_valued.contains(&name) {
                    (value, taken) = (next, next.is_some());
                } else if value.is_none()
                    && !matches!(name, "help" | "version")
                    && !self.long.contains(&name)
                {
                    unknown = unknown.or(Some(t));
                }
                options.push((name, value));
            } else if (t.starts_with('-') && (t.len() > 1 || self.alone.contains('-')))
                || (shell && t.starts_with('+') && t.len() > 1)
            {
                for (at, letter) in t.char_indices().skip(1) {
                    let end = at + letter.len_utf8();
                    let rest = Some(&t[end..]).filter(|r| !r.is_empty());
                    let mut value = None;
                    let mut last = false;
                    if self.valued.contains(letter) {
                        // The name of a shell's setting never starts like an option.
                        let own = next.filter(|n| !taken && !(shell && n.starts_with(['-', '+'])));
                        last = !shell;
                        value = rest.filter(|_| last).or(own);
                        taken |= value.is_some() && (shell || rest.is_none());
                    } else if self.joined.contains(letter) {
                        (value, last) = (rest, true);
                    } else if !self.alone.contains(letter) {
                        unknown = unknown.or(Some(t));
                    }
                    options.push((&t[at..end], value));
                    if last {
                        break;
                    }
                }
            } else {
                break;
            }
            words = behind.get(usize::from(taken)..).unwrap_or_default();
        }
        Read {
            options,
            rest: words,
            unknown,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The words behind the options of `line`, and the option that is not known.
    fn read(line: &str) -> (String, Option<String>) {
        let words: Vec<Word> = line.split(' ').map(|w| Word::from(w.to_string())).collect();
        let read = Starter::of(&words[0]).unwrap().read(&words[1..]);
        let rest: Vec<&str> = read.rest.iter().map(|w| w.text.as_str()).collect();
        (rest.join(" "), read.unknown.map(str::to_string))
    }

    #[test]
    fn an_option_takes_its_value_with_it() {
        for (line, rest) in [
            ("timeout -s KILL 9 x", "9 x"),
            ("timeout -sKILL 9 x", "9 x"),
            ("timeout --signal KILL 9 x", "9 x"),
            ("timeout --signal=KILL -v 9 x", "9 x"),
            ("env - x -u", "x -u"),
            ("env -iu A x", "x"),
            ("nice -10 x", "x"),
            ("xargs -I{} -n 1 x", "x"),
            ("xargs -i x", "x"),
            ("sudo -u me -- -x", "-x"),
            ("bash -euo pipefail x", "x"),
            ("bash +eo pipefail +O extglob x", "x"),
            ("bash -o -c x", "x"),
            ("bash --rcfile f - -x", "-x"),
            ("sudo -u", ""),
        ] {
            assert_eq!(read(line), (rest.to_string(), None), "{line}");
        }
    }

    #[test]
    fn an_option_that_is_not_known_is_named() {
        for (line, option) in [
            ("timeout --sig KILL 9 x", "--sig"),
            ("timeout -fz 9 x", "-fz"),
            ("env --frob x", "--frob"),
            ("bash --frob x", "--frob"),
            ("caffeinate -q x", "-q"),
        ] {
            assert_eq!(read(line).1.as_deref(), Some(option), "{line}");
        }
        // With `=`, no other word can belong to it.
        assert_eq!(read("timeout --frob=1 9 x"), ("9 x".into(), None));
    }
}
