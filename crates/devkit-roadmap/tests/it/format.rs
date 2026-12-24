//! The files: read back as written, one fixed form, and every fault with its line.

use crate::common::{decision, entry, now, with_branch};
use devkit_roadmap::{Cleared, Settings, State, parse, parse_new, render};

fn full() -> devkit_roadmap::Entry {
    let mut e = with_branch(7, State::Landing);
    e.serves = vec![1];
    e.needs = vec![2, 3];
    e.owner = Some("maintainer".into());
    e.adr = vec!["docs/0004".into()];
    e.cleared = Some(Cleared {
        head: "98ecb7f4f8".into(),
        review: "review.md".into(),
        at: now().at,
    });
    e.urgent = Some("the server is down".into());
    e.hours = Some(2.5);
    e.due = Some(now().today);
    e.source = Some("a \"quoted\" word, a \\ and a # sign".into());
    e.done_when = Some("the page opens".into());
    e.evidence = Some("run 12".into());
    e.note = Some("line one\nline 'two' # no comment\n\ttab \u{7f} \u{1f980}".into());
    e.tags = vec!["speed".into()];
    e
}

#[test]
fn what_is_written_is_read_back_and_written_the_same_again() {
    let mut entries = vec![
        decision(1),
        entry(2, State::Next),
        entry(3, State::Inbox),
        full(),
    ];
    entries[2].hours = Some(3.0);
    // Texts that a careless writer breaks.
    for (n, text) in [
        "'''",
        "\"\"\"",
        "a\r\nb",
        "\\",
        "ends with \"",
        "= [x]",
        "#",
        "\u{0}",
    ]
    .iter()
    .enumerate()
    {
        let mut e = entry(100 + n as u32, State::Inbox);
        e.note = Some((*text).into());
        entries.push(e);
    }
    let text = render(&entries);
    let read: Vec<_> = parse("roadmap.toml", &text)
        .unwrap()
        .into_iter()
        .map(|(_, e)| e)
        .collect();
    assert_eq!(read, entries);
    assert_eq!(render(&read), text);
    assert!(
        text.contains("\nhours = 3\n") && text.contains("\nhours = 2.5\n"),
        "{text}"
    );
    assert!(text.contains("\ncleared = { head = \"98ecb7f4f8\", review = \"review.md\", at = 2026-03-02T09:00:00+08:00 }\n"), "{text}");
}

/// The next write would lose any comment but the tool's own first line, so it is refused, wherever it stands.
#[test]
fn only_the_tools_own_first_line_is_a_comment_and_strings_may_hold_the_sign() {
    let body = "[[entry]]\nid = 1\ntitle = \"no # comment\"\nstate = \"next\"\nadded = 2026-03-02\nnote = '''\n# not one either\n'''\n";
    let own = render(&[]);
    let read = parse("roadmap.toml", &format!("{own}\n{body}")).unwrap();
    assert_eq!(read[0].0, 4, "the line its table begins on");
    for (text, line) in [
        (format!("# mine\nformat = 1\n{body}"), 1),
        (format!("{own}# mine\n{body}"), 3),
        (format!("format = 1 # one\n{body}"), 1),
    ] {
        let no = parse("roadmap.toml", &text).unwrap_err();
        assert!(
            no.line == Some(line) && no.next.contains("`note`"),
            "{no}\n{text}"
        );
    }
}

/// A later version adds commands for questions; the word is part of the format, so this version reads such a file.
#[test]
fn a_question_is_read_and_written_back() {
    let mut e = entry(1, State::Next);
    e.kind = devkit_roadmap::Kind::Question;
    let text = render(&[e.clone()]);
    assert!(text.contains("kind = \"question\""), "{text}");
    assert_eq!(parse("roadmap.toml", &text).unwrap()[0].1, e);
}

