#!/usr/bin/env bash
# depends.sh: proof 2, finding 2 of the review. A package whose Depends names a library the system lacks stops half way under `dpkg -i`
# (unpacked, not configured); the same libraries under Recommends configure it. Run against dpkg's own decision in an empty root (an
# empty status database, so no library is installed there), which needs no image and no download: dpkg's check is the same one a plain
# Ubuntu makes. Not shown by this: apt resolving the libraries from a repository, and the program starting without them.
set -uo pipefail
work=${work:?work folder}
d="$work/update"
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }
for f in new-depends.deb new-recommends.deb; do
  [ -f "$d/$f" ] || { echo "::error::NOT MEASURED: update-build made no $f"; exit 6; }
done
command -v dpkg > /dev/null || { echo "::error::NOT MEASURED: no dpkg here"; exit 6; }
root="$work/depends-root"
rm -rf "${root:?}"; mkdir -p "$root/var/lib/dpkg/info" "$root/var/lib/dpkg/updates" "$root/var/lib/dpkg/triggers"; # libc6 is there as in any system (a stand-in entry), so that only the libraries of the test decide.
printf 'Package: libc6\nStatus: install ok installed\nArchitecture: amd64\nVersion: 2.39\nMaintainer: stand-in\nDescription: stand-in for the base system\n\n' > "$root/var/lib/dpkg/status"
dp() { dpkg --root="$root" --force-script-chrootless --no-triggers "$@"; }
pkg=$(dpkg-deb -f "$d/new-depends.deb" Package)
say "dpkg: $(dpkg --version | sed -n 1p); Depends of the deb: $(dpkg-deb -f "$d/new-depends.deb" Depends); Recommends of the other: $(dpkg-deb -f "$d/new-recommends.deb" Recommends)"
fail=0
dp -i "$d/new-depends.deb" > "$work/depends.log" 2>&1; rc=$?
st=$(dp -s "$pkg" 2> /dev/null | sed -n 's/^Status: //p')
sed -n '1,12p' "$work/depends.log" | cut -c1-200
if [ "$rc" -ne 0 ] && [ "$st" = "install ok unpacked" ]; then say "ok: Depends, dpkg exit $rc and the package stays unpacked, not configured ($st)"; else say "FAIL: Depends: exit $rc, status '$st'"; fail=1; fi
dp --purge --force-all "$pkg" > /dev/null 2>&1
dp -i "$d/new-recommends.deb" > "$work/recommends.log" 2>&1; rc2=$?
st2=$(dp -s "$pkg" 2> /dev/null | sed -n 's/^Status: //p')
sed -n '1,12p' "$work/recommends.log" | cut -c1-200
if [ "$rc2" -eq 0 ] && [ "$st2" = "install ok installed" ]; then say "ok: Recommends, dpkg exit 0 and the package is configured ($st2)"; else say "FAIL: Recommends: exit $rc2, status '$st2'"; fail=1; fi
exit $fail
