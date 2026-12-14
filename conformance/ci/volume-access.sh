#!/usr/bin/env bash
# The first step of every macOS job (the job-isolation action's acquire; user decision 419): the job can read and write its work
# folder, its job temp folder and the CI home. On 2026-12-14 the Mac runner lost its access to the external work volume in the
# middle of a job ("Operation not permitted", also in the runner's own teardown; rule 54 run 10353). The cause is macOS privacy
# control (Removable Volumes), not code, so the job fails here at once with one ::error:: naming the cause and the next step instead
# of failing later in a build with a message about something else.
#
#   bash conformance/ci/volume-access.sh      env: GITHUB_WORKSPACE, RUNNER_TEMP, PADDOCK_CI_HOME (default $HOME/.paddock-ci)
#
# A check changes nothing (ER-45): it never creates a folder (a CI home that does not exist yet is fine: ci-home.sh makes the default
# and refuses a relocated one that is missing), and the probe file it writes in each folder is removed at once. Nothing but macOS is
# checked.
set -uo pipefail

if [ "$(uname -s)" != Darwin ]; then
  echo "volume-access: not macOS, nothing to check"
  exit 0
fi

fail() {
  echo "::error::Removable Volumes access lost for the runner: $1 ($2); re-grant it in System Settings > Privacy & Security (Removable Volumes and Full Disk Access for the runner), then rerun"
  exit 1
}

folders=()
[ -z "${GITHUB_WORKSPACE:-}" ] || folders+=("$GITHUB_WORKSPACE")
[ -z "${RUNNER_TEMP:-}" ] || folders+=("$RUNNER_TEMP")
if [ -n "${PADDOCK_CI_HOME:-}" ]; then
  folders+=("$PADDOCK_CI_HOME")
elif [ -n "${HOME:-}" ]; then
  folders+=("$HOME/.paddock-ci")
fi

checked=0
for d in "${folders[@]}"; do
  err=$(ls -d -- "$d" 2>&1 >/dev/null) || {
    case "$err" in
      *"No such file"*) continue ;;
      *) fail "cannot look at $d" "${err##*: }" ;;
    esac
  }
  [ -d "$d" ] || continue
  err=$(ls -- "$d" 2>&1 >/dev/null) || fail "cannot read $d" "${err##*: }"
  probe="$d/.paddock-volume-access.$$"
  err=$( (: >"$probe") 2>&1) || fail "cannot write in $d" "${err##*: }"
  rm -f -- "$probe" 2>/dev/null || fail "cannot remove a file in $d" "rm failed"
  checked=$((checked + 1))
done
echo "volume-access: $checked folder(s) readable and writable, ok"
