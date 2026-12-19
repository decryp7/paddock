#!/usr/bin/env bash
# Downloads one file and refuses it unless its SHA-256 matches the pin.
#
#   fetch-verified.sh <url> <sha256> <destination>
#
# Used by the image build for every binary it adds. Exits 2 on a bad call, 1 on a download or checksum failure; a file that fails
# the check is deleted, never left behind.
set -euo pipefail

if [ "$#" -ne 3 ]; then
  echo "usage: fetch-verified.sh <url> <sha256> <destination>" >&2
  exit 2
fi
url=$1 want=$2 dest=$3

case "$want" in
  *[!0-9a-f]* | "") echo "fetch-verified: the checksum for $url must be 64 lowercase hex digits (got '$want')" >&2; exit 2 ;;
esac
if [ "${#want}" -ne 64 ]; then
  echo "fetch-verified: the checksum for $url must be 64 lowercase hex digits (got ${#want})" >&2
  exit 2
fi

mkdir -p "$(dirname "$dest")"
# Bounded (ER-27 and the family's "external tools run with timeouts"): 20 s to connect, 10 minutes in all, at most 400 MB.
started=$SECONDS
# No `curl --retry`: the macOS 27.3 curl exits 0 after a failed transfer with it (docs/lessons.md). Our loop, and the file must exist.
rc=1
for n in 1 2 3 4; do
  rm -f "$dest"
  rc=0; curl -fsSL --connect-timeout 20 --max-time 600 --max-filesize 419430400 -o "$dest" "$url" || rc=$?
  if [ "$rc" -eq 0 ] && [ -f "$dest" ]; then break; fi
  [ "$rc" -ne 0 ] || rc=1
  rm -f "$dest"
  if [ "$n" -lt 4 ]; then sleep $((n * 2)); fi
done
if [ "$rc" -ne 0 ]; then
  echo "fetch-verified: download failed (curl exit $rc after $((SECONDS - started)) s; 28 = timed out, 63 = larger than 400 MB): $url" >&2
  exit 1
fi
echo "fetch-verified: downloaded $(wc -c < "$dest" | tr -d ' ') bytes in $((SECONDS - started)) s: $url" >&2

if command -v sha256sum >/dev/null 2>&1; then got=$(sha256sum "$dest" | cut -d' ' -f1); else got=$(shasum -a 256 "$dest" | cut -d' ' -f1); fi
if [ "$got" != "$want" ]; then
  rm -f "$dest"
  echo "fetch-verified: checksum mismatch for $url" >&2
  echo "  expected $want" >&2
  echo "  got      $got" >&2
  exit 1
fi
echo "verified $(basename "$dest") ($want)"
