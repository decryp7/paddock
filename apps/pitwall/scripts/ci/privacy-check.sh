#!/usr/bin/env bash
# ADR 0001: Pitwall's only outbound HTTP client lives in crates/pitwall-server/src/egress.rs. Fails when `reqwest` is
# referenced anywhere else in the Rust sources or in a crate manifest other than pitwall-server's (which declares it
# for egress.rs), and when a folder or file could not be read. The Rust test crates/pitwall-server/tests/it/privacy.rs
# checks the same from inside the crate and holds this script; this grep also covers every other crate and file type.
set -euo pipefail
cd "$(dirname "$0")/../.."

fail=0
# What is searched. A folder that is missing or can't be opened makes find fail; "not known" is never taken for "nothing there".
if ! files=$(find crates app/src-tauri -type f \( -name '*.rs' -o -name Cargo.toml \)); then
  echo "::error::not known whether only egress.rs uses reqwest: a folder could not be read (its name is above). Run this in the whole checkout."
  exit 1
fi
echo "reqwest: $(grep -c . <<<"$files") files searched"
# search <what may not be there> <the files> <the places that may>: grep ends with 0 (found), 1 (nothing there) or more (a file could
# not be read). No file to search is an error too.
search() {
  local what=$1 names=$2 allowed=$3 list hits rc=0
  list=$(grep -E "$names" <<<"$files") || { echo "::error::not known whether $what: there is no file to search"; fail=1; return; }
  # shellcheck disable=SC2086 # one word per file; no name in the tree holds a space
  hits=$(grep -In 'reqwest' /dev/null $list) || rc=$?
  if [ "$rc" -gt 1 ]; then
    echo "::error::not known whether $what: a file could not be read (its name is above)"
    fail=1
  fi
  hits=$(grep -Ev "$allowed" <<<"$hits" || true)
  if [ -n "$hits" ]; then
    echo "::error::$what (ADR 0001):"
    echo "$hits"
    fail=1
  fi
}
search 'reqwest may only be used in crates/pitwall-server/src/egress.rs' '\.rs$' '^$|^crates/pitwall-server/(src/egress|tests/it/privacy)\.rs:'
search 'only pitwall-server may depend on reqwest' 'Cargo\.toml$' '^$|^crates/pitwall-server/Cargo\.toml:'
exit "$fail"
