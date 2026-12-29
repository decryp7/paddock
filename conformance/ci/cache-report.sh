#!/usr/bin/env bash
# The one reader of what an actions/cache step did (ADR 0115): every cache step of a job reports through it, from the step's own outputs
# (`cache-hit`, `cache-matched-key`, and for a separate save step its outcome), never from log text or from what a later step guesses.
#
#   cache-report.sh outcome <cache-hit> <matched-key>         prints exact | partial | miss
#   cache-report.sh line <name> <key> <cache-hit> <matched-key> <saved>
#                                                              the job-summary line and one `cache-report:` line for the audit
# <cache-hit> is actions/cache's output: "true" for an exact key, "false" for a restore-keys match, empty for no match or a step that did
# not run. <saved> is yes | no | pending | n/a: `pending` is a save in actions/cache's post step at the end of the job (its result cannot be
# known here; `ci cache-audit` reads whether the key ever got saved), `n/a` is a cache that is never saved by this job.
#   cache-report.sh save <name> <key> <outcome>                a save step's own result (success or not): outcome=save, saved yes | no
#                                                              An empty <key>: the cache was not asked, and that is said, never left
#                                                              out and never a miss (ER-33).
#   cache-report.sh note <name> <outcome> <saved> <key>        only the `cache-report:` line, for a step that words its own summary
# The `cache-report:` line is the fixed format `ci cache-audit` (tools/paddock-dev) reads from a job log: change both together.
set -euo pipefail

outcome() {
  local hit="${1:-}" matched="${2:-}"
  if [ "$hit" = true ]; then echo exact
  elif [ -n "$matched" ]; then echo partial
  else echo miss; fi
}

# The one writer of the `cache-report:` line: to the log, and kept for the job's record.
note() {
  local line="cache-report: name=$1 outcome=$2 saved=$3 key=$4"
  echo "$line"
  # For the job's record, which `./dev runs log --program` shows; a record without it is still right.
  if [ "${DEVKIT_RECORD:-}" = 1 ] && [ -n "${RUNNER_TEMP:-}" ]; then
    { mkdir -p "$RUNNER_TEMP/job-record" && echo "$line" >> "$RUNNER_TEMP/job-record/cache-reports.txt"; } || echo "cache-report: not kept for the job's record"
  fi
}

case "${1:-}" in
  outcome) shift; outcome "$@" ;;
  note) shift; note "${1:?name}" "${2:?outcome}" "${3:?saved}" "${4:-none}" ;;
  line)
    shift
    name="${1:?name}" key="${2:-}" hit="${3:-}" matched="${4:-}" saved="${5:-n/a}"
    if [ -z "$key" ]; then
      echo "- $name cache: skipped (the Actions cache service did not answer, or the step did not run)" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
      note "$name" skipped n/a none
      exit 0
    fi
    o="$(outcome "$hit" "$matched")"
    case "$o" in
      exact) what="restored: exact hit" ;;
      partial) what="restored: partial hit (matched \`$matched\`)" ;;
      *) what="restored: miss" ;;
    esac
    case "$saved" in
      yes) sv="saved: yes (found again by key)" ;;
      no) sv="saved: NO" ;;
      pending) sv="saved: pending (actions/cache's post step at the end of the job; a failed save is only a warning in its log)" ;;
      *) sv="saved: not by this job" ;;
    esac
    echo "- $name cache \`$key\`: $what; $sv" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
    note "$name" "$o" "$saved" "$key"
    ;;
  save)
    shift
    name="${1:?name}" key="${2:-}" result="${3:-}"
    if [ "$result" = success ]; then sv=yes; sw="saved: yes"; else sv=no; sw="saved: NO (the save step ended '${result:-not run}')"; fi
    echo "- $name cache \`$key\`: $sw" | tee -a "${GITHUB_STEP_SUMMARY:-/dev/null}"
    note "$name" save "$sv" "$key"
    [ "$sv" = yes ] || echo "::warning::cache-report: the save of cache \`$key\` did not succeed. Next step: read the save step's log (cache server, size limit)."
    ;;
  *) echo "usage: cache-report.sh outcome <hit> <matched> | note <name> <outcome> <saved> <key> | line <name> <key> <hit> <matched> <saved> | save <name> <key> <outcome>" >&2; exit 2 ;;
esac
