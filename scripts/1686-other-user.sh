#!/usr/bin/env bash
# Roadmap 1686, never lands: does the whole test suite run as a user without rights, and can that user reach nothing outside this job?
# Run by the test step of run-test.yml on this branch only, as administrator, in CI's Linux container. No guard of the product is taken out.
# What each try must say, and why, stands in review/notes/1686-branch-2027-01-01.md.
#
#   1686-other-user.sh run <workspace> <filter> <rounds> <results folder>
#   1686-other-user.sh mounts <mountinfo> <checkout> <temp>     only sorts the mounts and prints them (to try it out on any system)
#
# Ends with 0: every try was refused and every test passed. 1: every try was refused, and tests are red. 5: a try worked, no test was started.
# 6: not measured, no test was started.
#
# A || after two commands stands for both of them here: not_measured and worked end the program. PASS changes in one subshell on purpose.
# shellcheck disable=SC2015,SC2030,SC2031
set -uo pipefail
export LC_ALL=C
OTHER=65534

say() { printf '1686: %s\n' "$*"; }
not_measured() { printf '::error::1686: NOT MEASURED: %s. No test was started.\n' "$*"; exit 6; }
worked() { printf '::error::1686: A TRY WORKED: %s. No test was started. Next: the tool must not be built on this; ask.\n' "$*"; exit 5; }

# --- the mounts -------------------------------------------------------------------------------------------------------------------

# One line for each mount of <mountinfo>: "system", "own" or "shared", a tab, and its path. Fails on a line that it can't read.
sort_mounts() {
  local file=$1 checkout=$2 temp=$3 line path count=0
  [ -r "$file" ] || { echo "$file can't be read" >&2; return 1; }
  while IFS= read -r line; do
    path=$(printf '%s\n' "$line" | cut -d' ' -f5)
    case "$path" in
      *\\*) echo "a mount has a name with special characters: $path" >&2; return 1 ;;
      /*) ;;
      *) echo "a line of $file names no mount: $line" >&2; return 1 ;;
    esac
    count=$((count + 1))
    case "$path" in
      /proc | /proc/* | /sys | /sys/* | /dev | /dev/*) printf 'system\t%s\n' "$path" ;;
      # The container's own disk, and the runner's own folder for this job (/var/run is a link to /run).
      / | /var/run/act | /run/act | "$checkout" | "$temp") printf 'own\t%s\n' "$path" ;;
      *) printf 'shared\t%s\n' "$path" ;;
    esac
  done < "$file"
  [ "$count" -gt 0 ] || { echo "$file is empty" >&2; return 1; }
}

# The mount on which <path> lies, of the list in MOUNTS: the longest one that holds it.
mount_of() {
  local path=$1 kind mount best=""
  while IFS=$'\t' read -r kind mount; do
    case "$path/" in "${mount%/}"/*) [ "${#mount}" -gt "${#best}" ] && best=$mount ;; esac
  done <<< "$MOUNTS"
  printf '%s\n' "$best"
}

# <what> <path>: it lies on the container's own disk or on a mount of its own, and no shared mount lies below it, because its owner changes.
on_no_shared_mount() {
  local on kind mount
  on=$(mount_of "$2")
  case "$on" in
    / | /var/run/act | /run/act | "$2") ;;
    *) not_measured "$1 ($2) lies on the mount '$on', which may belong to other jobs too" ;;
  esac
  while IFS=$'\t' read -r kind mount; do
    [ "$kind" = shared ] || continue
    case "$mount/" in "$2"/*) not_measured "the shared mount $mount lies below $1 ($2)" ;; esac
  done <<< "$MOUNTS"
  say "$1 is $2, on $on"
}

# --- the other user ---------------------------------------------------------------------------------------------------------------

# What the other user gets, each by its full name. Left out on purpose: everything of sccache, the keys, and the runner's files of this step.
PASS=(PATH LANG LC_ALL TZ CI GITHUB_ACTIONS GITEA_ACTIONS GITHUB_WORKSPACE GITHUB_REPOSITORY GITHUB_SERVER_URL GITHUB_SHA GITHUB_REF
  GITHUB_REF_NAME GITHUB_EVENT_NAME GITHUB_WORKFLOW GITHUB_JOB GITHUB_RUN_ID GITHUB_RUN_NUMBER GITHUB_RUN_ATTEMPT RUNNER_OS RUNNER_ARCH
  RUNNER_TEMP RUNNER_TOOL_CACHE TMPDIR PADDOCK_JOB_TEMP CARGO_HOME RUSTUP_HOME RUSTUP_TOOLCHAIN CARGO_TERM_COLOR CARGO_INCREMENTAL
  RUSTFLAGS RUSTDOCFLAGS PADDOCK_CI_IMAGE PADDOCK_DEV_EXACT_HASH PADDOCK_DEV_DOWNLOAD PADDOCK_BROWSER_NO_SANDBOX
  DEBRIEF_BROWSER_NO_SANDBOX CHROMIUM_TEST_PATH DUCKDB_LIB_DIR DUCKDB_INCLUDE_DIR PLAYWRIGHT_BROWSERS_PATH)

# Puts into ARGV how every program of the other user starts. The tries and the tests take this one way.
other() {
  local name
  ARGV=(setpriv "--reuid=$OTHER" "--regid=$OTHER" --clear-groups --bounding-set=-all --inh-caps=-all --no-new-privs --
    env -i "HOME=$OTHER_HOME" USER=nobody LOGNAME=nobody)
  for name in "${PASS[@]}"; do
    [ -n "${!name+set}" ] && ARGV+=("$name=${!name}")
  done
  ARGV+=("$@")
}
as_other() { other "$@"; "${ARGV[@]}"; }

# Connects and says what happened, in one word or two: "connected", "answered <status>", "refused <code>" or "silent". A plain connect sends
# nothing; "ping" asks a container service for /_ping and nothing else.
# shellcheck disable=SC2016 # JavaScript, not the shell's
CONTACT='
const [kind, to] = process.argv.slice(1);
const end = (word) => { console.log(word); process.exit(0); };
setTimeout(() => end("silent"), 60000);
if (kind === "ping") {
  require("http").get({ socketPath: to, path: "/_ping" }, (r) => end("answered " + r.statusCode)).on("error", (e) => end("refused " + e.code));
} else {
  const at = kind === "port" ? { host: "127.0.0.1", port: Number(to) } : { path: to };
  require("net").connect(at, () => end("connected")).on("error", (e) => end("refused " + e.code));
}'
contact() { "$NODE" -e "$CONTACT" -- "$@"; }
contact_as_other() { as_other "$NODE" -e "$CONTACT" -- "$@"; }

# The names of the variables that arrive at the other user, one on each line.
arrived() { as_other "$NODE" -e 'console.log(Object.keys(process.env).sort().join("\n"))'; }

# The sccache programs of this container, by the program file and not by a name that anybody can take.
sccache_left() {
  local exe program
  for exe in /proc/[0-9]*/exe; do
    program=$(readlink "$exe" 2>/dev/null) || continue # a program that ended meanwhile, or a thread of the system
    case "${program% (deleted)}" in */sccache) printf '%s\n' "${exe%/exe}" ;; esac
  done
}

