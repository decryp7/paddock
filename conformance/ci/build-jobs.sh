#!/usr/bin/env bash
# CARGO_BUILD_JOBS for a CI job: the one place CI sets it (ER-22). The build-jobs action runs it as an early step of a job
# (before job-isolation, which builds paddock-dev), and setup-rust runs it when no earlier step did, so every Rust job has it.
# A conformance test (conformance/test/ci-actions.test.mjs) fails when a workflow, action or CI script sets CARGO_BUILD_JOBS
# itself, passes a fixed -j/--jobs to cargo, or runs cargo in a job without build-jobs or setup-rust.
#
#   build-jobs.sh [<split>]   writes CARGO_BUILD_JOBS=<n> to $GITHUB_ENV (or prints it when GITHUB_ENV is unset), or leaves
#                             it unset where the runner class keeps cargo's own default; says why on stderr. <split>: how
#                             many builds this job runs at once (cargo mutants --jobs N), each getting 1/<split> of the share.
#
# The agents' local cap of 2 (ER-24) is for the shared developer Mac; a CI runner gets its share of the host:
#
#   1. PADDOCK_CI_BUILD_JOBS (a runner's runner.envs), a whole number >= 1: used as it is (divided by <split>).
#   2. Otherwise the smaller of
#        cores:  (the host's cores - PADDOCK_CI_RESERVED_CORES) / PADDOCK_CI_JOBS_PER_HOST
#        memory: (the host's RAM - PADDOCK_CI_RESERVED_RAM_MB) / (PADDOCK_CI_JOBS_PER_HOST x PADDOCK_CI_RUSTC_MB)
#      divided by <split>, at least 1. PADDOCK_CI_RUSTC_MB defaults to 1536, an estimate (about 1 GB per debug rustc plus
#      a margin), not a measurement: the A/B in docs/benchmarks.md (Gaps) is to measure it.
#      Without the runner.envs, the runner class's declared layout: docs/ci-fleet.toml (jobs per host, cores kept, RAM kept, the
#      documented cores; user decision 175, 2026-11-30), read by fleet_read below from the file itself (never through ./dev, which would build the tool
#      in this step); tests/it/ci_fleet.rs holds it equal to the Rust reader. This script holds no copy of those numbers. When the
#      file cannot be read the layout is not held (ER-33): a ::warning:: says so and CARGO_BUILD_JOBS stays unset, as it does for a host whose cores cannot be counted.
#
# NEXTEST_TEST_THREADS, written with CARGO_BUILD_JOBS and divided by <split>: a runner's PADDOCK_CI_TEST_THREADS
# (runner.envs), else the class's test_threads when the layout sets one, else the job's core share, no class has a fixed number (macOS had 8 until 2026-11-24: 3 jobs x 8 threads on 12
# usable cores; its measurement was one dyno lib run alone, 47.8 s at 4 threads against 15.7 s at 8, not three lanes at once, docs/benchmarks.md,
# "CI share on the shared Mac"; Windows: 3 jobs x 8 threads oversubscribed its 16 vCPUs, runs 8335 against 8359), i.e. the job's
# core share ((cores - kept) / jobs per host, not capped by RAM: that ceiling is per rustc; PADDOCK_CI_BUILD_JOBS stands in
# for it). Left unset where CARGO_BUILD_JOBS is (nextest then runs the profile's num-cpus).
#
# Cores: nproc (Linux and Git Bash; honours the container's cpuset), else sysctl hw.ncpu (macOS), else NUMBER_OF_PROCESSORS,
# else getconf. RAM: the cgroup's memory.max when it is a number, else /proc/meminfo (Linux and Git Bash), else sysctl
# hw.memsize. PADDOCK_CI_CORES, PADDOCK_CI_RAM_MB and RUNNER_OS replace the probes in tests; Runs under macOS' bash 3.2.
set -euo pipefail

