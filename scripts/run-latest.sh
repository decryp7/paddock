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
# The lock is the shared kernel lock (scripts/shell-lock.sh: flock, through perl, as ./dev's toolchain lock) on <folder>.flock: it dies with its holder, so none
# is ever left behind. A call that needs no fetch and finds its export cached takes no lock. A busy lock is waited for only
# briefly (the callers' hooks time out after 10 s), then the cache is used.
# Fallbacks, each with one warning line on stderr: fetch failed -> the ref as it is; export failed or no ref -> the newest
# cached export; none -> the script in the working checkout, so a safety rule never disappears.
# One structured event per call goes to <cache>/run-latest.log (bounded).
#
# Repository: RUN_LATEST_REPO, else the git top level of the current folder, else $CLAUDE_PROJECT_DIR (the launcher may be
# installed anywhere, e.g. ~/.paddock-dev/bin: it never looks beside itself for the repository, only for shell-lock.sh).
# Settings: git config paddock.runLatestFetchMinutes (default 10; env RUN_LATEST_FETCH_MINUTES wins), RUN_LATEST_REF (default
# origin/main), RUN_LATEST_FETCH_SECS (default 5, the longest a fetch may take), RUN_LATEST_LOCK_SECS (default 2).
set -u
rel=${1:-}
[ -n "$rel" ] || { echo "run-latest: usage: run-latest.sh <repo-relative-path> [args...]" >&2; exit 2; }
shift
case "$rel" in /* | ../* | */../* | */.. | ..) echo "run-latest: '$rel' must be a path inside the repository, without '..'" >&2; exit 2 ;; esac
rel=${rel#./}
case "$rel" in */*) dir=${rel%/*} ;; *) dir=. ;; esac
file=${rel##*/}

start=$SECONDS
repo=${RUN_LATEST_REPO:-}
# probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
[ -n "$repo" ] || repo=$(git rev-parse --show-toplevel 2>/dev/null) || repo=""
[ -n "$repo" ] || repo=${CLAUDE_PROJECT_DIR:-}
[ -n "$repo" ] || { echo "run-latest: no repository: run it inside one, or set RUN_LATEST_REPO" >&2; exit 2; }
# probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
common=$(git -C "$repo" rev-parse --path-format=absolute --git-common-dir 2>/dev/null) || common=""
ref=${RUN_LATEST_REF:-origin/main}
warn=""
add_warn() { warn="${warn:+$warn, }$1"; }

source=in-checkout tree="" fetch=skipped target="$repo/$rel" base=""
if [ -z "$common" ]; then
  add_warn "no git repository found at '$repo'"
else
  base=$common/paddock/run-latest
  key=$(printf %s "$dir" | tr / _)
  cache=$base/$key
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  mkdir -p "$cache" 2>/dev/null || { add_warn "cannot create $cache"; base=""; }
fi