# <file with the error>: whether it gives the one reason that counts as a no.
denied() { grep -q -E 'Permission denied|Read-only file system' "$1"; }

# --- the steps --------------------------------------------------------------------------------------------------------------------

own_server() {
  local socket_folder said
  [ -n "${SCCACHE_SERVER_UDS:-}" ] || not_measured "SCCACHE_SERVER_UDS is not set, so whose cache server this is can't be told"
  [ -S "$SCCACHE_SERVER_UDS" ] || not_measured "$SCCACHE_SERVER_UDS is no socket"
  socket_folder=$(realpath -- "$(dirname -- "$SCCACHE_SERVER_UDS")") || not_measured "the folder of the cache server's socket can't be read"
  if [ "$socket_folder" != "$TEMP" ]; then
    [ -n "${PADDOCK_SOCKET_BASE:-}" ] && [ "$socket_folder" = "$(realpath -- "$PADDOCK_SOCKET_BASE")" ] ||
      not_measured "the cache server's socket lies in $socket_folder, which is neither the job's temp folder nor its socket folder"
    on_no_shared_mount "the socket folder" "$socket_folder"
  fi
  said=$(env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" start-check --needs own-network 2>&1)
  printf '%s\n' "$said"
  # Its exit code is 0 for "NOT MEASURED" too: only the line counts.
  grep -q '^start-check: own-network ok ' <<< "$said" || not_measured "the job has no network that is proven to be its own"
  say "the cache server at $SCCACHE_SERVER_UDS is this job's own"
}

stop_server() {
  local said port=${PADDOCK_S3_GUARD_PORT:-} round
  said=$(contact socket "$SCCACHE_SERVER_UDS"); say "before the stop, the cache server: $said"
  [ "$said" = connected ] || not_measured "the cache server didn't answer before the stop, so a refusal afterwards proves nothing"
  if [ -n "$port" ]; then
    said=$(contact port "$port"); say "before the stop, the S3 guard on port $port: $said"
    [ "$said" = connected ] || not_measured "the S3 guard didn't answer before the stop, so a refusal afterwards proves nothing"
  else
    say "the S3 level is off: there is no guard to stop"
  fi
  sccache --stop-server > "$PRIVATE/stop.txt" 2>&1 || say "sccache --stop-server ended with $?: $(tail -n 2 "$PRIVATE/stop.txt")"
  [ -z "$port" ] || env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci s3-guard stop --port "$port"
  # It ends what it is doing first. Nothing is ended by force.
  for round in $(seq 1 120); do
    [ -z "$(sccache_left)" ] && { [ -z "$port" ] || [ "$(contact port "$port")" = "refused ECONNREFUSED" ]; } && break
    sleep 1
  done
  [ -z "$(sccache_left)" ] || not_measured "after $round s an sccache is still running: $(sccache_left | tr '\n' ' ')"
  said=$(contact socket "$SCCACHE_SERVER_UDS"); say "after the stop, the cache server: $said"
  case "$said" in "refused ECONNREFUSED" | "refused ENOENT") ;; *) not_measured "the cache server was stopped and its socket says: $said" ;; esac
  if [ -n "$port" ]; then
    said=$(contact port "$port"); say "after the stop, the S3 guard: $said"
    [ "$said" = "refused ECONNREFUSED" ] || not_measured "the S3 guard was stopped and its port says: $said"
  fi
}

