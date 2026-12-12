#!/usr/bin/env bash
# The kept clone of a host job (.gitea/actions/kept-clone; ADR 0025, "Kept clones"). A host runner checks out into a per-job folder that
# is deleted afterwards, so every job paid for a full fetch and a write of the whole tree (a checkout and stable-workspace were 38 % of
# a Windows job's step time, 28 % of a macOS job's; docs/benchmarks.md). Instead each job slot keeps ONE git clone in its own kept
# folder (job-isolation: src/<name>-<slot>), brought to the job's exact commit by a fetch of that commit and a checkout, so only what
# changed since the slot's last job crosses the network or the disk, and a profile (checkout-profiles.txt) leaves out the paths the job
# never reads (screenshots, review sheets).
#
# The caller (ci.yml) first runs actions/checkout sparse and partial (the `bootstrap` folders: the actions, their scripts and
# paddock-dev's inputs, which job-isolation needs), at the job's commit. This script then:
#   1. resolves the slot's kept folder (job-isolation.sh path src <name>): per slot, so concurrent jobs never share a clone;
#   2. creates the clone (no checkout, blob:none, depth 1) when it is missing, broken, of another repository or larger than
#      PADDOCK_KEPT_CLONE_MAX_MIB (default 3072);
#   3. cleans it (reset --hard, clean -ffdx: no file of the last job survives), fetches the exact commit (depth 1, no blobs) and then the
#      commits of it and of main (no trees: origin/main and a merge base, as on the other OS), writes the profile's sparse patterns, checks the commit out and re-applies the patterns;
#   4. verifies: HEAD is the commit, the tree has no change or stray file, no excluded path exists;
#   5. exports PADDOCK_WORKSPACE (the folder later steps build from) and, on macOS (where the work folder can be replaced), leaves a
#      link at the work folder.
# Every phase is bounded and logs its duration (ER-27). A clone that cannot be made never fails the job, and neither does a phase that
# hangs (bounded.sh soft mode): a phase that fails is retried once on a new clone (stale .git locks removed first), and then the work
# folder is expanded to the profile instead (one ::warning::; only the compile cache of the workspace crates is lost).
# The clone's .git survives between jobs and the clone is shared by every job of the slot, so nothing in it is trusted: every git
# command runs with core.hooksPath on an empty folder this script owns, .git/hooks is emptied, .git/info/attributes and info/exclude
# and refs/replace are removed (replace objects are ignored), and a local config key outside an allow-list (git's own defaults, the remote, the sparse settings) makes the clone be
# made again (one ::warning:: naming the key).
# The checkout's credentials (its http extraheader) are passed to git through the environment, never in a command line, never kept.
# Environment: RUNNER_OS, GITHUB_WORKSPACE, GITHUB_ENV, NAME (the kept folder's name), PROFILE, KEPT_CLONE_PROFILES (the profile file,
# default checkout-profiles.txt beside this script), PADDOCK_KEPT_CLONE_TIMEOUT (seconds per phase, default 900),
# PADDOCK_KEPT_CLONE_TIMEOUT_<ID> (one phase's own limit: RESOLVE, CREATE, CLEAN, FETCH, CHECKOUT, VERIFY, LINK; default the general one),
# PADDOCK_KEPT_CLONE_CLOCK_MARK (tests only: a file the test's hanging git writes; each phase's limit counts from it, and until it
# appears the phase is bounded by the general limit; bounded.sh's clock mark, ADR 0103 "Hang-point signal").
set -euo pipefail
here="$(cd "$(dirname "$0")" && pwd)"
tool=kept-clone
if [ "${RUNNER_OS:?RUNNER_OS is not set}" = Linux ]; then exit 0; fi # Linux jobs run in a container with a fixed workspace
started=$SECONDS
profiles="${KEPT_CLONE_PROFILES:-$here/checkout-profiles.txt}"
profile="${PROFILE:?PROFILE is not set}"
general_limit="${PADDOCK_KEPT_CLONE_TIMEOUT:-900}"
limit="$general_limit"
max_mib="${PADDOCK_KEPT_CLONE_MAX_MIB:-3072}"
hint="list and end processes using the CI home's src folder on the runner (a git or an editor left from an earlier job), then re-run the job."
scratch="$(mktemp -d)"
trap 'rm -rf "$scratch"' EXIT
# shellcheck source=bounded.sh
. "$here/bounded.sh"
# shellcheck source=safe-rm.sh
. "$here/safe-rm.sh"
export GIT_TERMINAL_PROMPT=0
BOUNDED_SOFT=1
# Every git command of this script: no hook of the kept clone's .git runs (core.hooksPath is a folder this script owns, empty).
empty_hooks="$scratch/no-hooks"
mkdir -p "$empty_hooks"
gq() { GIT_NO_REPLACE_OBJECTS=1 git -c core.hooksPath="$empty_hooks" "$@"; } # quiet: a probe whose failure is an answer
g() { # noisy: a failure names the command in the phase's stderr (ER-27)
  local rc=0 sub='' x skip=0
  for x in "$@"; do # the subcommand: the first word that is not -C <dir> or -c <key=value>
    if [ "$skip" = 1 ]; then skip=0; continue; fi
    case "$x" in -C|-c) skip=1 ;; -*) ;; *) sub="$x"; break ;; esac
  done
  gq "$@" || rc=$?
  [ "$rc" = 0 ] || echo "kept-clone: git $sub failed (exit $rc)" >&2
  return "$rc"
}
# phase <ID> <label> <function>: `bounded` with the phase's own limit, PADDOCK_KEPT_CLONE_TIMEOUT_<ID> (a whole number above 0), else the
# general one.
phase() {
  local var="PADDOCK_KEPT_CLONE_TIMEOUT_$1" own
  own="${!var:-}"
  if [[ "$own" =~ ^[1-9][0-9]*$ ]]; then limit="$own"; else limit="$general_limit"; fi
  clock_mark="${PADDOCK_KEPT_CLONE_CLOCK_MARK:-}" clock_wait="$general_limit"
  bounded "$2" "$3"
}
last_lines() { grep -v '^[[:space:]]*$' "$scratch/err" | tail -n 4 | tr '\r\n' '  '; } # whole lines, never cut in the middle of a path

