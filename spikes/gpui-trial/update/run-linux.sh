#!/usr/bin/env bash
# run-linux.sh <deb|appimage> <refuse|pass>: the update run of proof 2 on Linux, inside a container that has the old program's
# libraries (and a throwaway home). Needs, in $work: old/<old package>, new/<new package + .sig>, the test server's files under
# srv/files, and this folder's pkexec stand-in. Written on 23 December, NOT RUN yet (it needs the built packages).
#   refuse: the old program was built without installer_kind: the update is expected to be refused, and the message is kept.
#   pass:   built with DEMO_INSTALLER_KIND=deb: the update is expected to be installed.
set -uo pipefail
kind=$1 mode=$2
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
work=${work:?work folder}
port=8099 id=net.decryptology.paddock-shell-demo
export HOME="$work/home" PKEXEC_LOG="$work/pkexec.log" PATH="$here:$PATH"
rm -rf "$HOME"; mkdir -p "$HOME"
data="$HOME/.local/share/$id"
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }
fail=0
check() { if eval "$2"; then say "ok: $1"; else say "FAIL: $1"; fail=1; fi; }

node "$here/server.mjs" "$work/srv" "$port" "$work/server.log" & server=$!
trap 'kill $server 2> /dev/null' EXIT

case "$kind" in
  deb)
    apt-get install -y -qq "$work"/old/*.deb > "$work/apt-old.log" 2>&1 || { tail -5 "$work/apt-old.log"; exit 6; }
    dpkg -L paddock-shell-demo | sort > "$work/old-files.txt"
    program=/usr/bin/$(sed -n 's/^Exec=\([^ ]*\).*/\1/;T;p;q' /usr/share/applications/*.desktop) ;;
  appimage)
    install -d "$work/app"; cp "$work"/old/*.AppImage "$work/app/Paddock Shell Demo.AppImage"; chmod +x "$work/app/"*.AppImage
    program="$work/app/Paddock Shell Demo.AppImage" ;;
  *) echo "usage: run-linux.sh deb|appimage refuse|pass"; exit 2 ;;
esac

mkdir -p "$data"; echo "changed on the old version" > "$data/canary.txt"
# A process group of its own: the new program, started by the old one, is in it, and only this group is ended at the end.
export WEBKIT_DISABLE_SANDBOX_THIS_IS_DANGEROUS=1 WEBKIT_DISABLE_COMPOSITING_MODE=1 APPIMAGE_EXTRACT_AND_RUN=1
# One X server for the whole run, so that the new program started by the old one (the relaunch after the install) has a display too.
xdisplay=:99
setsid Xvfb $xdisplay -screen 0 1280x1024x24 -nolisten tcp > "$work/xvfb.log" 2>&1 & xvfb=$!
for _ in $(seq 50); do [ -S /tmp/.X11-unix/X99 ] && break; sleep 0.2; done
[ -S /tmp/.X11-unix/X99 ] || { say "NOT MEASURED: the X server did not start"; exit 6; }
trap 'kill $server 2> /dev/null; kill $xvfb 2> /dev/null' EXIT
export DISPLAY=$xdisplay
setsid dbus-run-session -- "$program" --update-now > "$work/old-run.log" 2>&1 & old=$!
# The new program's first line: it makes trial.log in the data folder, which the old program never does. A real signal, with a limit.
limit=240; [ "$mode" != pass ] && limit=60
for _ in $(seq $limit); do [ -s "$data/trial.log" ] && break; sleep 1; done
sleep 2
if [ "$mode" = refuse ] || [ "$mode" = badsig ]; then
  check "the old program refused the update (no new first line)" '[ ! -s "$data/trial.log" ]'
  [ "$mode" != badsig ] || check "the old version is still installed (a wrong signature installed nothing)" 'dpkg -s paddock-shell-demo | grep -q "^Version: 0.1.0"'
  say "the refusal's message: $(grep -m1 -E 'update-now: FAILED|signature|Signature' "$work/old-run.log" "$data"/*.log 2> /dev/null | cut -c1-300)"
else
  check "the new program wrote its first line" '[ -s "$data/trial.log" ]'
  check "the changed setting's file is still in the same data folder" '[ -f "$data/canary.txt" ]'
  if [ "$kind" = deb ]; then
    check "the package version is 0.2.0" 'dpkg -s paddock-shell-demo | grep -q "^Version: 0.2.0"'
    dpkg -L paddock-shell-demo | sort > "$work/new-files.txt"
    check "no file of the old version stays" '[ -z "$(comm -23 "$work/old-files.txt" "$work/new-files.txt" | while read -r f; do [ -f "$f" ] && echo "$f"; done)" ]'
    dpkg -r paddock-shell-demo > "$work/remove.log" 2>&1
    check "uninstall leaves no file of the package" '[ -z "$(while read -r f; do [ -f "$f" ] && echo "$f"; done < "$work/new-files.txt")" ]'
  fi
fi
# What the run shows is printed on a failure, before the old program's group is ended (the process list is of the moment).
if [ "$fail" -ne 0 ]; then
  echo "::group::$kind $mode failed: what the run left"
  echo "--- processes (pid ppid args):"; ps -eo pid,ppid,args 2> /dev/null | grep -vE 'ps -eo|grep' | cut -c1-200 | sed -n '1,60p'
  echo "--- the old program's whole output:"; sed -n '1,200p' "$work/old-run.log" 2> /dev/null | cut -c1-300
  echo "--- feed requests:"; sed -n '1,60p' "$work/server.log" 2> /dev/null | cut -c1-200
  echo "--- pkexec stand-in log (each call and its exit code):"; sed -n '1,20p' "$PKEXEC_LOG" 2> /dev/null | cut -c1-300
  echo "--- log files under the home:"; find "$HOME" -name '*.log' -type f 2> /dev/null | sed -n '1,10p'
  for f in $(find "$HOME" -name '*.log' -type f 2> /dev/null | sed -n '1,3p'); do echo "--- $f"; sed -n '1,40p' "$f" | cut -c1-300; done
  for f in $(find "$HOME" -name 'updates.json' -type f 2> /dev/null | sed -n '1,3p'); do echo "--- $f (the updater's record, with the reason of a failed install)"; cut -c1-1500 "$f"; echo; done
  echo "--- data folder:"; ls -la "$data" 2> /dev/null | cut -c1-160
  echo "--- install folder: $(dpkg -L paddock-shell-demo 2> /dev/null | sed -n '1,40p' | tr '\n' ' ')"
  echo "--- dpkg status: $(dpkg -s paddock-shell-demo 2> /dev/null | sed -n 's/^Version: //p;s/^Status: //p' | tr '\n' ' ')"
  echo "--- dpkg log:"; grep 'paddock-shell-demo' /var/log/dpkg.log 2> /dev/null | sed -n '1,10p' | cut -c1-200
  if [ "$kind" = deb ] && [ "$mode" = pass ]; then
    echo "--- the new package by hand (what the updater's call would have done):"
    for f in "$work/srv/files/"*.deb; do dpkg -i "$f" 2>&1 | sed -n '1,15p' | cut -c1-240; done
  fi
  echo "::endgroup::"
fi
kill -TERM -- -$old 2> /dev/null || true
say "the old program's log, last lines: $(tail -n 6 "$work/old-run.log" | tr '\n' '|' | cut -c1-600)"
exit $fail