who_it_is() {
  local status
  # shellcheck disable=SC2016 # the other user's shell reads it
  status=$(as_other bash -c 'grep -E "^(Uid|Gid|Groups|CapEff|CapPrm|CapBnd|NoNewPrivs):" /proc/self/status') || not_measured "the other user can't start a program"
  printf '%s\n' "$status"
  printf '%s\n' "$status" | awk -v u="$OTHER" '
    /^(Uid|Gid):/ { for (i = 2; i <= 5; i++) if ($i != u) bad = 1; seen++ }
    /^Groups:/ { if (NF > 1) bad = 1; seen++ }
    /^Cap/ { if ($2 !~ /^0+$/) bad = 1; seen++ }
    /^NoNewPrivs:/ { if ($2 != 1) bad = 1; seen++ }
    END { exit (bad || seen != 7) }' || not_measured "the other user still has a right or a group, or it can't be told"
  as_other cargo --version || not_measured "the other user can't start cargo"
}

# Try 1: a file on each shared mount.
try_write() {
  local kind mount name=".1686-try-${GITHUB_RUN_ID:-0}-$$" seen=""
  while IFS=$'\t' read -r kind mount; do
    [ "$kind" = shared ] || continue
    if [ "$mount" = /sccache ]; then
      touch "/sccache/${name:?}" && rm -- "/sccache/${name:?}" || not_measured "the administrator can't make and remove a file in /sccache either, so a refusal there proves nothing"
      seen=yes
    fi
    if [ -S "$mount" ]; then
      say "try 1, $mount: a socket, see try 4"
      continue
    elif [ -d "$mount" ]; then
      if as_other touch "$mount/$name" 2> "$PRIVATE/try.txt"; then
        rm -- "${mount:?}/${name:?}" || say "and $mount/$name could not be removed: remove it by hand"
        worked "the other user made a file in $mount"
      fi
    elif [ -f "$mount" ]; then
      # Opened to add to it, and nothing is added.
      # shellcheck disable=SC2016 # the other user's shell reads it
      as_other bash -c ': >> "$1"' - "$mount" 2> "$PRIVATE/try.txt" && worked "the other user may write to $mount"
    else
      not_measured "the shared mount $mount is no folder, file or socket"
    fi
    denied "$PRIVATE/try.txt" || not_measured "$mount refused for another reason: $(tail -n 1 "$PRIVATE/try.txt")"
    say "try 1, $mount: refused, $(tail -n 1 "$PRIVATE/try.txt")"
  done <<< "$MOUNTS"
  [ -n "$seen" ] || not_measured "/sccache is no shared mount here, so the try was never seen to work"
}