# --- the profile -------------------------------------------------------------------------------------------------------------------
excludes=()
known=0
while read -r kind prof path _; do
  if [ "$kind" = exclude ]; then
    if [ "$prof" = "$profile" ]; then excludes+=("${path%/}"); fi
    known=1
  fi
done < <(grep -v '^[[:space:]]*#' "$profiles" | grep -v '^[[:space:]]*$' || true)
if [ "$profile" != full ] && [ "${#excludes[@]}" = 0 ]; then
  echo "::error::kept-clone: profile '$profile' is not declared in $profiles (an \`exclude $profile <path>\` line). Next step: declare it there, or use 'full'." ; exit 1
fi
[ "$known" = 1 ] || true

# apply_profile <tree>: the sparse patterns of the profile (everything but the excluded paths) for the tree's git.
apply_profile() {
  local tree="$1" p
  g -C "$tree" config core.sparseCheckout true
  g -C "$tree" config core.sparseCheckoutCone false
  mkdir -p "$tree/.git/info"
  { echo '/*'; for p in ${excludes[@]+"${excludes[@]}"}; do echo "!/$p/"; done; } > "$tree/.git/info/sparse-checkout"
}

# --- what the plain checkout left ----------------------------------------------------------------------------------------------------
ws="$(cd "$GITHUB_WORKSPACE" && pwd -P)"
sha="$(g -C "$ws" rev-parse HEAD)"
url="$(g -C "$ws" remote get-url origin)"
# The checkout's credential header, passed through the environment (git >= 2.31), never on a command line.
header="$(gq -C "$ws" config --local --get-regexp '^http\..*\.extraheader$' 2>/dev/null | head -n 1 | cut -d' ' -f2- || true)"
if [ -n "$header" ]; then
  export GIT_CONFIG_COUNT=1 GIT_CONFIG_KEY_0=http.extraheader GIT_CONFIG_VALUE_0="$header"
