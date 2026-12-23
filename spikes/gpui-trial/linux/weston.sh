#!/usr/bin/env bash
# weston.sh <label> <name>: a Wayland compositor without a screen for the length of one self-test; only the one started here is ended.
set -uo pipefail
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
export XDG_RUNTIME_DIR="$work/xdg"
rm -rf "$XDG_RUNTIME_DIR"; mkdir -p "$XDG_RUNTIME_DIR"; chmod 700 "$XDG_RUNTIME_DIR"
weston --backend=headless --renderer=pixman --socket=wl-trial --width=1440 --height=900 > "$work/weston-$2.log" 2>&1 &
compositor=$!
for _ in $(seq 30); do [ -S "$XDG_RUNTIME_DIR/wl-trial" ] && break; sleep 1; done
if [ ! -S "$XDG_RUNTIME_DIR/wl-trial" ]; then
  echo "::error::NOT MEASURED: weston did not open its socket"; tail -10 "$work/weston-$2.log"; kill $compositor 2> /dev/null; exit 6
fi
unset DISPLAY FB
export WAYLAND_DISPLAY=wl-trial
bash "$here/selftest.sh" "$1" "$2"; rc=$?
kill $compositor 2> /dev/null; wait $compositor 2> /dev/null
exit $rc
