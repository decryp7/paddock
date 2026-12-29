# Amendment to ADR 0131 (2026-12-29): a clock that runs out is no answer

- Status: Proposed (roadmap 1855).
- Amends: ADR [0131](../0131-hangs-are-found-by-progress-no-wall-clock-decides-a-result.md) and its amendment
  [a slow machine only makes work take longer](0131-a-slow-machine-only-takes-longer-2026-12-27.md), for waits on servers, files, locks and processes.
- Enforcing checks: C201 (a gate, rule 138), and the tests beside each place: `crates/paddock-env/src/text_busy.rs`, and in `tools/paddock-dev/src/` `download.rs`, `local_sccache.rs`,
  `wait_lock.rs`, `slots.rs` and `start_check/tests.rs`.
- Evidence head (ADR 0091), read 2026-12-29: `origin/main` = `f9fdccd19b70577d35c5c54a62d079cd2339c058`. No claim here is about released code.

## What changes

**The end of a time has a third answer.** Whoever asks "is it there?" or "has it ended?" gets yes, no or not known. Only a certain "no" lets a program start a second
server, take over a lock or call a process ended.

**One number for a server that says nothing: five minutes (`paddock_proc::STALL`, defined in `paddock_env::patience`).** It holds for one connection without a byte, and for all tries together after
faults that can pass. A download that still sends goes on. A certain refusal, such as "not found" or a wrong address, ends at once.

**A wait is longer than the other side's own "no".** Windows refuses a connection to a port that nobody listens on after 2 s, Linux at once ([measured](../../benchmarks.md)). So a
question to this machine waits 5 s, and what is over then is "not known".

**C201 reads two forms more:** `connect_timeout`, and the limits `connect-timeout`, `max-time` and `ConnectTimeout` in a text that goes to curl or ssh. It asks for a reason as before.
There is no word that has to stand in front of the reason: a check can't tell whether it is true, and a reviewer reads the sentence.

## What it costs

- "Nobody listens" takes 2 s on Windows, where it took 0.3 s, once per question.
- While a server is down, a command that needs it takes up to five minutes to say so, where some gave up after 7 to 15 s.
- What stays: the short looks that only leave something out, such as the health check of the S3 store (5 s) and a lookup in the test cache (5 s). Each says so beside its time.
