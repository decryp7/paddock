#!/usr/bin/env sh
# Downloads the official prebuilt libduckdb for this platform, verifies its pinned SHA-256 and
# unpacks it into a cache directory, so debrief-store-duck links DuckDB without compiling its C++ sources
# (the `bundled` feature needs several GB of RAM and many minutes).
#
#   eval "$(crates/debrief-store-duck/scripts/fetch-libduckdb.sh [cache-dir])"
#
# prints `export DUCKDB_LIB_DIR=... DUCKDB_INCLUDE_DIR=...` (and PATH on Windows, where the
# executable needs duckdb.dll next to it or on PATH). The version must match the `duckdb` crate:
# duckdb-rs 1.20001.x = DuckDB 2.0.1. Checksums are the GitHub release API digests of v2.0.1. macOS is Apple silicon
# only (osx-arm64): Intel Macs are not supported (CHANGELOG; DuckDB 2.1 drops them too).
set -eu

VERSION=2.0.1
CACHE=${1:-${CARGO_TARGET_DIR:-target}/libduckdb}

case "$(uname -s)-$(uname -m)" in
  MINGW*-x86_64 | MSYS*-x86_64 | CYGWIN*-x86_64)
    ASSET=duckdb-shared-libs-windows-amd64.tar.gz; SHA=d51f23831423b82418ee1d5bae324484f9fbe4a2c2424fa5b6be3392453c62ce ;;
  MINGW*-aarch64 | MSYS*-aarch64)
    ASSET=duckdb-shared-libs-windows-arm64.tar.gz; SHA=8b5a2b23f78f96bcf8b22204629f02f6b49e08383717338c6b5f951874d1f09e ;;
  Linux-x86_64)
    ASSET=duckdb-shared-libs-linux-amd64.tar.gz; SHA=e25502612fed533a243b61f23a2a574daad030e7e88906222a5f0ab30d06769e ;;
  Linux-aarch64)
    ASSET=duckdb-shared-libs-linux-arm64.tar.gz; SHA=811e8b4d0226f5e531f583aadc798070ffb33b350e3823be563a2ebeb2c68593 ;;
  Darwin-arm64)
    ASSET=duckdb-shared-libs-osx-arm64.tar.gz; SHA=d71e4800350f1135bc3f80a2e5cbcc01e199ca03759edf5a376db308b514b341 ;;
  Darwin-x86_64)
    echo "Intel Macs are not supported: Debrief supports Apple silicon Macs only (DuckDB ships an osx-amd64 library, but Debrief does not build or test for it)" >&2; exit 1 ;;
  *) echo "no pinned libduckdb for $(uname -s)-$(uname -m)" >&2; exit 1 ;;
esac

DIR="$CACHE/$VERSION/${ASSET%.tar.gz}"
if [ ! -f "$DIR/.verified" ]; then
  mkdir -p "$CACHE/$VERSION"
  ARCHIVE="$CACHE/$VERSION/$ASSET"
  # No `curl --retry`: the macOS 27.3 curl exits 0 after a failed transfer with it (docs/lessons.md). Our loop, and the file must exist.
  ok=0
  for n in 1 2 3 4; do
    rm -f "$ARCHIVE"
    if curl -fsSL -o "$ARCHIVE" "https://github.com/duckdb/duckdb/releases/download/v$VERSION/$ASSET" && [ -f "$ARCHIVE" ]; then ok=1; break; fi
    rm -f "$ARCHIVE"
    if [ "$n" -lt 4 ]; then sleep "$n"; fi
  done
  [ "$ok" = 1 ] || { echo "could not download $ASSET (v$VERSION); check the network path to github.com" >&2; exit 1; }
  GOT=$(sha256sum "$ARCHIVE" 2>/dev/null | cut -d' ' -f1 || shasum -a 256 "$ARCHIVE" | cut -d' ' -f1)
  if [ "$GOT" != "$SHA" ]; then
    rm -f "$ARCHIVE"
    echo "SHA-256 mismatch for $ASSET: expected $SHA, got $GOT" >&2
    exit 1
  fi
  rm -rf "$DIR"
  mkdir -p "$DIR"
  # A fresh, empty directory; only the library, import library and headers are used.
  # Git for Windows' GNU tar takes `C:` in a path for a remote host: --force-local (bsdtar has no such option).
  if tar --version 2>/dev/null | grep -q 'GNU tar'; then tar --force-local -xzf "$ARCHIVE" -C "$DIR"; else tar -xzf "$ARCHIVE" -C "$DIR"; fi
  touch "$DIR/.verified"
fi

ABS=$(cd "$DIR" && pwd)
# Cargo build scripts on Windows need a native path (C:/...), the shell's PATH a POSIX one.
NATIVE=$ABS
command -v cygpath >/dev/null 2>&1 && NATIVE=$(cygpath -m "$ABS")
echo "export DUCKDB_LIB_DIR='$NATIVE' DUCKDB_INCLUDE_DIR='$NATIVE'"
case "$ASSET" in
  duckdb-shared-libs-windows-*) echo "export PATH='$ABS':\"\$PATH\"" ;;
  duckdb-shared-libs-linux-*) echo "export LD_LIBRARY_PATH='$ABS':\"\${LD_LIBRARY_PATH:-}\"" ;;
  duckdb-shared-libs-osx-*) echo "export DYLD_LIBRARY_PATH='$ABS':\"\${DYLD_LIBRARY_PATH:-}\"" ;;
esac
