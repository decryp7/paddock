#!/usr/bin/env bash
# The shell copy of `dev ci sccache-stats` (docs/plans/ci-in-rust.md, WP-4). Run through conformance/ci/kit.sh
# (`kit.sh host sccache-stats`); deleted with the release-path lane (WP-11).
# The job's own memory at its end, from its cgroup (v2): the Rust twin is `memory_end_lines` of ci_host/sccache_stats.rs, which reads the
# same folder (PADDOCK_CGROUP_DIR, default /sys/fs/cgroup) and says the same words. No folder, no line.
# The host's load at the job's end (the start's twin is build-jobs.sh): `./dev ci build-jobs` says the same words.
load_end() {
  local load=""
  if [ -r /proc/loadavg ]; then load=$(awk '{ printf "load %.2f %.2f (1 and 5 minutes)", $1, $2 }' /proc/loadavg) || load=""; fi
  [ -n "$load" ] || load="load not measured: neither /proc/loadavg nor vm.loadavg could be read"
  echo "sccache-stats: host at the end of the job: $load"
}
memory_end() {
  load_end
  local d="${PADDOCK_CGROUP_DIR:-/sys/fs/cgroup}" peak=unknown current=unknown oom=unknown v key n _rest
  [ -d "$d" ] || return 0
  for f in memory.peak memory.current; do
    v=""
    if [ -r "$d/$f" ]; then read -r v < "$d/$f" || true; fi
    case "$v" in '' | *[!0-9]*) v=unknown ;; *) v="$((v / 1048576)) MB" ;; esac
    if [ "$f" = memory.peak ]; then peak="$v"; else current="$v"; fi
  done
  if [ -r "$d/memory.events" ]; then
    while read -r key n _rest; do
      if [ "$key" = oom_kill ]; then case "$n" in '' | *[!0-9]*) ;; *) oom="$n" ;; esac; fi
    done < "$d/memory.events"
  fi
  if [ "$peak" = unknown ] && [ "$current" = unknown ] && [ "$oom" = unknown ]; then
    echo "sccache-stats: not measured: memory.peak, memory.current and memory.events of this job's cgroup are not readable here"
    return 0
  fi
  echo "sccache-stats: this job's memory at its end (its own cgroup): peak $peak, current $current, oom_kill $oom"
  # The lowest free memory the job's own cgroup can truthfully show: its limit less its peak (ER-27, ER-33); no number limit, none to show.
  local max=""
  if [ -r "$d/memory.max" ]; then read -r max < "$d/memory.max" || true; fi
  case "$max" in
    '' | *[!0-9]*) echo "sccache-stats: lowest free memory of this job: not measured (the cgroup has no memory limit: memory.max is not a number)" ;;
    *) case "$peak" in *" MB") echo "sccache-stats: lowest free memory of this job: $((max / 1048576 - ${peak% MB})) MB (memory.max $((max / 1048576)) MB less peak $peak)" ;; *) echo "sccache-stats: lowest free memory of this job: not measured (no peak)" ;; esac ;;
  esac
  case "$oom" in unknown | 0) ;; *)
    echo "::error::$oom process(es) of this job were killed for lack of memory (oom_kill in memory.events, peak $peak): a failure above with exit 137 or \"Killed\" is this, not a failed test. Next: see what ran at once in this job, or the host's memory." ;;
  esac
}
if command -v sccache >/dev/null 2>&1; then
  # Only the job's own server is asked (ER-33, ER-51): setup-rust sets its port, or writes PADDOCK_SCCACHE_STATE=off:<cause> when the
  # server did not start. Without the port a server on the default port may be a developer's, whose numbers would print as the job's.
  cause=""
  case "${PADDOCK_SCCACHE_STATE:-}" in
    off:*) cause="${PADDOCK_SCCACHE_STATE#off:}" ;;
    *) [ -n "${SCCACHE_SERVER_PORT:-}" ] || cause="setup-rust set no server port" ;;
  esac
  if [ -n "$cause" ]; then
    echo "not measured: the job's server did not start ($cause)"
    memory_end
    exit 0
  fi
  sccache --show-stats || echo "::notice::sccache statistics are unavailable (the cache server was not reachable)."
  # Only CI's own server (setup-rust sets its port); a server on the default port is never stopped.
  memory_end
  if [ -n "$SCCACHE_SERVER_PORT" ]; then sccache --stop-server >/dev/null 2>&1 || true; fi
fi
