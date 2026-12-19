#!/bin/bash
# run-latest.sh <repo-relative-path> [args...]: run a script of this repository as it is on origin/main, not as the
# checkout this tool was started from has it (a checkout that is not updated runs old hooks forever; build decision 800).
# Generic: it knows nothing about any agent tool, CI system or git hook. stdin, args, environment, exit code and output of the
# script pass through unchanged (exec). The script's whole folder is exported, so siblings and lib/ beside it work; a
# script that reads files outside its folder must find them itself (a checkout path, git).
#
# How: the folder of <path> at the ref is exported (`git archive`) into <git common dir>/paddock/run-latest/<folder>/<tree id>,
# made in a temporary folder and renamed into place under one lock; the last 3 exports of a folder are kept (ER-51,
# docs/kept-folders.toml, entry run-latest). The ref is fetched at most every N minutes and never for longer than a few seconds.
# Fallbacks, each with one warning line on stderr: fetch failed -> the ref as it is; export failed or no ref -> the newest
# cached export; none -> the script in the working checkout, so a safety rule never disappears.
# One structured event per call goes to <cache>/run-latest.log (bounded).
#
# Repository: RUN_LATEST_REPO, else the git top level of the current folder, else $CLAUDE_PROJECT_DIR, else this script's folder.
# Settings: git config paddock.runLatestFetchMinutes (default 10; env RUN_LATEST_FETCH_MINUTES wins), RUN_LATEST_REF (default
# origin/main), RUN_LATEST_FETCH_SECS (default 5, the longest a fetch may take), RUN_LATEST_LOCK_SECS (default 20).
set -u
rel=${1:-}
[ -n "$rel" ] || { echo "run-latest: usage: run-latest.sh <repo-relative-path> [args...]" >&2; exit 2; }
shift
case "$rel" in /* | ../* | */../* | */.. | ..) echo "run-latest: '$rel' must be a path inside the repository, without '..'" >&2; exit 2 ;; esac
rel=${rel#./}
case "$rel" in */*) dir=${rel%/*} ;; *) dir=. ;; esac
file=${rel##*/}

start=$SECONDS
here=$(cd "$(dirname "$0")" && pwd)
repo=${RUN_LATEST_REPO:-}
[ -n "$repo" ] || repo=$(git rev-parse --show-toplevel 2>/dev/null) || repo=
[ -n "$repo" ] || repo=${CLAUDE_PROJECT_DIR:-}
[ -n "$repo" ] || repo=$here/..
common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || common=
ref=${RUN_LATEST_REF:-origin/main}
warn=""
add_warn() { warn="${warn:+$warn; }$1"; }

source=in-checkout tree="" fetch=skipped target="$repo/$rel" base=""
if [ -z "$common" ]; then
  add_warn "no git repository found at '$repo'"