say() { echo "build-jobs: $*" >&2; }
fail() {
  echo "::error::$*"
  exit 1
}
# A whole number >= 1 / >= 0, written without leading zeros (bash reads 010 as octal 8 and 08 as an error).
is_count() { case "$1" in '' | *[!0-9]* | 0*) return 1 ;; *) return 0 ;; esac; }
is_amount() { [ "$1" = 0 ] || is_count "$1"; }

cores() {
  if [ -n "${PADDOCK_CI_CORES:-}" ]; then
    echo "$PADDOCK_CI_CORES"
    return
  fi
  local n=""
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
  n=$(nproc 2>/dev/null) || n=""
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
  is_count "$n" || n=$(sysctl -n hw.ncpu 2>/dev/null) || n=""
  is_count "$n" || n="${NUMBER_OF_PROCESSORS:-}"
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
  is_count "$n" || n=$(getconf _NPROCESSORS_ONLN 2>/dev/null) || n=""
  echo "$n"
}

ram_mb() {
  if [ -n "${PADDOCK_CI_RAM_MB:-}" ]; then
    echo "$PADDOCK_CI_RAM_MB"
    return
  fi
  local m=""
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
  if [ -r /sys/fs/cgroup/memory.max ]; then m=$(cat /sys/fs/cgroup/memory.max 2>/dev/null) || m=""; fi
  if is_count "$m"; then
    echo $((m / 1048576))
    return
  fi
  if [ -r /proc/meminfo ]; then
    # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
    m=$(awk '/^MemTotal:/ { print int($2 / 1024) }' /proc/meminfo 2>/dev/null) || m=""
    if is_count "$m"; then
      echo "$m"
      return
    fi
  fi
  # probe-quiet: a probe of a fallback chain: a failure goes to the next source, and the last one is the default the caller logs
  m=$(sysctl -n hw.memsize 2>/dev/null) || m=""
  if is_count "$m"; then
    echo $((m / 1048576))
    return
  fi
  echo ""
}

