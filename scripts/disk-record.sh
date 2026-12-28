#!/bin/bash
# disk-record.sh <dir> <kind> [link-worktree]: writes an owner record for a folder a tool made (`./dev disk record`, ER-2 owner
# records), so a later cleanup can tell whose it is. Never fails its caller: where `./dev disk` does not answer it does
# nothing, and when the record fails it says so; it exits 0 both times.
# Environment: PADDOCK_DEV the dev tool (default: the repository root's dev, found from this script, never the current folder's).
[ $# -ge 2 ] || { echo "usage: disk-record.sh <dir> <kind> [link-worktree]" >&2; exit 0; }
DEV=${PADDOCK_DEV:-$(cd "$(dirname "$0")/.." && pwd)/dev}
"$DEV" disk --help >/dev/null 2>&1 || exit 0 # absent or not built: nothing to record
"$DEV" disk record "$1" --kind "$2" --link "${3:-$PWD}" >/dev/null || echo "disk-record: no owner record was written for $1: see the error above" >&2
exit 0
