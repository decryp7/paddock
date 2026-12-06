#!/usr/bin/env bash
# probe <what> <command> [<arg>...]: runs the command with its standard output passed on and returns its status. When it fails it
# says how, on standard error, in one line (ER-27), in the words of `ci_tool::probe_failure` in tools/paddock-dev, so a shell step and
# its Rust port print the same line:
#   `<what> failed (exit N|signal N): <its last 4 non-blank standard-error lines>` (a status above 128 is bash's 128 + the signal);
#   `<what> could not start: <command> is not installed on this runner (or not on PATH).` (127: not found).
# Sourced (`. "$here/probe.sh"`): boot-volume.sh and host/host-tools.sh. Runs under macOS' bash 3.2.
probe() {
  local what="$1" errf rc=0 how tail=''
  shift
  errf="$(mktemp "${TMPDIR:-/tmp}/probe.XXXXXX" 2>/dev/null)" || errf=''
  "$@" 2>"${errf:-/dev/null}" || rc=$?
  if [ "$rc" = 127 ]; then
    echo "$what could not start: $1 is not installed on this runner (or not on PATH)." >&2
  elif [ "$rc" != 0 ]; then
    if [ "$rc" -gt 128 ]; then how="signal $((rc - 128))"; else how="exit $rc"; fi
    if [ -n "$errf" ]; then tail="$(grep -v '^[[:space:]]*$' "$errf" | tail -n 4 | tr '\n' ' ')"; fi
    tail="${tail% }"
    echo "$what failed ($how)${tail:+: $tail}" >&2
  fi
  if [ -n "$errf" ]; then rm -f "$errf"; fi
  return "$rc"
}
