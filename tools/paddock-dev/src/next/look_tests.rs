#![allow(clippy::unwrap_used)]
use super::*;
use devkit_next::{CheckIn, Finding, Kind, NotKnown, Quiet, What};

fn ran(stdout: &str) -> Ran {
    Ran {
        success: true,
        code: Some(0),
        how: "exit 0".into(),
        gave_up: false,
        stdout: Ok(stdout.into()),
        stderr: String::new(),
    }
}

fn of(ran: Result<Ran, String>) -> Looked {
    Looked::of(ran, &Secrets::of([("TIDE_TOKEN", "seven-bells-and-a-gale")]))
}

/// Everything that the watcher decides by crosses over. The reasons stay with whoever looked.
#[test]
fn an_answer_reads_as_it_was_written() {
    let settings = Settings {
        silence: Silence::parse("45m").unwrap(),
        every: CheckIn::Off,
        quiet: Quiet::parse("22:00-07:00").ok(),
    };
    let kind = Kind::Free {
        ready: 3,
        held: vec![7],
        by: Some(90),
    };
    let findings = vec![Finding { kind, since: Some(-1) }];
    let judged = Judged {
        findings: findings.clone(),
        not_known: vec![NotKnown {
            what: What::Runs,
            entries: vec![7],
            why: "lost",
        }],
        read: 5,
        ..Judged::default()
    };
    let mut out = Vec::new();
    let wrong = || (settings, "one\n is odd".to_string());
    tell(&mut out, || 12 * 60, wrong, |_| Ok(judged)).unwrap();
    let text = String::from_utf8(out).unwrap();
    let looked = of(Ok(ran(&text)));
    assert_eq!((looked.settings, looked.wrong.as_str()), (Some(settings), "one\n is odd"));
    let read = looked.judged.unwrap().unwrap();
    assert_eq!((read.findings, read.read), (findings, 5));
    assert_eq!((&read.not_known[0].what, &read.not_known[0].entries), (&What::Runs, &vec![7]));

    let mut out = Vec::new();
    tell(&mut out, || 23 * 60, wrong, |_| panic!("it is quiet")).unwrap();
    assert!(matches!(of(Ok(ran(&String::from_utf8(out).unwrap()))).judged, Ok(None)));
}

/// Every end without a whole answer has its reason, and the settings count as soon as they are there.
#[test]
fn a_look_without_a_whole_answer_says_why() {
    let mut out = Vec::new();
    let settings = || (Settings::default(), String::new());
    tell(&mut out, || 0, settings, |_| Err("the disk is gone".into())).unwrap();
    let whole = String::from_utf8(out).unwrap();
    let first = whole.lines().next().unwrap().to_string();
    let cut = &whole[..whole.len() - 5];
    let hung = Ran {
        success: false,
        gave_up: true,
        how: "timed out after 300 s".into(),
        ..ran(&first)
    };
    let odd = Ran {
        success: false,
        how: "exit 101".into(),
        stderr: "building\nthe mast is gone: seven-bells-and-a-gale\n\nnote: run with a backtrace\n".into(),
        ..ran(&whole)
    };
    let unread = Ran {
        stdout: Err("too long".into()),
        ..ran("")
    };
    let rows = [
        (Ok(ran(&whole)), true, "the disk is gone"),
        (Ok(hung), true, "timed out after 300 s"),
        (Ok(odd), true, "it ended with exit 101: the mast is gone: "),
        (Ok(ran(&first)), true, "before its answer was whole"),
        (Ok(ran(cut)), true, "can't be read"),
        (Ok(ran(&first[..9])), false, "before its answer was whole"),
        (Ok(ran("")), false, "before its answer was whole"),
        (Ok(unread), false, "too long"),
        (Err("git is not there".to_string()), false, "git is not there"),
    ];
    for (ran, known, why) in rows {
        let looked = of(ran);
        assert_eq!(looked.settings.is_some(), known, "{why}");
        let said = looked.judged.unwrap_err();
        assert!(
            said.contains(why) && !said.contains("bells") && !said.contains("note"),
            "{said}: {why}"
        );
    }
}

/// A program that can't be started is an answer too.
#[test]
fn a_look_that_can_not_begin_is_an_answer() {
    let ask = Ask {
        last: Settings::default(),
        helpers: Ok(0),
        watcher: (1, 1),
    };
    let calls = [
        (Err("no program".to_string()), "no program"),
        (Ok(ToolCall::new("/no/such/program")), "/no/such/program"),
    ];
    for (call, why) in calls {
        let look = UnderWay::begin(call, &ask, HashMap::new());
        let mut looked = None;
        paddock_testkit::wait::wait_until("the answer", || {
            looked = look.looked();
            looked.is_some()
        });
        let said = looked.unwrap().judged.unwrap_err();
        assert!(said.contains(why), "{said}");
    }
}

/// Its thread is gone without a word.
#[test]
fn a_look_that_broke_off_is_an_answer() {
    let look = UnderWay {
        held: Arc::default(),
        answer: channel().1,
    };
    let said = look.looked().unwrap().judged.unwrap_err();
    assert_eq!(said, "it broke off");
}

/// A list that can't be read once ends nothing early, and the next program is found too.
#[test]
fn what_is_below_a_look_ends_until_nothing_is_left() {
    let lists = std::cell::RefCell::new(vec![Some(vec![]), Some(vec![3]), None, Some(vec![1, 2])]);
    let ended = std::cell::RefCell::new(Vec::new());
    end_below(|| lists.borrow_mut().pop().unwrap(), |id| ended.borrow_mut().push(id));
    assert_eq!(ended.take(), [1, 2, 3]);
    assert!(lists.take().is_empty());
    // It has an end when the list never can be read.
    let asked = std::cell::Cell::new(0);
    let never = || {
        asked.set(asked.get() + 1);
        None::<Vec<u32>>
    };
    end_below(never, |_| ());
    assert_eq!(asked.get(), 40);
}

#[test]
fn a_look_says_what_may_still_run() {
    let mut done = Held::default().end_all(&mut |_| ());
    assert_eq!(not_ended(&done), [""; 0]);
    done.unidentified = 1;
    done.unread = vec!["it is locked".into()];
    let said = not_ended(&done).join("; ");
    assert!(
        said.contains("1 of its programs have no start time") && said.contains("not known: it is locked"),
        "{said}"
    );
}