# <variable> <class default>: the runner's value, else the default.
setting() {
  local v
  eval "v=\${$1:-}"
  if [ -n "$v" ]; then echo "$v"; else echo "$2"; fi
}
# The class's layout from docs/ci-fleet.toml, read by fleet_read below from the file itself: lines of key=value, read once. This step never
# starts ./dev: on a release or tag leg of a host the tool is not built, and `./dev ci fleet` built it from source here (+60 s on the Mac,
# +160 s on Windows, run 10233) with its error stream discarded. fleet_text stays empty when the file cannot be read, and fleet_cause says why
# (the reader's own error line); the step logs what it read and how long it took (whole seconds: bash 3.2 has no finer clock).
# fleet_read <file> <class>: the class's layout from docs/ci-fleet.toml as `key=value` lines (jobs_per_host, reserved_cores,
# reserved_ram_mb, rustc_mb, cores, test_threads; `-` for a key the class leaves out), the very lines `./dev ci fleet <class>` prints.
# build-jobs.sh runs on every release and tag leg of the Mac and Windows hosts, where the tool is not built, and asking
# `bash ./dev ci fleet` built it from source in this step (+60 s Mac, +160 s Windows, run 10233) with stderr discarded. The file's format is
# fixed and small (two kinds of table, `key = whole number`, `#` comments), so it is read directly. The Rust reader
# (tools/paddock-dev/src/ci_fleet.rs) stays the one that parses the file for the tool; tests/it/ci_fleet.rs runs `build-jobs.sh --fleet
# <class> <file>` against it on every class of the real file, so the two cannot drift (ER-22, ER-42). Anything unreadable is an error
# line on stderr with the file, the line and the next step, and exit 1; no number is ever guessed (ER-33). BSD awk and bash 3.2 safe.
fleet_read() {
  if [ ! -r "$1" ] || [ -d "$1" ]; then
    echo "fleet-read: $1 cannot be read. Next step: run the job from a checkout that holds docs/ci-fleet.toml (the bootstrap checkout's profile lists it)." >&2
    return 1
  fi
  awk -v class="$2" -v file="$1" '
  function bad(msg) { printf "fleet-read: %s:%d: %s. Next step: fix docs/ci-fleet.toml (its header says what each key means).\n", file, NR, msg > "/dev/stderr"; failed = 1; exit 1 }
  BEGIN {
    n = split("jobs_per_host reserved_cores reserved_ram_mb rustc_mb cores test_threads", K, " ")
    for (i = 1; i <= n; i++) known[K[i]] = 1
    min["jobs_per_host"] = 1; min["reserved_cores"] = 0; min["reserved_ram_mb"] = 0; min["rustc_mb"] = 1; min["cores"] = 1; min["test_threads"] = 1
    section = ""
  }
  {
    line = $0
    sub(/\r$/, "", line); sub(/[ \t]*#.*$/, "", line); sub(/^[ \t]+/, "", line); sub(/[ \t]+$/, "", line)
    if (line == "") next
    if (line ~ /^\[.*\]$/) {
      name = substr(line, 2, length(line) - 2)
      if (name == "default") section = "default"
      else if (name ~ /^class\.[A-Za-z0-9_-]+$/) { section = "class:" substr(name, 7); declared[section] = 1 }
      else bad("unknown table " line " (tables: default, class.<name>)")
      next
    }
    if (line !~ /^[a-z_]+[ \t]*=[ \t]*(0|[1-9][0-9]*)$/) bad("cannot read this line (want `key = whole number`): " line)
    key = line; sub(/[ \t]*=.*$/, "", key)
    val = line; sub(/^[^=]*=[ \t]*/, "", val); val = val + 0
    if (!(key in known)) bad("unknown key " key)
    if (section == "") bad("`" key "` is outside every table")
    if (val < min[key]) bad(key " is " val ", below its minimum of " min[key])
    if (section == "default" && (key == "cores" || key == "test_threads")) bad("[default] takes no `" key "`: it belongs to one class")
    if ((section SUBSEP key) in has) bad("`" key "` is set twice in one table")
    v[section SUBSEP key] = val; has[section SUBSEP key] = 1
  }
  END {
    if (failed) exit 1
    for (i = 1; i <= 4; i++) if (!(("default" SUBSEP K[i]) in has)) { printf "fleet-read: %s: [default] has no `%s`. Next step: add it to docs/ci-fleet.toml.\n", file, K[i] > "/dev/stderr"; exit 1 }
    cls = "class:" class
    for (i = 1; i <= n; i++) {
      k = K[i]
      if (class != "" && (cls SUBSEP k) in has) out = v[cls SUBSEP k]
      else if (("default" SUBSEP k) in has) out = v["default" SUBSEP k]
      else out = "-"
      printf "%s=%s\n", k, out
    }
  }' "$1"
}
fleet_text=""
fleet_cause=""
fleet_load() {
  local root here file start
  here=$(cd "$(dirname "$0")" && pwd)
  root=$(cd "$here/../.." && pwd)
  file="$root/docs/ci-fleet.toml"
  start=$SECONDS
  if fleet_text=$(fleet_read "$file" "${RUNNER_OS:-}" 2>&1); then
    fleet_cause=""
    say "fleet layout of class ${RUNNER_OS:-default} read from $file in $((SECONDS - start)) s (not through ./dev: no tool is started or built in this step)"
  else
    fleet_cause=$fleet_text
    fleet_text=""
  fi
}
class_default() { # <share|cores|ram|rustc|doc_cores|threads>: the declared value, `-` where the class sets none
  local key
  case "$1" in
    share) key=jobs_per_host ;;
    cores) key=reserved_cores ;;
    ram) key=reserved_ram_mb ;;
    rustc) key=rustc_mb ;;
    doc_cores) key=cores ;;
    threads) key=test_threads ;;
  esac
  printf '%s\n' "$fleet_text" | sed -n "s/^$key=//p"
}

