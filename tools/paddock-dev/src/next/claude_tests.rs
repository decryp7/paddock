use super::*;
use devkit_next::helpers as working;

const SECRET: &str = "seven-bells-and-a-gale";

/// The fields that a real window sent on 29 December 2026.
fn stop(tasks: &str, jobs: &str) -> String {
    format!(
        r#"{{"background_tasks": {tasks}, "context_window": {{}}, "cwd": "/Users/...", "effort": {{}}, "hook_event_name": "Stop",
        "last_assistant_message": "{SECRET}", "model": "m", "permission_mode": "default", "prompt_id": "p",
        "scratchpad_dir": "/Users/...", "session_crons": {jobs}, "session_id": "abc123", "stop_hook_active": true,
        "transcript_path": "{SECRET}"}}"#
    )
}

fn task(kind: &str, status: &str) -> String {
    format!(r#"{{"id": "task-001", "type": "{kind}", "status": "{status}", "description": "{SECRET}", "agent_type": "scout"}}"#)
}

/// How many helpers and scheduled jobs a `Stop` tells of.
fn told(input: &str) -> (Fact<usize>, Fact<usize>) {
    let heard = heard(input).unwrap();
    assert!(heard.session == "abc123" && !format!("{heard:?}").contains(SECRET));
    match heard.what {
        Happened::TurnEnded { helpers, jobs } => (helpers, jobs),
        other => panic!("{other:?}"),
    }
}

#[test]
fn helpers_at_work_are_counted_and_programs_are_not() {
    type Row = (&'static [(&'static str, &'static str)], Result<usize, &'static str>);
    let rows: [Row; 9] = [
        (&[], Ok(0)),
        (&[("shell", "running"), ("monitor", "running"), ("MCP task", "?")], Ok(0)),
        (&[("subagent", "running"), ("shell", "running"), ("subagent", "running")], Ok(2)),
        (&[("workflow", "running"), ("cloud session", "running")], Ok(2)),
        // Whoever counts one at work needs no more.
        (&[("subagent", "running"), ("teammate", "running")], Ok(1)),
        (&[("teammate", "running")], Err("wait for a message")),
        (&[("subagent", "paused")], Err("a status that nobody")),
        (&[("subagent", "")], Err("a status that nobody")),
        (&[("subagent", "running"), ("local_dream", "running")], Err("a kind that nobody")),
    ];
    for (tasks, expected) in rows {
        let all: Vec<String> = tasks.iter().map(|(kind, status)| task(kind, status)).collect();
        let (helpers, jobs) = told(&stop(&format!("[{}]", all.join(",")), "[]"));
        assert_eq!(jobs, Fact::Is(0));
        match expected {
            Ok(count) => assert_eq!(helpers, Fact::Is(count), "{tasks:?}"),
            Err(why) => assert!(helpers.not_known().unwrap().contains(why), "{helpers:?}"),
        }
    }
    for lost in ["null", "{}", "[7]", r#"[{"id": "t"}]"#] {
        assert!(told(&stop(lost, "[]")).0.not_known().is_some(), "{lost}");
    }
    // What stands of a program beside its kind doesn't matter.
    assert_eq!(told(&stop(r#"[{"type": "shell", "status": 7}]"#, "[]")).0, Fact::Is(0));
    let job = format!(r#"{{"id": "cron-001", "schedule": "0 9 * * 1-5", "recurring": true, "prompt": "{SECRET}"}}"#);
    assert_eq!(told(&stop("[]", &format!("[{job}, {job}]"))).1, Fact::Is(2));
    for lost in ["null", "7"] {
        assert!(told(&stop("[]", lost)).1.not_known().is_some(), "{lost}");
    }
}

#[test]
fn a_person_and_the_limit_stop_the_wake_ups_and_other_ends_do_not() {
    let rows = [
        ("StopFailure", r#""error": "rate_limit""#, Happened::Paused(Pause::Limit)),
        ("StopFailure", r#""error": "server_error""#, Happened::Failed),
        ("StopFailure", r#""reason": "moon""#, Happened::Failed),
        ("StopFailure", r#""error": "rate_limit", "agent_id": "a1""#, Happened::Nothing),
        ("Interrupt", r#""source": "user", "agent_id": "a1""#, Happened::Nothing),
        ("Stop", r#""agent_id": "a1""#, Happened::Nothing),
        ("StopFailure", r#""error": 7"#, Happened::Failed),
        (
            "Interrupt",
            r#""source": "user", "reason": "stop""#,
            Happened::Paused(Pause::Stopped),
        ),
        ("Interrupt", r#""source": "session""#, Happened::Failed),
        ("Interrupt", r#""source": "system""#, Happened::Failed),
        ("Interrupt", r#""source": "moon""#, Happened::Paused(Pause::Stopped)),
        ("Interrupt", r#""source": 7"#, Happened::Paused(Pause::Stopped)),
        ("Interrupt", r#""reason": "stop""#, Happened::Paused(Pause::Stopped)),
    ];
    for (event, more, expected) in rows {
        let input = format!(
            r#"{{"session_id": "abc123", "hook_event_name": "{event}", {more}, "error_details": "{SECRET}", "last_assistant_message": "{SECRET}"}}"#
        );
        let expected: Happened = expected;
        let heard = heard(&input).unwrap();
        assert_eq!((heard.session.as_str(), heard.what), ("abc123", expected), "{more}");
    }
}

#[test]
fn another_input_is_refused_and_its_words_are_not_repeated() {
    let whole = stop("[]", "[]");
    let rows = [
        (whole.replace("\"Stop\"", "\"SubagentStop\""), "hook_event_name"),
        (whole.replace("\"abc123\"", "7"), "(Data, line"),
        (whole.replace("\"abc123\"", &format!("[\"{SECRET}\"]")), "the input"),
        (format!("\"{SECRET}\""), "the input"),
        (whole.replace("abc123", ""), "session_id"),
        (whole[..whole.len() - 1].to_string(), "Eof"),
        (String::new(), "Eof"),
    ];
    for (input, expected) in rows {
        let why = heard(&input).unwrap_err();
        assert!(why.contains(expected) && !why.contains(SECRET), "{why}");
    }
    let odd = paddock_testkit::never_panics(&paddock_testkit::corpus(whole.as_bytes()), |t| {
        let said = heard(&String::from_utf8_lossy(t));
        assert!(!format!("{said:?}").contains(SECRET));
    });
    assert!(odd.is_empty());
}

/// Two windows, and the second one is ours. The first one has the same conversation open.
fn list(more: &str) -> String {
    format!(
        r#"[{{"pid": 1, "sessionId": "abc123", "name": "{SECRET}", "kind": "interactive", "cwd": "/{SECRET}", "status": "idle"}},
        {{"pid": 2, "sessionId": "abc123", "name": "{SECRET}", "waitingFor": "{SECRET}", {more}}}]"#
    )
}

/// What the list says of the session's turn, and whether it may be woken.
#[test]
fn an_open_question_holds_the_wake_up_back_and_an_unknown_answer_too() {
    let idle = list(r#""status": "idle""#);
    let rows = [
        (idle.clone(), Some(0), Some(true)),
        (list(r#""status": "busy""#), None, Some(true)),
        // The other window with the same number is idle.
        (list(r#""status": "waiting""#), None, Some(false)),
        (list(r#""status": "asleep""#), None, None),
        (list(r#""status": null"#), None, None),
        // What else stands of ours in another form changes neither.
        (list(r#""status": "idle", "kind": 7, "cwd": 7"#), Some(0), Some(true)),
        // After `/clear` the number is new and the process the same.
        (idle.replace("abc123", "new"), Some(0), Some(true)),
        (idle.replace("\"pid\": 2", "\"pid\": 3"), None, None),
        (idle.replace("\"pid\": 1", "\"pid\": 2"), None, None),
        // Another entry that can't be read spoils nothing but itself.
        (idle.replace("\"pid\": 1", &format!("\"pid\": \"{SECRET}\"")), Some(0), Some(true)),
        (idle.replace("\"kind\": \"interactive\"", "\"kind\": [7]"), Some(0), Some(true)),
        (idle.replacen('[', &format!("[\"{SECRET}\", "), 1), Some(0), Some(true)),
        (idle.replace("\"pid\": 2", "\"pid\": \"2\""), None, None),
        ("no list".into(), None, None),
        ("{}".into(), None, None),
    ];
    let judged = |window: &Window| {
        assert!(!format!("{window:?}").contains(SECRET), "{window:?}");
        let end = Fact::Is(TurnEnd {
            at: 100,
            helpers: Fact::Is(0),
        });
        let helpers = working(&Claude { end, window }, 100);
        (helpers.is().copied(), window.may_wake().is().copied())
    };
    for (text, helpers, may) in rows {
        assert_eq!(judged(&Window::of(Ok(&text), 2)), (helpers, may), "{text}");
    }
    assert_eq!(judged(&Window::of(Err("claude didn't answer"), 2)), (None, None));
    // Ours may be the one that can't be read.
    for (text, unread) in [("[7]", true), (r#"[{"pid": "2"}]"#, true), (r#"[{"pid": 1}]"#, false)] {
        let may = Window::of(Ok(text), 2).may_wake();
        assert_eq!(may.not_known().unwrap().contains("one entry there can't be read"), unread, "{text}");
    }
}

#[test]
fn only_a_window_in_the_main_checkout_is_watched() {
    let main = |folder: &Path| match folder.to_str() {
        Some("/main") => Fact::Is(true),
        Some("/lost") => Fact::NotKnown("git doesn't answer"),
        _ => Fact::Is(false),
    };
    let rows = [
        (r#""kind": "interactive", "cwd": "/main""#, Some(true)),
        (r#""kind": "interactive", "cwd": "/main", "status": 7"#, Some(true)),
        (r#""kind": "interactive", "cwd": "/trees/work""#, Some(false)),
        (r#""kind": "interactive", "cwd": "/lost""#, None),
        (r#""kind": "interactive""#, None),
        (r#""kind": "background", "cwd": "/main""#, Some(false)),
        (r#""kind": "moon", "cwd": "/main""#, None),
        (r#""cwd": "/main""#, None),
    ];
    for (more, expected) in rows {
        let said = Window::of(Ok(&list(more)), 2).may_be_watched(main);
        assert_eq!(said.is().copied(), expected, "{more}");
        assert_eq!(said.not_known().is_some(), expected.is_none(), "{more}");
    }
    assert!(Window::of(Ok("[]"), 2).may_be_watched(main).not_known().is_some());
}
