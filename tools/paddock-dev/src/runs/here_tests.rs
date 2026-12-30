use super::*;

const TEN: i64 = 1_798_624_800_000_000;

/// The events of a landing that waited for run 7, one line each: `(second after ten, step, "start" or its outcome, detail)`.
fn events(of: &[(u32, &str, &str, &str)], over: Option<&str>) -> String {
    let line = |rest: String, second: u32| {
        format!("{{\"@t\":\"2026-12-30T10:00:{second:02}Z\",\"SessionId\":\"land-1\",\"Branch\":\"a\",{rest}}}\n")
    };
    let mut text = line("\"Event\":\"run\",\"Run\":7".into(), 0);
    for (second, step, how, detail) in of {
        let rest = match *how {
            "start" => format!("\"Event\":\"start\",\"SpanId\":\"{step}\",\"Step\":\"{step}\""),
            how => format!(
                "\"Event\":\"end\",\"SpanId\":\"{step}\",\"Outcome\":\"{how}\",\"Detail\":{}",
                serde_json::json!(detail)
            ),
        };
        text += &line(rest, *second);
    }
    text + &over.map_or(String::new(), |how| {
        line(format!("\"Event\":\"branch-over\",\"Outcome\":\"{how}\""), 59)
    })
}

fn read(text: &str, now: Result<Option<&str>, &str>) -> (LandingEnd, Vec<Step>, Vec<Gap>) {
    let now = now.map(|id| id.map(str::to_string)).map_err(str::to_string);
    match of(Ok(Some(text)), now, 7, &Secrets::default()) {
        Here::Landing { end, steps, gaps } => (end, steps, gaps),
        other => panic!("{other:?}"),
    }
}

#[test]
fn a_landing_that_moved_main_says_when() {
    let text = events(
        &[
            (1, "wait", "start", ""),
            (9, "wait", "ok", "run 7 ended"),
            (10, "push-main", "start", ""),
            (20, "push-main", "ok", ""),
        ],
        Some("landed"),
    );
    let (end, steps, gaps) = read(&text, Ok(None));
    assert_eq!(end, LandingEnd::Landed(TEN + 20_000_000));
    let said: Vec<_> = steps.iter().map(|s| (s.name.as_str(), &s.outcome, s.ended.clone())).collect();
    assert_eq!(
        said,
        [
            ("wait", &Outcome::Passed, Ok(Some(TEN + 9_000_000))),
            ("push-main", &Outcome::Passed, Ok(Some(TEN + 20_000_000)))
        ]
    );
    assert!(gaps.is_empty());
}

#[test]
fn one_that_did_not_land_says_where_it_stopped_and_why() {
    let text = events(
        &[(1, "wait", "start", ""), (9, "wait", "failed", "the run is red")],
        Some("stopped"),
    );
    let (end, steps, _) = read(&text, Ok(None));
    assert_eq!(end, LandingEnd::DidNotLand("stopped in wait: the run is red".into()));
    assert_eq!(steps[0].outcome, Outcome::Failed);
}

/// A step without an end is one that goes on, one that was cut off, or one of which nobody knows it: never one that went well.
#[test]
fn a_step_without_an_end_is_told_by_whether_the_landing_runs() {
    let text = events(&[(1, "wait", "start", "")], None);
    let (end, steps, _) = read(&text, Ok(Some("land-1")));
    assert_eq!(
        (end, &steps[0].outcome, &steps[0].ended),
        (LandingEnd::Goes, &Outcome::Open, &Ok(None))
    );
    for (now, said) in [(Ok(Some("land-2")), "cut off"), (Ok(None), "cut off"), (Err("no list"), "no list")] {
        let (end, steps, _) = read(&text, now);
        let LandingEnd::NotKnown(why) = &end else { panic!("{end:?}") };
        assert!(why.as_str().contains(said), "{why}");
        assert!(matches!(steps[0].outcome, Outcome::NotKnown(_)) && steps[0].ended.is_err());
    }
}

/// The events of a landing whose first run was only a round of the failed jobs, from their own writer.
#[test]
fn only_the_last_run_that_a_landing_waited_for_decided_about_it() {
    use crate::land::{
        Step as Of,
        events::{Events, Outcome as How},
    };
    let now = std::sync::atomic::AtomicU64::new(TEN as u64);
    let clock = move || now.fetch_add(1_000_000, std::sync::atomic::Ordering::Relaxed);
    let mut ev = Events::new("land-1".into(), Box::new(clock), None, Box::new(|_| {}));
    let wait = |ev: &mut Events, branch, run| {
        ev.run(branch, run, "waits");
        let span = ev.start(Of::Wait, branch, "");
        ev.end(span, How::Ok, "");
    };
    wait(&mut ev, "a", 7);
    wait(&mut ev, "a", 8);
    let span = ev.start(Of::PushMain, "a", "");
    ev.end(span, How::Ok, "");
    ev.run("a", 10, "main's own run");
    ev.branch_over("a", "landed");
    wait(&mut ev, "b", 9);
    let text = ev.lines().join("\n");

    let names = |steps: &[Step]| steps.iter().map(|s| s.name.as_str().to_string()).collect::<Vec<_>>();
    let (end, steps, _) = read(&text, Ok(None));
    assert_eq!((end, names(&steps)), (LandingEnd::WentOn(8), vec!["wait".to_string()]));
    let Here::Landing { end, steps, .. } = of(Ok(Some(&text)), Ok(None), 8, &Secrets::default()) else {
        panic!("{text}")
    };
    assert!(matches!(end, LandingEnd::Landed(_)), "{end:?}");
    assert_eq!(names(&steps), ["wait", "wait", "push-main"]);
}

/// The step that reads the run's end went well, and what it read is for programs.
#[test]
fn a_landing_that_stopped_at_a_red_run_says_it_in_words() {
    let red = format!(
        "{:?}",
        crate::land::CiState::Red {
            run: 7,
            reason: "x".into()
        }
    );
    let text = events(&[(1, "verdict", "start", ""), (9, "verdict", "ok", &red)], Some("stopped"));
    let (end, ..) = read(&text, Ok(None));
    assert_eq!(end, LandingEnd::DidNotLand("stopped after it had read how the run ended".into()));
}

#[test]
fn a_damaged_file_and_one_that_nobody_could_read_are_said() {
    let text = events(&[(1, "wait", "start", "")], None) + "{\"@t\":";
    let (_, _, gaps) = read(&text, Ok(None));
    assert!(gaps[0].why.as_str().contains("1 line of its events cannot be read"), "{gaps:?}");
    let of = |found| of(found, Ok(None), 7, &Secrets::default());
    assert_eq!(of(Ok(None)), Here::NoLanding);
    assert_eq!(of(Err("no right".into())), Here::NotKnown("no right".into()));
}