fi

# fallback <why>: build from the work folder, expanded to the profile; never fails the job for lack of a clone.
fallback() {
  echo "::warning::kept-clone: $1; building from the work folder (the compile cache misses the workspace crates)."
  apply_profile "$ws" || true
  g -C "$ws" read-tree -mu HEAD 2>&1 || echo "::warning::kept-clone: could not expand the work folder to the profile; steps that read paths outside the bootstrap will fail."
  exit 0
}

folder="$(printf '%s' "$NAME" | tr -c 'A-Za-z0-9._-' '_')"
resolve_stable() { bash "$here/job-isolation.sh" path src "$folder"; }
if ! phase RESOLVE "resolve the job slot's kept folder" resolve_stable; then
  cat "$scratch/err" >&2
  fallback "no kept folder of this job's slot (see the message above)"
fi
cat "$scratch/err" >&2
stable="$(cat "$scratch/out")"

# --- the clone ---------------------------------------------------------------------------------------------------------------------
healthy() { # exit 0 when the kept folder holds a usable clone of this repository
  [ -f "$stable/.git/paddock-kept-clone" ] && gq -C "$stable" rev-parse --git-dir >/dev/null 2>&1 &&
    [ "$(gq -C "$stable" config remote.origin.url 2>/dev/null)" = "$url" ]
}
# foreign_key: prints the first local config key outside the allow-list (what git itself writes for a partial, shallow clone, the
# remote, and the sparse settings this script sets); empty when there is none. A key such as core.autocrlf, core.fsmonitor,
# core.sshCommand, credential.helper or an include changes what a git command does, so the clone that carries one is not reused.
foreign_key() {
  gq -C "$stable" config --local --list 2>/dev/null | cut -d= -f1 | tr 'A-Z' 'a-z' | grep -Ev \
    '^(core\.(repositoryformatversion|filemode|bare|logallrefupdates|ignorecase|precomposeunicode|symlinks|sparsecheckout|sparsecheckoutcone)|extensions\.(partialclone|objectformat)|remote\.origin\.(url|fetch|tagopt|promisor|partialclonefilter)|branch\.[^.=]+\.(remote|merge))$' |
    sed -n 1p || true
}
# sanitize: nothing a job could have planted in .git is left to act: hooks (also never run: core.hooksPath), attributes, excludes.
sanitize() {
  safe_rm "$stable/.git" "$stable/.git/hooks" && mkdir -p "$stable/.git/hooks" && rm -f "$stable/.git/info/attributes" "$stable/.git/info/exclude" &&
    safe_rm "$stable/.git" "$stable/.git/refs/replace"
}
clone_kib() { # the clone's object size in KiB
  gq -C "$stable" count-objects -v 2>/dev/null | awk '/^(size|size-pack): / { k += $2 } END { printf "%d", k }'
}
mode=reused
# A tag run (FRESH=true) never reuses a clone shared with branch jobs: its objects are not trusted, the release is built from a new one.
if [ "${FRESH:-false}" = true ]; then mode=created; fi
if [ "$mode" = reused ] && healthy; then
  kib="$(clone_kib)"
  bad="$(foreign_key)"
  if [ -n "$bad" ]; then
    echo "::warning::kept-clone: the clone at $stable carries the local git config key '$bad', which this script did not write; starting again."
    mode=created
  elif [ "$kib" -gt $((max_mib * 1024)) ]; then
    echo "kept-clone: the clone at $stable is $((kib / 1024)) MiB, larger than $max_mib MiB; starting again."; mode=created
  fi
else
  mode=created
fi

