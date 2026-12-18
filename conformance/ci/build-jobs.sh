#!/usr/bin/env bash
# The first step of every Rust job: sets NO job, thread or worker number (user decisions 605 to 607, 612, 613, 652). CARGO_BUILD_JOBS,
# NEXTEST_TEST_THREADS, RUST_TEST_THREADS and the Vitest and Playwright worker variables stay with each tool's own default, the operating
# system shares the machine, and the runner's own capacity is the only number of jobs. A variable the caller set reaches every step as it is.
# It says what it saw (ER-27): the load and the memory available at the start of the job (`--reading` gives only that); `sccache-stats` logs the same two and the job's own memory peak at its end. The name
# stays because workflows owned by other branches call the action. The Rust command is `./dev ci build-jobs` (tools/paddock-dev/src/ci_build_jobs.rs);
# tools/paddock-dev/tests/it/build_jobs.rs holds the two equal. <split> is accepted and ignored.
set -euo pipefail

# What the host looks like right now, for the log at the start and the end of a job (ER-27, ER-33): the 1- and 5-minute load and the memory
# available. Here, in build-jobs.sh (the start); host/sccache-stats.sh (the end) asks it with `build-jobs.sh --reading`, so there is one reading. Its Rust twin is
# `host_reading` of tools/paddock-dev/src/ci_build_jobs.rs (throttle's reader, every OS); this one reads /proc and sysctl, so on a host with
# neither (native Windows, a Mac for the memory) a figure says "not measured". On Linux the OS's figure inside a container is the outer
# machine's (a container sees its host's /proc/meminfo); the job's own peak is logged apart by sccache-stats.
host_reading() {
  local load="" mem="" kb
  if [ -r /proc/loadavg ]; then
    # probe-quiet: a fallback chain; a failure goes to the next source and the answer below says "not measured"
    load=$(awk '{ printf "load %.2f %.2f (1 and 5 minutes)", $1, $2 }' /proc/loadavg 2>/dev/null) || load=""
  fi
  if [ -z "$load" ] && command -v sysctl >/dev/null 2>&1; then
    # probe-quiet: a fallback chain; a failure goes to the next source and the answer below says "not measured"
    load=$(sysctl -n vm.loadavg 2>/dev/null | tr -d '{}' | awk '{ printf "load %.2f %.2f (1 and 5 minutes)", $1, $2 }') || load=""
  fi
  [ -n "$load" ] || load="load not measured: this host did not give a load average"
  if [ -r /proc/meminfo ]; then
    # probe-quiet: a fallback chain; a failure leaves the answer below at "not measured"
    kb=$(awk '/^MemAvailable:/ { print $2 }' /proc/meminfo 2>/dev/null) || kb=""
    case "$kb" in '' | *[!0-9]*) ;; *) mem="memory available $((kb / 1024)) MB (as the OS reports it: in a container, the outer machine's)" ;; esac
  fi
  [ -n "$mem" ] || mem="memory available not measured: this host did not say"
  printf '%s, %s' "$load" "$mem"
}

# `build-jobs.sh --reading`: only the reading, for the end of the job (host/sccache-stats.sh).
if [ "${1:-}" = --reading ]; then host_reading; exit 0; fi
# The job's start marker (twin: ci_build_jobs::mark_job_start): a report older than it belongs to an earlier job on a kept build folder.
if [ -n "${RUNNER_TEMP:-}" ]; then
  { mkdir -p "$RUNNER_TEMP" && rm -f "$RUNNER_TEMP/.job-start" && : > "$RUNNER_TEMP/.job-start"; } || echo "::warning::build-jobs: the job start marker could not be made; the job's test results cannot be read from its reports" >&2
fi
echo "build-jobs: host at the start of the job: $(host_reading). No job, thread or worker number is set: every tool uses its own default and the runner's capacity is the only limit." >&2