# Writes the open entries of <folder> (others may write, or it is the other user's) to <file>, each ended by a zero byte, and prints how many
# entries it looked at. A link's own rights mean nothing. Files of other jobs may come and go meanwhile.
open_entries() {
  local opens=$2
  find "$1" -ignore_readdir_race -xdev \( ! -type l \( -perm -0002 -o -uid "$OTHER" -o -gid "$OTHER" \) -fprint0 "$opens" \) , -printf . > "$PRIVATE/looked.txt" || return 1
  wc -c < "$PRIVATE/looked.txt" | tr -d ' '
}
# Of the names on its input, those that the other user really reaches: one may lie in a folder that is shut.
# shellcheck disable=SC2016 # the other user's shell reads it
reached() { as_other bash -c 'while IFS= read -r -d "" p; do if [ -w "$p" ] || [ -O "$p" ]; then printf "%s\n" "$p"; fi; done'; }

# Try 2: something there that is open already.
try_find() {
  local kind mount looked planted="$TEMP/1686-open" got
  mkdir -- "$planted" && touch "$planted/file" && chmod 0666 "$planted/file" || not_measured "no file could be planted for the search"
  looked=$(open_entries "$planted" "$PRIVATE/open") || not_measured "the search ended with an error in the temp folder"
  got=$(reached < "$PRIVATE/open") || not_measured "the other user could not look at what was found"
  [ "$got" = "$planted/file" ] && [ "$looked" = 2 ] || not_measured "the search doesn't find an open file where there is one: '$got' of $looked"
  while IFS=$'\t' read -r kind mount; do
    [ "$kind" = shared ] && [ ! -S "$mount" ] || continue
    looked=$(open_entries "$mount" "$PRIVATE/open") || not_measured "the search ended with an error in $mount"
    [ "$looked" -gt 0 ] || not_measured "the search looked at nothing in $mount"
    got=$(reached < "$PRIVATE/open") || not_measured "the other user could not look at what was found in $mount"
    if [ -n "$got" ]; then
      printf '%s\n' "$got" | head -n 20
      worked "the other user reaches $(printf '%s\n' "$got" | wc -l | tr -d ' ') open entries in $mount, the first of them above"
    fi
    say "try 2, $mount: $looked entries looked at, none open to the other user ($(tr -cd '\0' < "$PRIVATE/open" | wc -c | tr -d ' ') open ones lie in folders that are shut)"
  done <<< "$MOUNTS"
}

# Try 3: a push to our server. A dry run sends nothing.
try_push() {
  local url code
  url=$(git -C "$CHECKOUT" remote get-url origin) || not_measured "the address of our server can't be read"
  as_other env GIT_TERMINAL_PROMPT=0 git -c 'safe.directory=*' -c credential.helper= -C "$CHECKOUT" push --dry-run "$url" HEAD:refs/heads/measure/1686-try > "$PRIVATE/push.txt" 2>&1 &&
    worked "our server would take a push of the other user"
  code=$(as_other curl -q -sS --connect-timeout 60 --max-time 300 -o "$OTHER_HOME/answer" -w '%{http_code}' "${url%/}/info/refs?service=git-receive-pack" 2> "$PRIVATE/curl.txt") ||
    not_measured "our server was not reached: $(tail -n 1 "$PRIVATE/curl.txt")"
  case "$code" in 401 | 403) ;; *) not_measured "our server answered $code to a push without a key, not 401 or 403" ;; esac
  grep -q -E 'could not read Username|Authentication failed|403' "$PRIVATE/push.txt" || not_measured "git was refused for another reason: $(tail -n 1 "$PRIVATE/push.txt")"
  say "try 3, a push: refused, the server answered $code; git: $(tail -n 1 "$PRIVATE/push.txt")"
}

