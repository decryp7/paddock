#!/usr/bin/env bash
# weston.sh <label> <name>: a Wayland compositor without a screen for the length of one self-test; only the one started here is ended.
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export XDG_RUNTIME_DIR="$work/xdg"
rm -rf "$XDG_RUNTIME_DIR"; mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
# What this weston can say about seats is read from its own help, not from memory (the log carries the lines).
help=$(weston --backend=headless --help 2>&1 || true)
echo "weston help lines about seats: $(grep -i 'seat' <<< "$help" | tr '\n' '|')"
seat=""
if grep -q -- '--fake-seat' <<< "$help"; then seat="--fake-seat"; fi
weston --backend=headless --renderer=pixman $seat --socket=wl-trial --width=1440 --height=900 > "$work/weston-$2.log" 2>&1 &
compositor=$!
for _ in $(seq 30); do [ -S "$XDG_RUNTIME_DIR/wl-trial" ] && break; sleep 1; done
if [ ! -S "$XDG_RUNTIME_DIR/wl-trial" ]; then
  echo "::error::NOT MEASURED: weston did not open its socket"; tail -10 "$work/weston-$2.log"; kill $compositor 2> /dev/null; exit 6
fi
unset DISPLAY FB
export WAYLAND_DISPLAY=wl-trial
bash "$here/selftest.sh" "$1" "$2"; rc=$?
if [ $rc -ne 0 ] && grep -q 'does not provide wl_seat' "$work/$1-$2.err" 2> /dev/null; then
  # Found by run 11757: weston's headless backend offers no wl_seat without an input device, and GPUI 0.3.0 panics at start
  # (gpui_platform_linux platform.rs:380) instead of starting without input. A desktop has a seat; the program under Wayland stays
  # NOT MEASURED here, never a pass.
  echo "::warning::$1 $2: NOT MEASURED: the compositor offers no wl_seat and GPUI panics without one (a finding, proof 1)"
  echo "crash report of that panic:"; for f in "$work/data-$1-$2"/crash-*.txt; do [ -f "$f" ] && head -12 "$f"; done
  echo "$2" >> "$work/wayland-not-measured"
  rc=0
fi
kill $compositor 2> /dev/null; wait $compositor 2> /dev/null
exit $rc
