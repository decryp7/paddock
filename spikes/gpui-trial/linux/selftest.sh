#!/usr/bin/env bash
# selftest.sh <label> <name>: one self-test of the program, inside a display (or a Wayland socket) that the caller made. Needs $exe and
# $work. With FB (Xvfb's folder for its framebuffer file) the window test is looked at from outside. With EXPECT=fail the test must go red.
set -uo pipefail
label=$1 name=$2
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
data="$work/data-$label-$name"
out="$work/$label-$name.out"
rm -rf "$data" "$work/go-$label-$name"
go="$work/go-$label-$name"
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }

TRIAL_GO="$go" "$exe" --data "$data" --selftest "$name" > "$out" 2> "$work/$label-$name.err" &
program=$!
look=""
if [ "$name" = window ]; then
  for _ in $(seq 120); do
    grep -q '^READY window' "$out" 2> /dev/null && break
    kill -0 $program 2> /dev/null || break
    sleep 1
  done
  if [ -n "${FB:-}" ] && grep -q '^READY window' "$out"; then
    sleep 1
    look=$(node "$here/xwd-drawn.mjs" "$FB/Xvfb_screen0") || look="$look"
    # A picture of the server's screen for the artifact.
    cp "$FB/Xvfb_screen0" "$work/screen-$label.xwd" 2> /dev/null || true
  elif [ -z "${FB:-}" ]; then
    look="NOT MEASURED: the pixels of this compositor's screen cannot be read here"
  fi
  touch "$go"
fi
# A stuck program is ended by its own deadline in the tests; this is the limit of last resort, and ends only the one started here.
( sleep 240; kill $program 2> /dev/null ) &
guard=$!
wait $program; rc=$?
kill $guard 2> /dev/null; wait $guard 2> /dev/null

cat "$out"
grep -h 'graphics adapter' "$data/trial.log" 2> /dev/null | head -1
[ -z "$look" ] || say "$label $name: $look"
if [ "${EXPECT:-}" = fail ]; then
  if [ $rc -ne 0 ] && grep -q "^FAIL $name" "$out"; then say "planted $name: red as it should be ($(grep -m1 "^FAIL $name" "$out"))"; exit 0; fi
  say "planted $name: NOT RED (exit $rc)"; exit 1
fi
if [ $rc -eq 0 ] && { grep -q "^PASS $name" "$out"; }; then
  case "$look" in BLANK*) say "$label $name: FAIL, the window is blank"; exit 1 ;; esac
  say "$label $name: PASS"
else
  say "$label $name: FAIL (exit $rc)"; tail -20 "$work/$label-$name.err"; exit 1
fi