else
  base=$common/paddock/run-latest
  key=${dir//\//_}
  cache=$base/$key
  mkdir -p "$cache" 2>/dev/null || { add_warn "cannot create $cache"; base=""; }
fi

log_event() {
  [ -n "$base" ] || return 0
  local f=$base/run-latest.log
  printf '{"ts":"%s","event":"run-latest-resolve","path":"%s","ref":"%s","tree":"%s","source":"%s","fetch":"%s","seconds":%d,"pid":%d}\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$rel" "$ref" "$tree" "$source" "$fetch" $((SECONDS - start)) $$ >>"$f" 2>/dev/null
  if [ "$(wc -c <"$f" 2>/dev/null || echo 0)" -gt 262144 ]; then
    tail -n 500 "$f" >"$f.$$" 2>/dev/null && mv "$f.$$" "$f" 2>/dev/null
  fi
}

locked=0
lock=""
release() { [ "$locked" = 1 ] && rm -rf "${lock:?}" && locked=0; return 0; }
trap release EXIT
lstart() { ps -o lstart= -p "$1" 2>/dev/null | tr -s ' '; }
acquire() { # one lock for the whole fetch and fill; a holder is judged by pid AND start time (pid reuse)
  lock=$base/$key.lock
  local waited=0 max=$(( ${RUN_LATEST_LOCK_SECS:-20} * 10 )) holder pid st
  while ! mkdir "$lock" 2>/dev/null; do
    holder=$(cat "$lock/owner" 2>/dev/null) || holder=""
    pid=${holder%% *} st=${holder#* }
    if [ -n "$pid" ] && { ! kill -0 "$pid" 2>/dev/null || [ "$(lstart "$pid")" != "$st" ]; }; then
      rm -rf "${lock:?}"; continue # the holder is gone
    fi
    waited=$((waited + 1))
    [ "$waited" -le "$max" ] || return 1
    sleep 0.1
  done
  locked=1
  echo "$$ $(lstart $$)" >"$lock/owner"
}

maybe_fetch() {
  local mins=${RUN_LATEST_FETCH_MINUTES:-$(git -C "$repo" config --get paddock.runLatestFetchMinutes 2>/dev/null || true)}
  case "${mins:-}" in '' | *[!0-9]*) mins=10 ;; esac
  local stamp=$cache/fetch-stamp
  if [ "$mins" -gt 0 ] && [ -e "$stamp" ] && [ -n "$(find "$stamp" -mmin -"$mins" 2>/dev/null)" ]; then fetch=skipped; return 0; fi
  local remote=${ref%%/*} branch=${ref#*/} p i max=$(( ${RUN_LATEST_FETCH_SECS:-5} * 10 ))
  GIT_TERMINAL_PROMPT=0 git -C "$repo" fetch --quiet "$remote" "$branch" </dev/null >/dev/null 2>&1 &
  p=$!
  i=0
  while kill -0 "$p" 2>/dev/null && [ "$i" -lt "$max" ]; do sleep 0.1; i=$((i + 1)); done
  if kill -0 "$p" 2>/dev/null; then kill "$p" 2>/dev/null; wait "$p" 2>/dev/null; fetch=timeout
  elif wait "$p"; then fetch=done
  else fetch=failed; fi
  touch "$stamp" 2>/dev/null # a failed fetch is not retried for N minutes either: an agent is never blocked on every call
  [ "$fetch" = done ] || add_warn "fetch of $ref $fetch, using what is cached"
}

fill() { # export the folder at $tree into $cache/$tree: temporary folder, then one atomic rename
  local tmp
  tmp=$(mktemp -d "$cache/.tmp.XXXXXX") || return 1
  if git -C "$repo" archive "$tree" 2>/dev/null | tar -x -C "$tmp" 2>/dev/null && [ -n "$(ls -A "$tmp")" ]; then
    mv "$tmp" "$cache/$tree" 2>/dev/null || { rm -rf "$tmp"; [ -d "$cache/$tree" ]; }
  else rm -rf "$tmp"; return 1; fi
}

evict() { # keep the 3 newest exports (by last use), sweep temporary folders a day old
  local d n=0
  [ -z "$tree" ] || n=1 # the export in use always stays
  for d in $(ls -t "$cache" 2>/dev/null); do
    case "$d" in *[!0-9a-f]* | '') continue ;; esac
    [ "$d" != "$tree" ] || continue
    n=$((n + 1))
    [ "$n" -le 3 ] || rm -rf "${cache:?}/$d"
  done
  find "$cache" -maxdepth 1 -name '.tmp.*' -mtime +1 -exec rm -rf {} + 2>/dev/null
}

if [ -n "$base" ]; then
  acquire || add_warn "lock busy for ${RUN_LATEST_LOCK_SECS:-20}s, went without it"
  [ "$locked" = 1 ] && maybe_fetch
  spec=$ref:$dir
  [ "$dir" = . ] && spec=$ref^{tree}
  tree=$(git -C "$repo" rev-parse --verify -q "$spec" 2>/dev/null) || tree=""
  if [ -n "$tree" ]; then
    if [ -d "$cache/$tree" ]; then source=cached
    elif [ "$locked" = 1 ] && fill; then source=fresh
    else add_warn "export of $spec failed"; tree=""; fi
  else add_warn "$spec not found"; fi
  if [ -z "$tree" ] || [ ! -e "$cache/$tree/$file" ]; then
    newest=""
    for d in $(ls -t "$cache" 2>/dev/null); do
      case "$d" in *[!0-9a-f]* | '') continue ;; esac
      [ -e "$cache/$d/$file" ] && { newest=$d; break; }
    done
    if [ -n "$newest" ]; then tree=$newest source=stale-cache
    else tree="" source=in-checkout; add_warn "nothing cached, running the checkout's own $rel"; fi
  fi
  if [ -n "$tree" ]; then target=$cache/$tree/$file; touch "$cache/$tree" 2>/dev/null; fi
  [ "$locked" = 1 ] && evict
  release
fi

log_event
[ -z "$warn" ] || echo "run-latest: $warn" >&2
[ -e "$target" ] || { echo "run-latest: $rel not found ($target)" >&2; exit 1; }
trap - EXIT
exec "$target" "$@"