/// Every fault names its line: the table is `(what is written instead, the line, a word of the message)`.
#[test]
fn a_fault_names_its_line_and_the_next_step() {
    let good =
        "format = 1\n\n[[entry]]\nid = 1\ntitle = \"a\"\nstate = \"next\"\nadded = 2026-03-02\n";
    assert_eq!(parse("roadmap.toml", good).unwrap().len(), 1);
    for (text, line, word) in [
        (good.replace("\"next\"", "\"waiting\""), Some(6), "waiting"),
        (good.replace("title", "titel"), Some(5), "titel"),
        (good.replace("\"a\"", "\"a"), Some(5), ""),
        (good.replace("added = 2026-03-02\n", ""), Some(3), "added"),
        (
            good.replace("state", "kind = \"idea\"\nstate"),
            Some(6),
            "idea",
        ),
        (format!("{good}# a comment\n"), Some(8), "comment"),
        (good.replace("id = 1", "id = 1 # first"), Some(4), "comment"),
        (good.replace("format = 1", "format = 2"), None, "format 2"),
        (good.replace("format = 1", ""), None, "format"),
        (good.replace("format = 1", "format = 0"), None, "format 0"),
    ] {
        let problem = parse("roadmap.toml", &text).unwrap_err();
        assert_eq!(problem.line, line, "{problem}\n{text}");
        assert!(
            problem.what.contains(word) && !problem.next.is_empty(),
            "{problem}"
        );
        assert!(problem.to_string().starts_with("roadmap.toml"), "{problem}");
    }
}

#[test]
fn a_newer_file_is_called_newer_even_when_its_keys_are_unknown() {
    let problem = parse("roadmap.toml", "format = 2\nboards = []\n").unwrap_err();
    assert!(problem.next.contains("update the tool"), "{problem}");
}

#[test]
fn many_entries_to_add_come_from_a_file_without_numbers() {
    let read = parse_new(
        "scan.toml",
        "format = 1\n[[entry]]\ntitle = \"a\"\nhours = 2\n[[entry]]\ntitle = \"b\"\n",
    )
    .unwrap();
    assert_eq!(read.len(), 2);
    assert_eq!(read[0].hours, Some(2.0));
    assert!(
        parse_new(
            "scan.toml",
            "format = 1\n[[entry]]\ntitle = \"a\"\nstate = \"done\"\n"
        )
        .is_err()
    );
}

#[test]
fn settings_have_defaults_and_refuse_what_they_do_not_know() {
    let s = Settings::parse("settings.toml", "format = 1\n").unwrap();
    assert_eq!(
        (s.limits.building, s.limits.review, s.name(State::Building)),
        (1, 1, "building")
    );
    let s = Settings::parse(
        "settings.toml",
        "format = 1\nme = \"maintainer\"\ntags = [\"docs\"]\nlimits = { building = 2 }\nnames = { building = \"doing\" }\n",
    )
    .unwrap();
    assert_eq!(
        (s.limits.building, s.limits.review, s.name(State::Building)),
        (2, 1, "doing")
    );
    for bad in [
        "format = 1\nlimit = 2\n",
        "format = 1\nnames = { waiting = \"x\" }\n",
        "me = \"a\"\n",
        "format = 9\n",
    ] {
        assert!(Settings::parse("settings.toml", bad).is_err(), "{bad}");
    }
}

#[test]
fn no_text_makes_a_reader_panic() {
    let seed = render(&[full()]);
    let settings = "format = 1\nme = \"a\"\nlimits = { building = 2 }\n";
    let text = |b: &[u8]| String::from_utf8_lossy(b).into_owned();
    paddock_testkit::assert_never_panics(&[seed.as_bytes()], |b| {
        (
            parse("f", &text(b)).is_ok(),
            parse_new("f", &text(b)).is_ok(),
        )
    });
    paddock_testkit::assert_never_panics(&[settings.as_bytes()], |b| {
        Settings::parse("f", &text(b)).is_ok()
    });
}