log_event() {
  [ -n "$base" ] || return 0
  local f=$base/run-latest.log
  local reason=${warn//\\/\\\\}
  reason=${reason//\"/\\\"}
  printf '{"ts":"%s","event":"run-latest-resolve","path":"%s","ref":"%s","tree":"%s","source":"%s","fetch":"%s","reason":"%s","seconds":%d,"pid":%d}\n' \
    "$(date -u +%Y-%m-%dT%H:%M:%SZ)" "$rel" "$ref" "$tree" "$source" "$fetch" "$reason" $((SECONDS - start)) $$ >>"$f" 2>/dev/null
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  if [ "$(wc -c <"$f" 2>/dev/null || echo 0)" -gt 262144 ]; then
    # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
    tail -n 500 "$f" >"$f.$$" 2>/dev/null && mv "$f.$$" "$f" 2>/dev/null
  fi
}

# The one kernel lock of the shell scripts (scripts/shell-lock.sh), found beside this script: in the repository, and in the installed
# folder, where `./dev hooks install-launcher` puts both. A launcher without it goes on without the lock, with the warning below.
here=$(cd "$(dirname "$0")" 2>/dev/null && pwd) || here=""
# probe-quiet: a launcher installed without its helper goes on without the lock; the caller's warning names it
if [ -r "$here/shell-lock.sh" ]; then . "$here/shell-lock.sh"; else shell_lock_take() { return 2; }; fi
lock_secs=${RUN_LATEST_LOCK_SECS:-2} # digits; the helper reads anything else as 2 and `08` as 8
acquire() { # take the kernel lock on descriptor 9: 0 held, 1 busy for the whole wait, else it cannot be used here
  shell_lock_take "$base/$key.flock" "$lock_secs" 2
}

drop_old_lock() { # a launcher before this one locked with a folder; one killed before writing its owner left it for ever
  local old=$base/$key.lock
  [ -d "$old" ] || return 0
  # older than a minute, so no launcher is between making it and writing its owner; rmdir refuses a folder with an owner in it
  # probe-quiet: a folder that cannot be removed blocks nothing: this launcher does not use it
  [ -z "$(find "$old" -maxdepth 0 -mmin +1 2>/dev/null)" ] || ! rmdir "$old" 2>/dev/null || add_warn "removed an ownerless lock folder an older launcher left"
}

fetch_due() {
  local mins=${RUN_LATEST_FETCH_MINUTES:-$(git -C "$repo" config --get paddock.runLatestFetchMinutes 2>/dev/null || true)}
  case "${mins:-}" in '' | *[!0-9]*) mins=10 ;; esac
  local stamp=$cache/fetch-stamp
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  [ "$mins" -eq 0 ] || [ ! -e "$stamp" ] || [ -z "$(find "$stamp" -mmin -"$mins" 2>/dev/null)" ]
}

resolve_tree() {
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  tree=$(git -C "$repo" rev-parse --verify -q "$spec" 2>/dev/null) || tree=""
}

maybe_fetch() {
  local stamp=$cache/fetch-stamp
  fetch_due || return 0
  local remote=${ref%%/*} branch=${ref#*/} p i max=$(( ${RUN_LATEST_FETCH_SECS:-5} * 10 ))
  GIT_TERMINAL_PROMPT=0 git -C "$repo" fetch --quiet "$remote" "$branch" </dev/null >/dev/null 2>&1 9>&- & # never inherits the lock
  p=$!
  i=0
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  while kill -0 "$p" 2>/dev/null && [ "$i" -lt "$max" ]; do sleep 0.1; i=$((i + 1)); done
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  if kill -0 "$p" 2>/dev/null; then kill "$p" 2>/dev/null; wait "$p" 2>/dev/null; fetch=timeout
  elif wait "$p"; then fetch=done
  else fetch=failed; fi
  touch "$stamp" 2>/dev/null # a failed fetch is not retried for N minutes either: an agent is never blocked on every call
  [ "$fetch" = done ] || add_warn "fetch of $ref $fetch, using what is cached"
}

fill() { # export the folder at $tree into $cache/$tree: temporary folder, then one atomic rename
  local tmp
  tmp=$(mktemp -d "$cache/.tmp.XXXXXX") || return 1
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  if git -C "$repo" archive "$tree" 2>/dev/null | tar -x -C "$tmp" 2>/dev/null && [ -n "$(ls -A "$tmp")" ]; then
    # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
    # Without the lock (no perl) two calls can fill at once: `mv` of a folder onto an existing folder moves it *inside*, so what is
    # left of our temporary folder in the export is removed, whichever call renamed first.
    mv "$tmp" "$cache/$tree" 2>/dev/null || { rm -rf "$tmp"; [ -d "$cache/$tree" ]; }
    rm -rf "${cache:?}/$tree/${tmp##*/}"
  else rm -rf "$tmp"; return 1; fi
}

evict() { # keep the 3 newest exports (by last use), sweep temporary folders a day old
  local d n=0
  [ -z "$tree" ] || n=1 # the export in use always stays
  # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
  for d in $(ls -t "$cache" 2>/dev/null); do
    case "$d" in *[!0-9a-f]* | '') continue ;; esac
    [ "$d" != "$tree" ] || continue
    n=$((n + 1))
    [ "$n" -le 3 ] || rm -rf "${cache:?}/$d"
  done
  find "$cache" -maxdepth 1 -name '.tmp.*' -mtime +1 -exec rm -rf {} + 2>/dev/null
}

if [ -n "$base" ]; then
  drop_old_lock
  spec=$ref:$dir
  [ "$dir" = . ] && spec=$ref^{tree}
  resolve_tree
  if ! fetch_due && [ -n "$tree" ] && [ -e "$cache/$tree/$file" ]; then
    source=cached # most calls: nothing to fetch or to fill, so no lock
  else
    got=0
    acquire || got=$?
    case $got in
      0) ;;
      1) add_warn "lock busy for ${lock_secs} s, went without it" ;;
      *) add_warn "no kernel lock here (perl flock), went on without it" ;; # fill is still a rename of a temporary folder
    esac
    [ "$got" = 1 ] || maybe_fetch
    resolve_tree
    if [ -z "$tree" ]; then add_warn "$spec not found"
    elif [ -d "$cache/$tree" ]; then source=cached
    elif [ "$got" = 1 ]; then tree="" # the holder is filling: the newest cached export, below
    elif fill; then source=fresh; evict
    else add_warn "export of $spec failed"; tree=""; fi
    [ "$got" != 0 ] || shell_lock_drop
  fi
  if [ -z "$tree" ] || [ ! -e "$cache/$tree/$file" ]; then
    newest=""
    # probe-quiet: a fallback chain; a failure takes the next source and the one warning line at the end says what was used
    for d in $(ls -t "$cache" 2>/dev/null); do
      case "$d" in *[!0-9a-f]* | '') continue ;; esac
      [ -e "$cache/$d/$file" ] && { newest=$d; break; }
    done
    if [ -n "$newest" ]; then tree=$newest source=stale-cache
    else tree="" source=in-checkout; add_warn "nothing cached, running the checkout's own $rel"; fi
  fi
  if [ -n "$tree" ]; then target=$cache/$tree/$file; touch "$cache/$tree" 2>/dev/null; fi
fi

log_event
[ -z "$warn" ] || echo "run-latest: $warn" >&2
[ -e "$target" ] || { echo "run-latest: $rel not found ($target)" >&2; exit 1; }
exec "$target" "$@"
