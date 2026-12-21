#!/usr/bin/env bash
# A tag run's npm and Angular caches (ADR 0085 §4 item 1, rule 78): the tag reads none that a branch run can write. Run instead
# of the node-caches action on a tag, from the checkout the build uses (the kept clone on a host):
#   bash conformance/ci/tag-node-caches.sh [<angular dir>]
# - npm_config_cache becomes a new folder under the runner's per-job $RUNNER_TEMP (appended to $GITHUB_ENV), so `npm ci`
#   downloads every package and checks it against the lockfile's integrity, with no kept cache folder in between.
# - <angular dir>/.angular/cache is removed when it is there: an earlier run of node-caches in a kept checkout left it as a
#   link to the kept Angular cache. A link (a junction on Windows) is removed as a link, never through it.
set -euo pipefail
angular="${1:-}"
: "${RUNNER_TEMP:?RUNNER_TEMP is not set: run this in a CI job}"
: "${GITHUB_ENV:?GITHUB_ENV is not set: run this in a CI job}"
cache="$RUNNER_TEMP/npm-cache-tag-${GITHUB_RUN_ID:-local}"
rm -rf "$cache"
mkdir -p "$cache"
if command -v cygpath >/dev/null; then echo "npm_config_cache=$(cygpath -w "$cache")" >> "$GITHUB_ENV"; else echo "npm_config_cache=$cache" >> "$GITHUB_ENV"; fi
echo "tag-node-caches: npm $cache (new, this run only)"
[ -n "$angular" ] || exit 0
link="$angular/.angular/cache"
# A Windows junction is a directory to git bash (`-L` is false for it), and `rm -rf` through it would delete the kept cache it points to:
# ask the file system whether the path is a reparse point first, and remove only the link itself. The question is locale-free (PowerShell
# prints True or False) and fails closed: any other answer stops the step, never an `rm -rf` on a path that might be a junction. It is
# asked only for a path that exists (a host with no kept cache has nothing to remove).
is_reparse_point() {
  command -v cygpath >/dev/null || return 1
  local answer
  answer="$(powershell -NoProfile -NonInteractive -Command "[bool]((Get-Item -LiteralPath '$(cygpath -w "$1")' -Force).Attributes -band 'ReparsePoint')" 2>&1 | tr -d '\r' || true)"
  case "$answer" in
    True) return 0 ;;
    False) return 1 ;;
    *) echo "::error::cannot tell whether $1 is a link or a junction (PowerShell said: ${answer:-nothing}). Next step: remove $1 by hand on this runner; a tag must not read a kept Angular cache." >&2; exit 1 ;;
  esac
}
if [ -L "$link" ] || { [ -e "$link" ] && is_reparse_point "$link"; }; then
  if command -v cygpath >/dev/null; then cmd //c rmdir "$(cygpath -w "$link")" >/dev/null 2>&1 || rm -f "$link" || true; else rm -f "$link" || true; fi
  echo "tag-node-caches: removed the link $link (the kept Angular cache is not read)"
elif [ -e "$link" ]; then
  rm -rf "$link"
  echo "tag-node-caches: removed $link (the build writes a new Angular cache)"
fi
if [ -e "$link" ] || [ -L "$link" ]; then
  echo "::error::$link is still there after removing it. Next step: remove it by hand on this runner; a tag must not read a kept Angular cache."
  exit 1
fi
