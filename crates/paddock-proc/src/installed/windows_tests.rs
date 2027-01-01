//! What Windows answers about a program that is just ending (a measurement, never lands).

use super::native::WindowsMachine;
use super::{Held, Machine, OpenFailure};
use std::collections::BTreeMap;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::time::{Duration, Instant};

#[test]
fn what_is_said_of_a_program_that_is_just_ending() {
    let stop = AtomicBool::new(false);
    let working = AtomicUsize::new(6);
    let seen = std::thread::scope(|s| {
        for _ in 0..6 {
            s.spawn(|| {
                for _ in 0..60 {
                    let out = std::process::Command::new("cmd.exe")
                        .args(["/c", "exit"])
                        .status();
                    assert!(out.is_ok());
                }
                if working.fetch_sub(1, Ordering::SeqCst) == 1 {
                    stop.store(true, Ordering::SeqCst);
                }
            });
        }
        let looks: Vec<_> = (0..2)
            .map(|_| {
                s.spawn(|| {
                    let mut m = WindowsMachine::default();
                    let mut seen: BTreeMap<String, (usize, Duration)> = BTreeMap::new();
                    while !stop.load(Ordering::SeqCst) {
                        for c in m.processes().unwrap() {
                            if !c.image.eq_ignore_ascii_case("cmd.exe") {
                                continue;
                            }
                            let began = Instant::now();
                            let what = match m.open(c.pid, false) {
                                Err(OpenFailure::Gone) => "gone".to_string(),
                                Err(OpenFailure::Denied(code)) => {
                                    // How long until the system says something else.
                                    let mut then = "still refused after 2 s".to_string();
                                    while began.elapsed() < Duration::from_secs(2) {
                                        match m.open(c.pid, false) {
                                            Err(OpenFailure::Denied(_)) => std::thread::yield_now(),
                                            Err(OpenFailure::Gone) => {
                                                then = "then gone".into();
                                                break;
                                            }
                                            Ok(_) => {
                                                then = "then opened".into();
                                                break;
                                            }
                                        }
                                    }
                                    format!("first open refused {code}, {then}")
                                }
                                Ok(h) => {
                                    let path = h.image().is_some();
                                    let (ended, _) = m.wait_exit(&h, Duration::ZERO);
                                    let end = match m.open(c.pid, true) {
                                        Ok(_) => "opens to end".to_string(),
                                        Err(OpenFailure::Gone) => "gone to end".to_string(),
                                        Err(OpenFailure::Denied(code)) => {
                                            let (now, _) = m.wait_exit(&h, Duration::ZERO);
                                            format!("refused to end {code}, ended={now}")
                                        }
                                    };
                                    let (later, _) = m.wait_exit(&h, Duration::from_secs(2));
                                    format!(
                                        "path={path} ended={ended} {end}; ended within 2 s={later}"
                                    )
                                }
                            };
                            let e = seen.entry(what).or_default();
                            e.0 += 1;
                            e.1 = e.1.max(began.elapsed());
                        }
                    }
                    seen
                })
            })
            .collect();
        looks
            .into_iter()
            .map(|l| l.join().unwrap())
            .collect::<Vec<_>>()
    });
    panic!("MEASURED (count, longest): {seen:#?}");
}
