#!/usr/bin/env bash
# new-deb.sh <trial program> <old deb> <out deb>: the new package with the old one's control data (name, maintainer scripts, section), the
# new version 0.2.0 and the new program, signed afterwards by sign.sh. DEPENDS (comma list) replaces Depends (default: what the old one
# had); RECOMMENDS is added. Proof 2's "Depends with a library the system lacks" run sets DEPENDS to include libxkbcommon-x11-0 and
# libvulkan1, the second run moves them to RECOMMENDS. Written 23 December, NOT RUN.
set -euo pipefail
program=$1 old=$2 out=$3
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
dpkg-deb -R "$old" "$work/pkg"
# The old program (the one the desktop file starts) and its sidecars go, with the app's own resources folder; desktop file and icons stay (same identifier).
exe=$(sed -n 's/^Exec=\([^ ]*\).*/\1/;T;p;q' "$work"/pkg/usr/share/applications/*.desktop)
[ -n "$exe" ] || { echo "::error::NOT MEASURED: the old package's desktop file names no program"; exit 6; }
rm -rf "$work/pkg/usr/bin/"* "$work/pkg/usr/lib/"* 2> /dev/null || true
install -D -m 0755 "$program" "$work/pkg/usr/bin/$exe"
echo "new package: program $exe, old sidecars and resources removed"
ctl="$work/pkg/DEBIAN/control"
sed -i 's/^Version:.*/Version: 0.2.0/' "$ctl"
if [ -n "${DEPENDS:-}" ]; then sed -i "s/^Depends:.*/Depends: ${DEPENDS}/" "$ctl"; fi
if [ -n "${RECOMMENDS:-}" ]; then sed -i '/^Recommends:/d' "$ctl"; echo "Recommends: ${RECOMMENDS}" >> "$ctl"; fi
dpkg-deb --root-owner-group -b "$work/pkg" "$out"
