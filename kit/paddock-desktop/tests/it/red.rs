//! Only on this branch: takes out one guard after another, and its test has to notice that.

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::print_stdout, reason = "a test ends at its first fault")]
mod tests {
    use std::process::{Command, Stdio};

    const FAULTS: &[(&str, &str)] = &[("cross-own", "notices::quick_clicks_on_one_spot_close_one_message_after_the_other")];

    // Only this program itself, on this branch.
    #[allow(clippy::disallowed_methods)]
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
        assert!(missed.is_empty(), "{}", missed.join("\n"));
    }
}