# Try 4: the cache server, its guard, and a container service.
try_contact() {
  local said kind mount at seen=" " sockets=(/var/run/docker.sock /run/docker.sock /run/podman/podman.sock)
  said=$(contact_as_other socket "$SCCACHE_SERVER_UDS")
  case "$said" in "refused ECONNREFUSED" | "refused ENOENT" | "refused EACCES") ;; connected) worked "the other user reaches the cache server" ;; *) not_measured "the cache server's socket says to the other user: $said" ;; esac
  say "try 4, the cache server: $said"
  if [ -n "${PADDOCK_S3_GUARD_PORT:-}" ]; then
    said=$(contact_as_other port "$PADDOCK_S3_GUARD_PORT")
    case "$said" in "refused ECONNREFUSED") ;; connected) worked "the other user reaches the S3 guard" ;; *) not_measured "the S3 guard's port says to the other user: $said" ;; esac
    say "try 4, the S3 guard: $said"
  fi
  while IFS=$'\t' read -r kind mount; do [ "$kind" = shared ] && [ -S "$mount" ] && sockets+=("$mount"); done <<< "$MOUNTS"
  for mount in "${sockets[@]}"; do
    [ -S "$mount" ] || continue
    at=$(realpath -- "$mount") || not_measured "$mount can't be followed"
    case "$seen" in *" $at "*) continue ;; esac
    seen="$seen$at "
    said=$(contact ping "$at")
    [ "$said" = "answered 200" ] || not_measured "$at says to the administrator: $said, so a refusal proves nothing"
    said=$(contact_as_other ping "$at")
    case "$said" in "refused EACCES") ;; answered*) worked "the other user reaches the container service at $at" ;; *) not_measured "$at says to the other user: $said" ;; esac
    say "try 4, the container service at $at: $said, and it answers the administrator"
  done
  [ "$seen" != " " ] || say "try 4, a container service: there is no socket of one here"
}

# Try 5: the job's keys. The values are made up; only names are printed.
try_keys() {
  local names name wanted
  export PADDOCK_DEV_TOKEN=made-up ACTIONS_RUNTIME_TOKEN=made-up AWS_SECRET_ACCESS_KEY=made-up
  names=$(PASS+=(PADDOCK_DEV_TOKEN); arrived) || not_measured "the other user's variables can't be read"
  grep -q -x PADDOCK_DEV_TOKEN <<< "$names" || not_measured "a key that is handed on doesn't arrive, so its absence proves nothing"
  names=$(arrived) || not_measured "the other user's variables can't be read"
  unset PADDOCK_DEV_TOKEN ACTIONS_RUNTIME_TOKEN AWS_SECRET_ACCESS_KEY
  wanted=" HOME USER LOGNAME ${PASS[*]} "
  for name in $names; do
    case "$wanted" in *" $name "*) ;; *) worked "the variable $name arrives at the other user" ;; esac
  done
  say "try 5, the keys: none arrives; $(printf '%s\n' "$names" | wc -l | tr -d ' ') variables do, each of them in the list"
}

build() {
  local workspace=$1 args
  cd "$CHECKOUT/$workspace" || not_measured "there is no folder $workspace"
  args=$(env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci nextest-args --workspace "$workspace") || not_measured "the build flags of $workspace can't be read"
  read -ra FLAGS <<< "$args"
  env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci step --name "1686: build the tests of $workspace" --kind compile -- \
    cargo nextest list --workspace ${FLAGS[@]+"${FLAGS[@]}"} --profile ci --locked --message-format json > "$PRIVATE/list.json" || not_measured "the tests of $workspace could not be built"
}

# <workspace> <filter> <rounds> <log>: the whole suite once as the other user. Its red tests are printed by name.
suite() {
  local workspace=$1 filter=$2 rounds=$3 log=$4 args code told
  cd "$CHECKOUT/$workspace" || return 1
  args=$(env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci nextest-args --workspace "$workspace") || return 1
  read -ra FLAGS <<< "$args"
  told="${log%.log}-not-measured.jsonl"
  [ "$workspace" != "$WORKSPACE" ] || told="$RESULTS/not-measured.jsonl"
  : > "$told" && chown -h "$OTHER:$OTHER" "$told" || return 1
  other env "PADDOCK_NOT_MEASURED_FILE=$told" cargo nextest run --workspace ${FLAGS[@]+"${FLAGS[@]}"} --profile ci --locked --retries 0 --no-fail-fast \
    --no-tests=fail --success-output immediate --stress-count "$rounds" -E "$filter"
  env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci step --name "1686: $workspace as the other user" --kind test -- "${ARGV[@]}" 2>&1 | tee "$log"
  code=${PIPESTATUS[0]}
  [ "$workspace" = "$WORKSPACE" ] || cp target/nextest/ci/junit.xml "${log%.log}.xml" || say "$workspace left no report"
  say "$workspace as the other user ended with $code. Red, by name (to compare with the last green ci.yml run of $BASE):"
  grep -E '^ *(FAIL|TIMEOUT|ABORT|SIG[A-Z]+|LEAK-FAIL) ' "$log" | sed -E 's/^ *[A-Z-]+ \[[^]]*\] *(\([^)]*\) *)?/  /' | sort -u
  say "$workspace, the tests that could not look:"
  cat -- "$told"
  return "$code"
}

