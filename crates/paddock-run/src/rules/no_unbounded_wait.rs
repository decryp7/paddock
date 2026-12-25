//! no-unbounded-wait (ER-32): a `while` or `until` loop that sleeps and nothing ends but its own condition.
//!
//! `until [ -f done ]; do sleep 5; done` waits forever when the file never appears. ER-32 wants every wait to end at a maximum
//! duration. A bound counts only when it bounds the loop: a `timeout` (or `gtimeout`) command whose nested shell (`bash -c '...'`, or
//! a heredoc to a shell) holds the whole loop, so that the loop is cut off when the time is up. A `timeout` on one command inside
//! the loop (`until timeout 2 curl x; do sleep 1; done`) bounds a single poll, and `--max` on a poll bounds nothing here: both are
//! refused. The way to wait with a maximum is `./dev wait ... --max`, which has no loop in the command, or `for i in $(seq N)`, which
//! is not a `while` or `until` loop.
//!
//! The rule reads each loop through [`crate::rules::loops`]: a `sleep` in the condition or the body of a `while` or `until` loop
//! (including its substitutions, backticks and nested shells, and after a `for` loop inside it), when the loop is not
//! [`Loop::timeout_wrapped`]. A loop that a `timeout` wraps inside this loop ends by itself, so its `sleep` is not this loop's
//! ([`Loop::wrapped_inside`]).
//!
//! A `while` loop that counts or looks at the clock does end, but its condition is not read (39 of 56 recorded refusals were such): a counted
//! `for` loop says the same and passes.
//!
//! A line that runs beside the session (Claude Code's `Monitor`) may wait: nobody waits for it, and the tool has a limit of its own.
//!
//! Known gap: variables and functions that build the loop are not read (ADR 0083 D7).

use crate::rules::lex::{Item, basename};
use crate::rules::loops::{Kind, Loop, loops};
use crate::rules::{Ask, Rule};

/// Refuses a sleeping `while` or `until` loop that no `timeout` wraps.
pub struct NoUnboundedWait;

const SEEN: &str = "This loop may wait forever: this check cannot see its end, and a limit on one look does not end the loop.";

impl Rule for NoUnboundedWait {
    fn check(&self, ask: &Ask) -> Option<String> {
        let script = ask.script.filter(|_| !ask.beside)?;
        let sleeps_unbounded = |lp: &Loop| {
            lp.kind != Kind::For
                && !lp.timeout_wrapped
                && lp
                    .commands()
                    .filter(|at| !lp.wrapped_inside.contains(at))
                    .any(|at| match &script.items[at] {
                        Item::Cmd(cmd) => cmd
                            .command()
                            .first()
                            .is_some_and(|w| basename(&w.text) == "sleep"),
                        _ => false,
                    })
        };
        loops(script)
            .iter()
            .any(sleeps_unbounded)
            .then(|| SEEN.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn denies(cmd: &str) -> bool {
        crate::rules::try_out::verdict(&NoUnboundedWait, cmd).is_some()
    }

    #[test]
    fn a_sleeping_until_or_while_loop_without_a_wrapping_timeout_is_refused() {
        for line in [
            "until [ -f /tmp/done ]; do sleep 5; done",
            "while [ ! -f /tmp/done ]; do sleep 1; done",
            "while true; do echo waiting; sleep 2; done",
            "until curl -sf localhost:3000; do\n  sleep 1\ndone",
            "cd /x && until test -f y; do /bin/sleep 1; done",
            "bash -c 'until test -f y; do sleep 1; done'",
            "until test -f y; do sleep 1; done; echo ok",
            // a bound on one poll or one command is not a bound on the wait
            "until timeout 2 curl -sf localhost; do sleep 1; done",
            "while true; do timeout 5 curl x; sleep 1; done",
            "until ./dev wait --file y --line done --max 60s; do sleep 1; done",
            "until x --max=5; do sleep 1; done",
            "while true; do timeout 5 bash -c 'sleep 1'; done",
            // a for loop's `done` does not close the while loop
            "while true; do for i in 1 2; do :; done; sleep 1; done",
            "until x; do for i in 1; do for j in 1; do :; done; done; sleep 1; done",
            // the timeout must be the command, not a word of another command
            "echo timeout; while true; do sleep 1; done",
            "echo timeout 60 bash -c 'x'; until a; do sleep 1; done",
            // the sleep is in the condition, a substitution, a backtick or a nested shell of the loop
            "while sleep 1; do :; done",
            "until test -f y; do x=$(sleep 1); done",
            "until test -f y; do x=`sleep 1`; done",
            "until test -f y; do bash -c 'sleep 1'; done",
            "until test -f y; do\n:\nsleep 1\ndone",
            // the substitution runs before the timeout does: it is not wrapped by it
            "timeout 5 curl \"$(until a; do sleep 1; done)\"",
            "timeout 5 curl `until a; do sleep 1; done`",
        ] {
            assert!(denies(line), "{line}");
        }
    }

    #[test]
    fn a_timeout_around_the_whole_loop_bounds_the_wait() {
        for line in [
            "timeout 60 bash -c 'until test -f y; do sleep 1; done'",
            "timeout 60s sh -c 'while true; do sleep 1; done'",
            "gtimeout 60 bash -c 'until test -f y; do sleep 1; done'",
            "timeout -s KILL 60 bash -c 'until test -f y; do sleep 1; done'",
            "sudo timeout 60 bash -c 'until test -f y; do sleep 1; done'",
            "timeout 60 bash <<EOF\nuntil test -f y; do sleep 1; done\nEOF",
            "timeout 60 bash -c 'while a; do for i in 1; do :; done; sleep 1; done'",
            // a substitution in the command line is not the loop, and a wrapped inner wait is not the outer loop's sleep
            "timeout 120 bash -c \"until curl -sf localhost:$(cat port); do sleep 1; done\"",
            "timeout $(echo 60) bash -c 'until a; do sleep 1; done'",
            "while read h; do timeout 30 bash -c \"until ping -c1 $h; do sleep 1; done\"; done < hosts",
        ] {
            assert!(!denies(line), "{line}");
        }
    }

    #[test]
    fn other_loops_and_other_sleeps_are_allowed() {
        for line in [
            "sleep 5",
            "for i in 1 2 3; do sleep 1; done",
            "for i in $(seq 30); do test -f y && break; sleep 1; done",
            "while read l; do echo $l; done < f",
            "until test -f y; do :; done",
            "while a; do :; done; sleep 1",
            "while a; do for i in 1; do :; done; done; sleep 1",
            "echo 'until x; do sleep 1; done'",
            "cat <<EOF\nuntil x; do sleep 1; done\nEOF",
            "./dev wait --file y --line done --max 60s",
        ] {
            assert!(!denies(line), "{line}");
        }
    }
}