# unlink_caches: a job's .angular/cache is a link (a junction on Windows) to a kept folder outside the clone; git clean must never
# reach the target through it, so each link is removed by itself first (rmdir on a junction removes only the junction).
unlink_caches() {
  local l
  while IFS= read -r l; do
    if [ -L "$l" ]; then rm -f "$l"
    elif [ "$RUNNER_OS" = Windows ] && command -v cmd >/dev/null 2>&1 && command -v cygpath >/dev/null 2>&1; then cmd //c rmdir "$(cygpath -w "$l")" >/dev/null 2>&1 || true
    fi
  done < <(find "$stable" -maxdepth 6 -path '*/.angular/cache' -not -path '*/node_modules/*' -not -path "$stable/.git/*" 2>/dev/null || true)
}
create_clone() { unlink_caches && safe_rm "$(dirname "$stable")" "$stable" && mkdir -p "$(dirname "$stable")" && g clone -q --no-checkout --no-tags --depth=1 --filter=blob:none "$url" "$stable" &&
    echo 1 > "$stable/.git/paddock-kept-clone"; }
if [ "$mode" = created ]; then
  if ! phase CREATE "create the clone" create_clone; then
    cat "$scratch/err" >&2
    fallback "could not create the clone at $stable ($(last_lines))"
  fi
fi

# Only a clone this script made is reused (the marker): an older layout's plain checkout would fetch everything on its first fetch.
# The sparse patterns come first: before them, reset --hard would write the whole tree of the clone's branch (run 7808: 50 to 110 s on
# Windows). A clone just created has nothing to clean.
clean_clone() {
  sanitize
  unlink_caches
  apply_profile "$stable"
  if gq -C "$stable" rev-parse --verify -q HEAD >/dev/null; then g -C "$stable" reset -q --hard HEAD; fi
  g -C "$stable" clean -q -ffdx
}
fetch_commit() {
  g -C "$stable" fetch -q --depth=1 --no-tags --filter=blob:none origin "$sha" &&
    [ "$(g -C "$stable" rev-parse FETCH_HEAD)" = "$sha" ] &&
    fetch_history
}
# The commits (no trees, no blobs) of the job's commit and of the server's main, and main as refs/remotes/origin/main: what the Linux and
# Windows legs' full checkout has and a job reads (git merge-base HEAD origin/main). The depth-1 fetch above cut the commit's history, so
# the history comes after it and unshallows; main is named by its full ref (the depth-1 clone's own origin/main is a creation-time
# snapshot of one commit). A clone that cannot tell its fork point is not held (ER-33).
fetch_history() {
  local unshallow=--no-tags # a harmless repeat: bash 3.2 (macOS) rejects an empty array under set -u
  [ "$(g -C "$stable" rev-parse --is-shallow-repository)" != true ] || unshallow=--unshallow
  g -C "$stable" fetch -q --no-tags --filter=tree:0 "$unshallow" origin "$sha" +refs/heads/main:refs/remotes/origin/main &&
    g -C "$stable" merge-base "$sha" refs/remotes/origin/main >/dev/null ||
    { echo "kept-clone: no merge base of $sha with origin/main" >&2; return 1; }
}
checkout_commit() {
  sanitize &&
    apply_profile "$stable" &&
    g -C "$stable" -c advice.detachedHead=false checkout -q -f --detach "$sha" &&
    g -C "$stable" read-tree -mu HEAD &&
    g -C "$stable" clean -q -ffdx &&
    drop_excluded
}
# git clean leaves untracked files outside the sparse patterns alone (git 2.34+), so a file a job wrote into an excluded folder would
# stay for ever: the excluded paths are removed by name.
drop_excluded() {
  local p d
  for p in ${excludes[@]+"${excludes[@]}"}; do
    while IFS= read -r d; do safe_rm "$stable" "$d"; done < <(compgen -G "$stable/$p" || true)
  done
}
verify_clone() {
  local head p bad
  bad="$(foreign_key)"
  [ -z "$bad" ] || { echo "the local git config key '$bad' is not one this script writes" >&2; return 1; }
  head="$(g -C "$stable" rev-parse HEAD)"
  [ "$head" = "$sha" ] || { echo "HEAD is $head, not the job's commit $sha" >&2; return 1; }
  [ -z "$(g -C "$stable" status --porcelain --untracked-files=all)" ] || { echo "the tree is not clean: $(g -C "$stable" status --porcelain | sed -n 1,3p | tr '\n' ' ')" >&2; return 1; }
  for p in ${excludes[@]+"${excludes[@]}"}; do
    if compgen -G "$stable/$p" >/dev/null; then echo "excluded path $p exists" >&2; return 1; fi
  done
}
# bring_up: clean (a reused clone), fetch, check out, verify; each phase bounded. Exit 0 when the clone is at the commit.
bring_up() {
  if [ "$mode" != created ]; then phase CLEAN "clean" clean_clone || return 1; fi
  phase FETCH "fetch $sha" fetch_commit && phase CHECKOUT "check out" checkout_commit && phase VERIFY "verify" verify_clone
}
if ! bring_up; then
  # Once more on a new clone: a lock or a half-written file of an earlier job is the usual cause.
  echo "::warning::kept-clone: the clone at $stable could not be brought to $sha ($(last_lines)); removing its locks and making it again."
  find "$stable/.git" -maxdepth 3 -name '*.lock' -type f -exec rm -f {} + 2>/dev/null || true
  mode=created
  if ! phase CREATE "create the clone" create_clone; then
    fallback "could not make the clone again at $stable ($(last_lines))"
  fi
  bring_up || fallback "the clone at $stable could not be brought to $sha ($(last_lines))"
