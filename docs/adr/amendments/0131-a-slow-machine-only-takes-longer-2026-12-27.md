# Amendment to ADR 0131 (2026-12-27): a slow machine only makes work take longer

- Status: Proposed (decision 1807 of 27 December 2026).
- Amends: ADR [0131](../0131-hangs-are-found-by-progress-no-wall-clock-decides-a-result.md) decisions 3 and 5, for programs that our code starts
  with `Limits::hang_guarded`, and the wait of ADR [0103](../0103-tests-bound-each-step-on-progress-and-reap-every-process-they-start.md)
  (amendment of roadmap 1821) for the programs of an abandoned phase.
- Enforcing checks: the tests of `crates/paddock-proc/src/run_watch.rs`, `run.rs`, `gone.rs` and `tree.rs`, and of
  `tools/paddock-dev/src/ci_host/phase.rs`, `cleanup.rs`, `ci_tool.rs`, `git.rs`, `download.rs` and `worktree/owners.rs`. C201 (a gate) asks for the reason of every fixed
  time that ends a wait in the tool and six crates (rule NEW-a-time-that-ends-a-wait-says-why).
- Evidence head (ADR 0091), read 2026-12-27: `origin/main` = `c74b250a8dc998d6158d9141d0bb8bbbaf13d427`. No claim here is about released code.

## What changes

A run without a time limit of its own ends in one of these ways, and goes on as long as it prints or reads and writes. A slow machine alone
leads to one of them only: silent computing that gets less than a quarter of a processor for an hour ends as "not known".

| What is seen | When it ends | Its answer |
|---|---|---|
| The program ends by itself and its output is closed | at once | its exit code |
| Nothing in the tree moves | after 5 minutes (`STALL`), as before | hung |
| It uses the processor, and nothing else happens | after 15 minutes **of processor time** (`SPIN`); before, 15 minutes of the clock | spins |
| Nobody can look at it for 5 minutes, and no output comes | then; before, never | not known |
| It asks again and again, with a little processor time, and prints nothing | after 60 minutes without output; before, after 15 minutes of the clock, as a spin | not known |
| It has ended, and a helper it left behind holds its output | 5 minutes after its own end; before, when the helper ended. What is left of the program's own tree is ended then, the helper too | its exit code, and the output is marked as not whole |

"Not known" is an answer of its own (`Output::not_known`). It never says that the program hung, and it is never a pass.

`paddock_proc::wait_gone` is the one wait for the end of programs that were told to end. It looks at all of them at once and gives up when no more
of them have ended for 5 minutes. After 10 s, and then every minute, it names whom it waits for. The end of an abandoned phase and the host clean-up use it.

`TreeEnding::unread` says when a list of programs could not be read. Such a program was perhaps never told to end, so the phase warns about it. Who
was only slow to end is not in it.

## Locks

`paddock_proc::waiting_lock` is the one wait for a file lock that another program holds. Twelve waits with ends from 15 s to more than 90 minutes use it now. The
kernel frees a lock when its holder ends, so the wait needs no short end.

- **The holder names itself** in `<lock>.holder`: process id, start time, since when, and what it does. The waiter says this at once and then every
  minute. The note is only for the message. When it is missing or its program has ended, the waiter says that the holder is not known.
- **The wait ends** when the same holder has held the lock for 60 minutes, counted look by look. A new holder starts the count again. A caller's own
  limit (`--max`) holds for the whole wait. A build folder's holder has the time of a whole row and 30 minutes more, as before.
- **Two that wait for each other** would wait until that end. So the order of the locks stands at the function, with the one pair that is known.
- Not in it: SQLite, the slots, the wait for a free machine, and the locks that nobody waits for (`InstanceLock`).

## Programs that the tools ask

About 100 program calls of `tools/paddock-dev` and those of `paddock-git` and `paddock-repo-graph` had a time of their own, from 20 s to 24 hours. They
end by the table above now. Three kinds of call differ:

- **A build** (cargo, npm, a generator, a check in another worktree) may be silent for 30 minutes, as a step of `./dev run`, and has no spin
  (`ci_tool::build_limits`).
- **A server that says nothing.** git and curl give up a connection on which less than 1 byte a second came for 5 minutes, and say so themselves
  (`git_env::NEVER_WAITS`; `download.rs`). A download has no total time any more. npm has the same 5 minutes as its own default
  (`fetch-timeout`, read from npm 11.19.1).
- **The time is the matter:** a caller's `--max`, a number that is only shown, a cache that is left out when it is slow. These keep a fixed time,
  with the reason beside it (`// clock: matter — ...`).

**A push that was cut** can have reached the server. The queue's, the trial's and the landing's push ask `git ls-remote` then: the commit is there, so the
push is done; it is not there yet, and can still arrive; or that is not known. In the last two cases the message says to look again before the next push.

**A phase of `kept-clone` or `stable-workspace`** ends when nothing of it moves for its limit (15 and 5 minutes). Before, it ended after that time, whatever it
did. While a program of the phase runs, the guard of that program judges it. Between programs the phase is alive as long as this process uses the processor
or reads and writes. A program that was ended by its guard makes the phase one that did not get on, also when the phase itself makes nothing of it.

**The reservation of a new worktree** holds the program that makes it (process id and start time). Before, it counted for 10 minutes, and a slower
`git worktree add` lost its place.

## What it costs

A program that nobody can look at, or whose output is held, costs 5 minutes, where it held its caller for ever. One that asks again and again is
found after 60 minutes, four times later than before. One that spins on a busy machine is found later too, because its processor time grows more
slowly. A program of the tools that hangs costs 5 minutes, where some calls gave up after 20 s to 2 minutes.
