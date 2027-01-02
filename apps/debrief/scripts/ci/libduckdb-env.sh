#!/usr/bin/env bash
# Puts the pinned libduckdb on the CI job's paths through $GITHUB_ENV (DUCKDB_LIB_DIR, DUCKDB_INCLUDE_DIR and the loader path:
# LD_LIBRARY_PATH on Linux, DYLD_LIBRARY_PATH on macOS, PATH on Windows), for every job that builds or runs the workspace.
#
#   bash scripts/ci/libduckdb-env.sh
#
# The pinned download is fetched and its SHA-256 checked by crates/debrief-store-duck/scripts/fetch-libduckdb.sh, into a folder that
# outlives the job on a host runner (the job slot's kept folder libduckdb/<job>-<slot>, `./dev ci isolation path`: two jobs on one host
# never write the same archive) and into the job's temp folder in a container. Set on the loader path through GITHUB_ENV, never under
# `nice`/`env`, which macOS's SIP strips DYLD_* from.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
cd "$here/../.."
fetch=${DEBRIEF_FETCH_LIBDUCKDB:-crates/debrief-store-duck/scripts/fetch-libduckdb.sh}
dev=${DEBRIEF_DEV:-../../dev}  # Paddock's ./dev: `ci isolation path` gives the kept folders of the job slot
want=$(sed -n 's/^VERSION=//p' "$fetch"); want=${want%%$'\n'*}
[ -n "$want" ] || { echo "::error::no VERSION= line in $fetch"; exit 1; }
out=${GITHUB_ENV:?GITHUB_ENV is not set}
# The loader paths as the job has them: fetch-libduckdb.sh's exports prepend to them too, and are not what is written.
ld_before=${LD_LIBRARY_PATH:-}
dyld_before=${DYLD_LIBRARY_PATH:-}

# MAJOR.MINOR.PATCH of the library: duckdb_v2.h (DUCKDB_V2_API_VERSION_*, DuckDB 2.x; its duckdb.h still says 1.5.6, the
# stable C API's version), else duckdb.h (DUCKDB_API_VERSION_*, DuckDB 1.x), or nothing.
header_version() {
  local dir="$1" h prefix v=
  if [ -f "$dir/duckdb_v2.h" ]; then h="$dir/duckdb_v2.h" prefix=DUCKDB_V2_API_VERSION
  elif [ -f "$dir/duckdb.h" ]; then h="$dir/duckdb.h" prefix=DUCKDB_API_VERSION
  else return 0; fi
  for part in MAJOR MINOR PATCH; do
    n=$(sed -n "s/^#define ${prefix}_$part \([0-9][0-9]*\).*/\1/p" "$h")
    v="$v${v:+.}${n%%$'\n'*}"
  done
  echo "$v"
}

# A host keeps it in the job slot's kept folder (job isolation), so a concurrent run of the same job never writes it too.
if [ "${RUNNER_OS:?}" = Linux ]; then keep="${RUNNER_TEMP:-/tmp}/libduckdb"
else keep="$(bash "$dev" ci isolation path libduckdb "${GITHUB_JOB:-job}")"; fi
# The script prints `export DUCKDB_LIB_DIR=... DUCKDB_INCLUDE_DIR=...` and the loader path. Its status is checked on its
# own: `eval "$(...)"` would swallow a failed download and leave the DUCKDB_LIB_DIR that the job came with in place. The CI
# images up to now set one, of another DuckDB.
if ! exports=$(bash "$fetch" "$keep"); then
  echo "::error::could not fetch libduckdb $want ($fetch failed; its error is above). Re-run the job; if the download keeps failing, check https://github.com/duckdb/duckdb/releases/tag/v$want."
  exit 1
fi
unset DUCKDB_LIB_DIR DUCKDB_INCLUDE_DIR
eval "$exports"
lib=${DUCKDB_LIB_DIR:?$fetch did not set DUCKDB_LIB_DIR}
loader=$lib
got=$(header_version "$lib")
# Only the first two numbers: the header names the version of the interface (DuckDB 2.0.1 ships one that says 2.0.0). The exact
# release is held by the check sum that the script compared and by the version in the folder's name.
if [ "${got%.*}" != "${want%.*}" ]; then
  echo "::error::the header of the fetched libduckdb in $lib says ${got:-no known version}, not the pinned $want: tests would run against another DuckDB than the app ships. Delete that folder and re-run the job."
  exit 1
fi
echo "libduckdb $want: $lib"

{
  echo "DUCKDB_LIB_DIR=$lib"
  echo "DUCKDB_INCLUDE_DIR=${DUCKDB_INCLUDE_DIR:-$lib}"
  case "$RUNNER_OS" in
    Linux) echo "LD_LIBRARY_PATH=$loader${ld_before:+:$ld_before}" ;;
    macOS) echo "DYLD_LIBRARY_PATH=$loader${dyld_before:+:$dyld_before}" ;;
  esac
} >> "$out"
if [ "$RUNNER_OS" = Windows ]; then cygpath -w "$loader" >> "${GITHUB_PATH:?GITHUB_PATH is not set}"; fi
