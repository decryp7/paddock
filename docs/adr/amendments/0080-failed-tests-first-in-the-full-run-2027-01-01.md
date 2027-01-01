# Amendment to ADR 0080 (2027-01-01): failed tests run first inside the full run, not in a round of their own

- Status: Proposed (decision 1994).
- Amends: ADR [0080](../0080-ci-at-the-speed-of-the-critical-path.md) D1 and section 5, point 1. The rest of the record stays.
- Enforcing checks: `tools/paddock-dev/tests/it/run_test_workflow.rs` (`what_failed_last_runs_first_in_each_job_that_tests_and_nothing_else_asks_for_it`: the step stands before Clippy and the
  tests in the jobs `paddock-dev`, `kit`, `crate` and `app`), `tools/paddock-dev/tests/it/ci_step.rs` (`a_test_that_fails_again_ends_the_job_with_and_without_a_record`),
  `tools/paddock-dev/src/ci_runs/green/tests.rs` (`a_job_that_left_steps_out_is_never_green_although_only_a_flaky_test_failed`).
- Evidence head (ADR 0091), read 2027-01-01: `origin/main` = `ce88932bee`, and `feat/first-red` = `a0986e2005`, which holds the three checks and lands with this text. No claim here is about released code.

## What D1 said

After a red run, a fix round repeats only the failed jobs and, inside them, only the failed tests. When every round is green, one full run follows, and that one lands.

## What holds now

- After a red run you repair, run those tests locally, push once and send the full run again. There is no separate round before it.
- `./dev ci dispatch` finds the branch's last red run and hands its number to the new one. The jobs named above run the tests that failed there first, and then everything.
- A job ends early only when such a test fails at both tries. A job that left steps out is never green, whatever ended it.
- What is unchanged: nothing lands without one complete green run of the exact final commit (ER-8). Repeating only the failed jobs of the same commit is for a proven infrastructure fault (ER-10).
- `since_run` stays as an input for a run by hand that repeats only what failed. It never counts for a landing.

## Why

The round was a run of its own: it built everything again, and after it the full run built and tested everything once more. With the failed tests first in the full run, a repair that did not work is
seen as early as in the round, and one that worked needs one run instead of two.

## What it costs

The failed tests run twice in a job that goes on: once at its start and once with all the others.