put() { # <name> <value> <why>
  say "$1=$2 ($3)"
  if [ -n "${GITHUB_ENV:-}" ]; then echo "$1=$2" >>"$GITHUB_ENV"; else echo "$1=$2"; fi
}
emit() { put CARGO_BUILD_JOBS "$@"; }
# emit_threads <threads> <why>: nextest's test threads (NEXTEST_TEST_THREADS overrides the profile's num-cpus): the
# runner's PADDOCK_CI_TEST_THREADS, else the given share; divided by the split.
emit_threads() {
  local t="$1" why="$2" class
  [ -n "$fleet_text" ] || fleet_load
  class="$(class_default threads)"
  [ -n "$class" ] || class=-
  if [ -n "${PADDOCK_CI_TEST_THREADS:-}" ]; then
    t=$((PADDOCK_CI_TEST_THREADS / split))
    why="the runner's PADDOCK_CI_TEST_THREADS / $split test runs at once"
  elif [ "$class" != - ]; then
    t=$((class / split))
    why="the ${RUNNER_OS} class's measured test threads / $split test runs at once"
  fi
  [ "$t" -ge 1 ] || t=1
  put NEXTEST_TEST_THREADS "$t" "$why"
}

# emit_workers <share> <why> [<cores> <lanes>]: Playwright's workers (PADDOCK_E2E_WORKERS) and Vitest's (VITEST_MAX_WORKERS, which
# Vitest reads itself): the runner's PADDOCK_CI_TEST_WORKERS, else the job's core share. With <cores> and <lanes> the runner's number
# is checked against them (ER-48): lanes x workers must fit the host's cores.
emit_workers() {
  local w="$1" why="$2"
  if [ -n "${PADDOCK_CI_TEST_WORKERS:-}" ]; then
    w=$PADDOCK_CI_TEST_WORKERS
    why="the runner's PADDOCK_CI_TEST_WORKERS"
    if [ $# -ge 4 ] && [ $((w * $4)) -gt "$3" ]; then
      echo "::warning::build-jobs: PADDOCK_CI_TEST_WORKERS is $w and the host runs $4 jobs at once: $((w * $4)) workers on $3 cores, more than the host has (ER-48); lower it to $(($3 / $4 > 0 ? $3 / $4 : 1)) or fewer"
    fi
  fi
  [ "$w" -ge 1 ] || w=1
  put PADDOCK_E2E_WORKERS "$w" "$why"
  put VITEST_MAX_WORKERS "$w" "$why"
}

# `build-jobs.sh --fleet <class> <file>`: only the layout lines (the Rust reader's tests compare them with `dev ci fleet`).
if [ "${1:-}" = --fleet ]; then fleet_read "${3:?usage: build-jobs.sh --fleet <class> <file>}" "${2-}"; exit; fi
split="${1:-1}"
is_count "$split" || fail "the split (builds at once in this job) must be a whole number >= 1, not '$split'"
if [ -n "${PADDOCK_CI_TEST_THREADS:-}" ]; then
  is_count "$PADDOCK_CI_TEST_THREADS" || fail "PADDOCK_CI_TEST_THREADS must be a whole number >= 1, not '$PADDOCK_CI_TEST_THREADS'"
fi
if [ -n "${PADDOCK_CI_TEST_WORKERS:-}" ]; then
  is_count "$PADDOCK_CI_TEST_WORKERS" || fail "PADDOCK_CI_TEST_WORKERS must be a whole number >= 1, not '$PADDOCK_CI_TEST_WORKERS'"
fi
n=$(cores)
mem=$(ram_mb)
say "this host: ${n:-unknown} cores, ${mem:-unknown} MB of RAM, runner class ${RUNNER_OS:-unknown}"

if [ -n "${PADDOCK_CI_BUILD_JOBS:-}" ]; then
  is_count "$PADDOCK_CI_BUILD_JOBS" || fail "PADDOCK_CI_BUILD_JOBS must be a whole number >= 1, not '$PADDOCK_CI_BUILD_JOBS'"
  jobs=$((PADDOCK_CI_BUILD_JOBS / split))
  [ "$jobs" -ge 1 ] || jobs=1
  emit "$jobs" "the runner's PADDOCK_CI_BUILD_JOBS / $split builds at once"
  emit_threads "$jobs" "the runner's PADDOCK_CI_BUILD_JOBS / $split test runs at once"
  emit_workers "$jobs" "the runner's PADDOCK_CI_BUILD_JOBS / $split test runs at once"
  exit 0
fi

fleet_load
if [ -z "$fleet_text" ]; then
  echo "::warning::build-jobs: the fleet layout is not held (${fleet_cause:-fleet_read printed nothing}); CARGO_BUILD_JOBS stays unset (cargo uses every core it sees). Next step: fix docs/ci-fleet.toml, then run the job again."
  exit 0
fi
share=$(setting PADDOCK_CI_JOBS_PER_HOST "$(class_default share)")
if [ -n "${PADDOCK_CI_JOBS_PER_HOST:-}" ]; then
  share_src="the runner's PADDOCK_CI_JOBS_PER_HOST"
else
  share_src="the ${RUNNER_OS:-unknown} class default of $share jobs per host"
  [ "${RUNNER_OS:-}" != Windows ] || echo "::notice::build-jobs assumes the Windows runner's capacity is $share (the class default); set PADDOCK_CI_JOBS_PER_HOST or fix its class in docs/ci-fleet.toml if it differs"
fi
is_count "$share" || fail "PADDOCK_CI_JOBS_PER_HOST must be a whole number >= 1, not '$share'"
reserved=$(setting PADDOCK_CI_RESERVED_CORES "$(class_default cores)")
is_amount "$reserved" || fail "PADDOCK_CI_RESERVED_CORES must be a whole number >= 0 without leading zeros, not '$reserved'"
ram_kept=$(setting PADDOCK_CI_RESERVED_RAM_MB "$(class_default ram)")
is_amount "$ram_kept" || fail "PADDOCK_CI_RESERVED_RAM_MB must be a whole number >= 0 without leading zeros, not '$ram_kept'"
per_rustc=$(setting PADDOCK_CI_RUSTC_MB "$(class_default rustc)")
is_count "$per_rustc" || fail "PADDOCK_CI_RUSTC_MB must be a whole number >= 1, not '$per_rustc'"

if ! is_count "$n"; then
  # Unknown cores: leave cargo's own default and say so; never fail a build over this.
  echo "::warning::could not count this host's cores; CARGO_BUILD_JOBS stays unset (cargo uses every core it sees)"
  exit 0
fi
doc_cores=$(class_default doc_cores)
if [ -z "${PADDOCK_CI_JOBS_PER_HOST:-}" ] && [ "$doc_cores" != - ] && [ "$n" -ne "$doc_cores" ]; then
  echo "::warning::build-jobs: the ${RUNNER_OS} layout documents $doc_cores cores, this host has $n; the share follows the real cores, but update the ${RUNNER_OS} class in docs/ci-fleet.toml to the runner's new capacity"
fi
if [ "$reserved" -ge "$n" ]; then
  echo "::warning::PADDOCK_CI_RESERVED_CORES ($reserved) keeps all of this host's $n cores; the job gets 1 build job"
fi
jobs=$(((n - reserved) / share))
why="($n cores - $reserved kept) / $share jobs per host; $share_src"
# The tests' share is the cores alone: the memory ceiling below is per rustc, not per test.
threads=$((jobs / split))
threads_why="($n cores - $reserved kept) / $share jobs per host / $split test runs at once"
if is_count "$mem"; then
  by_ram=$(((mem - ram_kept) / (share * per_rustc)))
  if [ "$by_ram" -lt "$jobs" ]; then
    jobs=$by_ram
    why="($mem MB - $ram_kept MB kept) / ($share jobs per host x $per_rustc MB per rustc); $share_src"
  fi
else
  say "RAM unknown: no memory ceiling"
fi
jobs=$((jobs / split))
[ "$jobs" -ge 1 ] || jobs=1
emit "$jobs" "$why / $split builds at once"
emit_threads "$threads" "$threads_why"
[ "$threads" -ge 1 ] || threads=1
emit_workers "$threads" "$threads_why" "$n" "$share"
