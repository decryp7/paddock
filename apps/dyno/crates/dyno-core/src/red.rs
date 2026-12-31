//! Faults that are switched on by name, each at the place where a guard is called. Only on this measure/ branch.

use std::process::Command;

/// Whether the fault of this name is on.
pub fn red(name: &str) -> bool {
    std::env::var("DYNO_RED").is_ok_and(|on| on == name)
}

/// The machine stalls here: with `pause-<name>`, and with `old-<name>`, where the test has its former limit too.
pub fn pause(name: &str, secs: u64) {
    if red(&format!("pause-{name}")) || red(&format!("old-{name}")) {
        eprintln!("PAUSE {name} {secs} s");
        std::thread::sleep(std::time::Duration::from_secs(secs));
    }
}

/// Whether the tests have their former limits.
pub fn old() -> bool {
    std::env::var("DYNO_RED").is_ok_and(|on| on.starts_with("old-"))
}

fn reads(mut from: impl std::io::Read + Send + 'static) -> std::thread::JoinHandle<String> {
    std::thread::spawn(move || {
        let mut said = Vec::new();
        from.read_to_end(&mut said).unwrap();
        String::from_utf8_lossy(&said).into_owned()
    })
}

/// Runs one test of this program in a process of its own. Whether it passed, and what it said.
fn runs(test: &str, fault: &str) -> (bool, String) {
    let ran = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", test, "--nocapture"])
        .env("DYNO_RED", fault)
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    // Longer than the 10 minutes of the former stand-ins, shorter than nextest's 15.
    let mut ran = ran;
    let (out, err) = (reads(ran.stdout.take().unwrap()), reads(ran.stderr.take().unwrap()));
    let began = std::time::Instant::now();
    let green = loop {
        if let Some(status) = ran.try_wait().unwrap() {
            break status.success();
        }
        if began.elapsed().as_secs() > 700 {
            ran.kill().unwrap();
            ran.wait().unwrap();
            return (false, "running 1 test\npanicked at STILL RUNNING after 700 s".into());
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    };
    let said = [out, err].map(|s| s.join().unwrap()).concat();
    assert!(said.contains("running 1 test"), "{test} is not there: {said}");
    (green, said)
}

/// Each fault has to make its test red with these words, and without it the test has to be green.
pub fn proves(faults: &[(&str, &str, &str)]) {
    let bad: Vec<String> = std::thread::scope(|all| {
        let each: Vec<_> = faults
            .iter()
            .map(|(fault, test, words)| {
                all.spawn(move || {
                    let control = fault
                        .strip_prefix("old-")
                        .map_or("none".to_string(), |name| format!("pause-{name}"));
                    let (green, said) = runs(test, &control);
                    let paused = control == "none" || said.contains("PAUSE ");
                    if !green || !paused {
                        return Some(format!("{fault}: {test} with {control}: green {green}, paused {paused}: {said}"));
                    }
                    println!("PROOF {control}: {test}: green");
                    let (green, said) = runs(test, fault);
                    let told: String = said
                        .split_once("panicked at")
                        .map_or("nothing", |(_, told)| told)
                        .chars()
                        .take(500)
                        .collect();
                    let seen = !green && said.contains(words);
                    println!("PROOF {fault}: {test}: {}: {told}", if seen { "seen" } else { "NOT SEEN" });
                    (!seen).then(|| format!("{fault}: not noticed by {test}: {told}"))
                })
            })
            .collect();
        each.into_iter().filter_map(|one| one.join().unwrap()).collect()
    });
    println!("PROOFS {} of {} seen", faults.len() - bad.len(), faults.len());
    assert!(bad.is_empty(), "{}", bad.join("\n\n"));
}
