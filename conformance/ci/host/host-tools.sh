#!/usr/bin/env bash
# The shell copy of `dev ci host-tools` (docs/plans/ci-in-rust.md, WP-4): the pinned cargo-nextest. Run through conformance/ci/kit.sh
# (`kit.sh host host-tools`); held equal to the Rust command by tools/paddock-dev/tests/it/host_steps.rs and
# tools/paddock-dev/src/ci_host/host_tools.rs (the pin); deleted with the release-path lane (WP-11).
here=$(cd "$(dirname "$0")" && pwd)
set -euo pipefail
# `probe`: a failed program says how it ended (boot-volume.sh, sourced: it only defines functions).
# shellcheck source=../boot-volume.sh
. "$here/../boot-volume.sh"
# The pin: the version the paddock-ci image has (ci-image/Dockerfile via the garage image); bump both together, with
# the two SHA-256 values of the release archives.
VERSION=0.9.149
if [ "$RUNNER_OS" != Linux ]; then
  case "$RUNNER_OS-$(uname -m)" in
    macOS-*)          A=universal-apple-darwin.tar.gz;  SUM=47b9941765a9ff94e304a3fe5444ac1c7593da655525b8b69f8f2b31a9217507; BIN=cargo-nextest ;;
    Windows-x86_64)   A=x86_64-pc-windows-msvc.zip;     SUM=bf904b85c7c5c2a29c340053a8d9d8e8027ff0d55a2bf7cef7d23032f8166438; BIN=cargo-nextest.exe ;;
    *) echo "::error::no pinned cargo-nextest for $RUNNER_OS $(uname -m)"; exit 1 ;;
  esac
  tools="$(bash "$here/../kit.sh" isolation path tools)"  # shared: installs land by rename
  DEST="$tools/cargo-nextest/$VERSION"
  if [ ! -x "$DEST/$BIN" ]; then
    dl=$(mktemp -d)
    # No `curl --retry`: the macOS 27.3 curl exits 0 after a failed transfer with it (docs/lessons.md). Our loop, and the file must exist.
    ok=0
    for n in 1 2 3 4; do
      rm -f "$dl/$A"
      if curl -fsSL -o "$dl/$A" "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-$VERSION/cargo-nextest-$VERSION-$A" && [ -f "$dl/$A" ]; then ok=1; break; fi
      rm -f "$dl/$A"
      if [ "$n" -lt 4 ]; then sleep "$n"; fi
    done
    [ "$ok" = 1 ] || { echo "::error::cargo-nextest $VERSION download failed for $A; check the runner's network access to github.com, then re-run the job."; exit 1; }
    if command -v sha256sum >/dev/null 2>&1; then GOT=$(sha256sum "$dl/$A" | cut -d' ' -f1); else GOT=$(shasum -a 256 "$dl/$A" | cut -d' ' -f1); fi
    [ "$GOT" = "$SUM" ] || { echo "::error::cargo-nextest $VERSION checksum mismatch for $A (got $GOT)"; exit 1; }
    mkdir -p "$dl/x"
    case "$A" in
      *.zip) if command -v unzip >/dev/null 2>&1; then unzip -q "$dl/$A" -d "$dl/x"; else powershell -NoProfile -Command "Expand-Archive -Path '$(cygpath -w "$dl/$A")' -DestinationPath '$(cygpath -w "$dl/x")'"; fi ;;
      *) tar -xzf "$dl/$A" -C "$dl/x" ;;
    esac
    mkdir -p "$DEST"
    # A part file of this job's own: two jobs installing the same version at once each rename a whole copy into place.
    cp "$dl/x/$BIN" "$DEST/$BIN.part.$$" && chmod +x "$DEST/$BIN.part.$$" && mv -f "$DEST/$BIN.part.$$" "$DEST/$BIN"
    rm -rf "$dl"
    echo "cargo-nextest $VERSION installed in $DEST"
  else
    echo "cargo-nextest $VERSION kept in $DEST"
  fi
  PATH="$DEST:$PATH"
  if [ "$RUNNER_OS" = Windows ]; then cygpath -w "$DEST" >> "$GITHUB_PATH"; else echo "$DEST" >> "$GITHUB_PATH"; fi
fi
# A version probe that fails says how (exit or signal, its last words), as the Rust command does (ER-27).
OUT=$(probe "cargo-nextest nextest --version" cargo-nextest nextest --version) || OUT=''
GOT=$(printf '%s\n' "$OUT" | awk 'NR == 1 { print $2 }')
[ "$GOT" = "$VERSION" ] || { echo "::error::cargo-nextest is ${GOT:-missing} on this runner, the pin is $VERSION (.gitea/actions/host-tools)"; exit 1; }
echo "cargo-nextest $GOT"
