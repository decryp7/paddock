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
setsid dbus-run-session -- xvfb-run -a "$program" --update-now > "$work/old-run.log" 2>&1 & old=$!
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
kill -TERM -- -$old 2> /dev/null || true
echo "--- feed requests:"; sed -n '1,40p' "$work/server.log" 2> /dev/null | cut -c1-200
echo "--- the old program's lines about the update:"; grep -m40 -iE 'update|signature|install|pkexec|dpkg|polkit|denied|failed|panick' "$work/old-run.log" 2> /dev/null | grep -v 'dbind-WARNING' | cut -c1-300
echo "--- data folder: $(ls -la "$data" 2> /dev/null | tr '\n' ' ' | cut -c1-400)"
for f in "$data"/*.log; do [ -f "$f" ] && { echo "--- $f"; sed -n '1,30p' "$f" | cut -c1-300; }; done
say "the old program's log, last lines: $(tail -n 6 "$work/old-run.log" | tr '\n' '|' | cut -c1-600)"
exit $fail
