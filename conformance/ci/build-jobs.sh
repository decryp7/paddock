#!/usr/bin/env bash
# The first step of every Rust job: sets NO job, thread or worker number (user decisions 605 to 607, 612, 613, 652). CARGO_BUILD_JOBS,
# NEXTEST_TEST_THREADS, RUST_TEST_THREADS and the Vitest and Playwright worker variables stay with each tool's own default, the operating
# system shares the machine, and the runner's own capacity is the only number of jobs. A variable the caller set reaches every step as it is.
# It says what it saw (ER-27): the load at the start of the job; `sccache-stats` logs the load and the job's memory at its end. The name
# stays because workflows owned by other branches call the action. The Rust command is `./dev ci build-jobs` (tools/paddock-dev/src/ci_build_jobs.rs);
# tools/paddock-dev/tests/it/build_jobs.rs holds the two equal. <split> is accepted and ignored.
set -euo pipefail

load=""
if [ -r /proc/loadavg ]; then
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the answer below says "not measured"
  load=$(awk '{ printf "load %.2f %.2f (1 and 5 minutes)", $1, $2 }' /proc/loadavg 2>/dev/null) || load=""
fi
if [ -z "$load" ] && command -v sysctl >/dev/null 2>&1; then
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the answer below says "not measured"
  load=$(sysctl -n vm.loadavg 2>/dev/null | tr -d '{}' | awk '{ printf "load %.2f %.2f (1 and 5 minutes)", $1, $2 }') || load=""
fi
[ -n "$load" ] || load="load not measured: neither /proc/loadavg nor vm.loadavg could be read"
echo "build-jobs: host at the start of the job: $load. No job, thread or worker number is set: every tool uses its own default and the runner's capacity is the only limit." >&2
