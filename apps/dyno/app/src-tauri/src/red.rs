//! Only on this branch: each guard can be taken out by its name, and its test has to notice that.

/// Whether this guard is out.
pub fn red(name: &str) -> bool {
    std::env::var("PADDOCK_RED").is_ok_and(|out| out == name)
}

#[cfg(test)]
mod tests {
    use std::process::{Command, Stdio};

    const FAULTS: &[(&str, &str)] = &[
        ("thing-any", "pages::alarms::tests::a_double_click_on_an_alarm_only_shows_it"),
        (
            "row-any",
            "pages::issues::tests::in_a_window::a_double_click_shows_the_issue_that_was_clicked",
        ),
    ];
    const HOLDS: &[(&str, &str)] = &[];

    fn run(test: &str, out: &str) -> (bool, String) {
        let me = std::env::current_exe().unwrap();
        let mut run = Command::new(me);
        run.args(["--exact", test, "--nocapture"])
            .env("PADDOCK_RED", out)
            .stdin(Stdio::null());
        let done = run.output().unwrap();
        let said = format!(
            "{}\n{}",
            String::from_utf8_lossy(&done.stdout),
            String::from_utf8_lossy(&done.stderr)
        );
        (done.status.success(), said)
    }

    /// Without a fault each test is green; with its own it is red, with its own message.
    #[test]
    fn each_fault_is_noticed() {
        let mut missed = Vec::new();
        // The control first, one by one.
        for (_, test) in FAULTS {
            let (green, said) = run(test, "");
            if !green || !said.contains("1 passed") {
                missed.push(format!("control: {test} is not green:\n{said}"));
            }
        }
        let start = |(name, test): &'static (&'static str, &'static str)| (*name, *test, std::thread::spawn(move || run(test, name)));
        let all: Vec<_> = FAULTS.iter().map(start).collect();
        for (name, test, ran) in all {
            let (green, said) = ran.join().unwrap();
            let lines: Vec<_> = said.lines().collect();
            let own = lines.iter().position(|l| l.contains("panicked at"));
            let own = own.map(|n| lines[n..lines.len().min(n + 4)].join(" | "));
            println!("RED {name}: {test}: {}", if green { "NOT NOTICED" } else { "noticed" });
            println!("    {}", own.clone().unwrap_or_else(|| "no message of its own".into()));
            if green || own.is_none() || !said.contains("1 failed") {
                missed.push(format!("{name}: {test}"));
            }
        }
        for (name, test) in HOLDS {
            for _ in 0..1 {
                // per-item: each run is a program of its own
                let (green, said) = run(test, name);
                println!("HOLDS {name}: {test}: {}", if green { "green" } else { "RED" });
                if !green || !said.contains("1 passed") {
                    missed.push(format!("holds: {name}: {test}:\n{said}"));
                }
            }
        }
        assert!(missed.is_empty(), "{}", missed.join("\n"));
    }
}