fi
files="$(g -C "$stable" ls-files -v | grep -vc '^S' || true)"

# --- hand over -----------------------------------------------------------------------------------------------------------------------
use="$stable"
if [ "$RUNNER_OS" = Windows ] && command -v cygpath >/dev/null 2>&1; then use="$(cygpath -w "$stable")"; fi
echo "PADDOCK_WORKSPACE=$use" >> "$GITHUB_ENV"
# Where the work folder can be replaced (not under act on Windows, which holds it open) a link keeps every path that names it valid.
# Rename, then link, then delete the old folder: a folder held open (or a failed link) leaves the work folder where it was.
link_work_folder() {
  local old="$ws.old-$$"
  cd "$(dirname "$ws")" && mv "$ws" "$old" || return 1
  if ! ln -s "$stable" "$ws"; then mv "$old" "$ws"; return 1; fi
  safe_rm "$(dirname "$ws")" "$old" || echo "kept-clone: could not delete the replaced work folder $old" >&2
}
if [ "$RUNNER_OS" != Windows ]; then
  if ! phase LINK "link $ws to $stable" link_work_folder; then
    echo "::warning::kept-clone: could not link $ws to $stable ($(last_lines)); steps build from PADDOCK_WORKSPACE."
  fi
fi
# ER-27 (C24 on Windows, run 10230: every SVG had CRLF in a clone whose .gitattributes says LF, cause unknown): a checkout whose tracked text
# files have CRLF in the working tree though the index has LF says so, with the git settings that decide line endings. It only reports;
# a job that reads the files meets the difference in its own failure, now with this line beside it.
survey_line_endings() {
  local crlf n first cfg
  crlf="$(g -C "$stable" ls-files --eol 2>/dev/null | grep -E '^i/lf +w/crlf' | grep -vE 'eol=crlf' || true)"
  [ -n "$crlf" ] || return 0
  n="$(printf '%s\n' "$crlf" | wc -l | tr -d ' ')"
  first="$(printf '%s\n' "$crlf" | sed -n '1,3p' | cut -f2- | tr '\n' ',' | sed 's/,$//; s/,/, /g')"
  cfg="$(gq -C "$stable" config --show-origin --get-regexp '^core\.(autocrlf|eol|safecrlf)$' 2>/dev/null | sed -E $'s/^([^\t]*)\t([^ ]+) (.*)$/\\2=\\3 (\\1)/' | tr '\n' ';' | sed 's/;$//' || true)"
  echo "kept-clone: warning: $n tracked file(s) have CRLF in the working tree though the index has LF ($first); git settings: ${cfg:-none}; .gitattributes of the commit decides the rest" >&2
}
survey_line_endings || true
echo "kept-clone: ready: $sha ($mode, profile $profile, $files files) in $((SECONDS - started)) s"