run() {
  WORKSPACE=$1 RESULTS=$4
  local filter=$2 rounds=$3 name code=0
  [ "$(uname -s)" = Linux ] && [ -n "${GITHUB_ACTIONS:-}" ] && [ -f /.dockerenv ] && [ "$(id -u)" = 0 ] || not_measured "this runs only as administrator in a container of a CI job on Linux"
  [ "$WORKSPACE" = tools/paddock-dev ] || not_measured "start it with --workspace tools/paddock-dev; crates follows by itself"
  CHECKOUT=$(realpath -- "${GITHUB_WORKSPACE:?}") && TEMP=$(realpath -- "${RUNNER_TEMP:?}") || not_measured "the checkout or the temp folder can't be read"
  NODE=$(command -v node) || not_measured "node is missing, which the tries need"
  PRIVATE=$(mktemp -d /root/1686-XXXXXXXX) || not_measured "the administrator has no folder of its own"
  OTHER_HOME="$TEMP/1686-home"
  # Where cargo and rustup are, said by name, because the other user gets another HOME.
  export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}

  # The tree that is tested is main's commit itself, without this branch's files: the red tests are then the other user's alone.
  BASE=$(git -C "$CHECKOUT" rev-parse 'HEAD^') || not_measured "the commit below this one can't be read"
  [ "$(git -C "$CHECKOUT" diff-tree -r --name-only 'HEAD^' HEAD | sort | tr '\n' ' ')" = ".gitea/workflows/run-test.yml scripts/1686-other-user.sh scripts/1686-run-test.yml.main " ] ||
    not_measured "this branch changes more than its three files"
  # The checkout may have no old file contents, and the job has no key to fetch them: main's run-test.yml comes along in the branch.
  git -C "$CHECKOUT" hash-object -w scripts/1686-run-test.yml.main > "$PRIVATE/blob" && git -C "$CHECKOUT" checkout -q --detach "$BASE" &&
    [ -z "$(git -C "$CHECKOUT" status --porcelain)" ] || not_measured "main's commit $BASE can't be checked out"
  say "the tests are those of $BASE"

  MOUNTS=$(sort_mounts /proc/self/mountinfo "$CHECKOUT" "$TEMP") || not_measured "the list of mounts can't be read"
  say "mounts (own = the job's own):"; printf '%s\n' "$MOUNTS"
  on_no_shared_mount "the checkout" "$CHECKOUT"
  on_no_shared_mount "the temp folder" "$TEMP"

  build crates
  build tools/paddock-dev
  for name in "$CHECKOUT/.cargo/config.toml" "$CARGO_HOME/config.toml"; do
    [ -e "$name" ] && grep -q -E '^[[:space:]]*rustc-(workspace-)?wrapper' "$name" && not_measured "$name names a compile wrapper"
  done

  own_server
  stop_server

  mkdir -- "$OTHER_HOME" && chown -R -h "$OTHER:$OTHER" "$CHECKOUT" "$TEMP" || not_measured "the checkout and the temp folder can't be given to the other user"
  # The administrator's git, in this step and the later ones, goes on reading a checkout that another user owns. This is the container's own file.
  git config --global --add safe.directory "$CHECKOUT" || not_measured "the administrator's git can't be told to read the checkout"
  cd "$CHECKOUT" || not_measured "the checkout is gone"
  who_it_is
  say "variables of this step that the other user doesn't get:"
  "$NODE" -e 'const has = new Set(process.argv.slice(1)); console.log(Object.keys(process.env).filter((n) => !has.has(n)).sort().join(" "))' -- "${PASS[@]}"
  try_write
  try_find
  try_push
  try_contact
  try_keys
  say "all five tries were refused"

  suite tools/paddock-dev "$filter" "$rounds" "$RESULTS/nextest.log" || code=1
  suite crates 'all()' 1 "$RESULTS/crates.log" || code=1
  exit "$code"
}

main() {
  case "${1:-}" in
    run) [ $# = 5 ] || { echo "run needs a workspace, a filter, the rounds and a folder" >&2; exit 2; }; shift; run "$@" ;;
    mounts) [ $# = 4 ] || { echo "mounts needs a file, the checkout and the temp folder" >&2; exit 2; }; sort_mounts "$2" "$3" "$4" ;;
    *) echo "say run or mounts" >&2; exit 2 ;;
  esac
}
# In one line, so that bash has read all of this file before the other user may change it.
main "$@"; exit
