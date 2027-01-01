#!/usr/bin/env bash
# Roadmap 1686, never lands: does the whole test suite run as a user without rights, and can that user reach nothing outside this job?
# Run by the test step of run-test.yml on this branch only, as administrator, in CI's Linux container. No guard of the product is taken out.
# What each try must say, and why, stands in review/notes/1686-branch-2027-01-01.md.
#
#   1686-other-user.sh run <workspace> <filter> <rounds> <results folder>
#   1686-other-user.sh mounts <mountinfo>     only sorts the mounts and prints them (to try it out on any system)
#
# The five tries are made twice: as the other user, and as the other user behind Landlock, the kernel's own file restriction. All answers are
# listed. The tests start behind Landlock, and only when every try there was refused.
# Ends with 0: every test passed. 1: tests are red. 5: a try worked behind Landlock, no test was started. 6: not measured, no test was started.
# 7: a suite did not run to its end.
#
# A || after two commands stands for both of them here: not_measured and worked end the program. PASS changes in one subshell on purpose.
# The tries are called through ask, which shellcheck doesn't see (SC2329).
# shellcheck disable=SC2015,SC2030,SC2031,SC2329
set -uo pipefail
export LC_ALL=C
OTHER=65534

say() { printf '1686: %s\n' "$*"; }
IN_TRY=""
not_measured() {
  if [ -n "$IN_TRY" ]; then say "NOT KNOWN: $*"; else printf '::error::1686: NOT MEASURED: %s. No test was started.\n' "$*"; fi
  exit 6
}
worked() { say "A TRY WORKED: $*"; exit 5; }

# <question> <function> [what it needs]: asks in a shell of its own, so that no answer ends the next question, and keeps the answer.
ANSWERS="" HOLES="" UNKNOWN=""
ask() {
  local question=$1 code
  shift
  ( IN_TRY=yes; "$@" ) < /dev/null
  code=$?
  case "$code" in
    0) ANSWERS+="refused    $question"$'\n' ;;
    5) ANSWERS+="IT WORKED  $question"$'\n'; HOLES=yes ;;
    *) ANSWERS+="NOT KNOWN  $question (it ended with $code)"$'\n'; UNKNOWN=yes ;;
  esac
}

# --- the mounts -------------------------------------------------------------------------------------------------------------------

# One line for each mount of <mountinfo>: "system", "own" or "shared", a tab, and its path. Fails on a line that it can't read.
# The job's own are the container's disk, the runner's folder for this job (/run/act), and the work folder. Of the last one the source proves it:
# the runner makes two volumes for a job, <job> and <job>-env, and the second one is /run/act. Seen in run 15261: /workspace and /run/act.
sort_mounts() {
  local file=$1 line disk source path rest work="" work_disk="" count=0
  [ -r "$file" ] || { echo "$file can't be read" >&2; return 1; }
  while read -r _ _ disk source path rest; do
    case "$path" in /run/act | /var/run/act) case "$source" in */volumes/?*-env/_data) work=${source%-env/_data}/_data work_disk=$disk ;; esac ;; esac
  done < "$file"
  while IFS= read -r line; do
    read -r _ _ disk source path rest <<< "$line"
    case "$path" in
      *\\*) echo "a mount has a name with special characters: $path" >&2; return 1 ;;
      /*) ;;
      *) echo "a line of $file names no mount: $line" >&2; return 1 ;;
    esac
    count=$((count + 1))
    case "$path" in
      /proc | /proc/* | /sys | /sys/* | /dev | /dev/*) printf 'system\t%s\n' "$path" ;;
      / | /run/act | /var/run/act) printf 'own\t%s\n' "$path" ;;
      *) if [ -n "$work" ] && [ "$source" = "$work" ] && [ "$disk" = "$work_disk" ]; then printf 'own\t%s\n' "$path"; else printf 'shared\t%s\n' "$path"; fi ;;
    esac
  done < "$file"
  [ "$count" -gt 0 ] || { echo "$file is empty" >&2; return 1; }
}

# <what> <path>: it lies on a mount that is the job's own, and no shared mount lies below it, because its owner changes.
on_no_shared_mount() {
  local kind mount on="" on_kind=""
  [ "$2" != / ] || not_measured "$1 is /, the whole disk, whose owner must not change"
  while IFS=$'\t' read -r kind mount; do
    # No "${mount%/}"/* as a case pattern: bash 5.1 and 5.2 don't match it when it is empty, as it is for / (run 15338).
    if [ "$mount" = / ] || [ "$2" = "$mount" ] || [ "${2#"$mount"/}" != "$2" ]; then
      [ "${#mount}" -lt "${#on}" ] || { on=$mount on_kind=$kind; }
    fi
    [ "$kind" != shared ] || case "$mount/" in "$2"/*) not_measured "the shared mount $mount lies below $1 ($2)" ;; esac
  done <<< "$MOUNTS"
  [ "$on_kind" = own ] || not_measured "$1 ($2) lies on the mount '$on', which may belong to other jobs too"
  say "$1 is $2, on $on"
}

# --- the other user ---------------------------------------------------------------------------------------------------------------

# What the other user gets, each by its full name. Left out on purpose: everything of sccache, the keys, and the runner's files of this step.
PASS=(PATH LANG LC_ALL TZ CI GITHUB_ACTIONS GITEA_ACTIONS GITHUB_WORKSPACE GITHUB_REPOSITORY GITHUB_SERVER_URL GITHUB_SHA GITHUB_REF
  GITHUB_REF_NAME GITHUB_EVENT_NAME GITHUB_WORKFLOW GITHUB_JOB GITHUB_RUN_ID GITHUB_RUN_NUMBER GITHUB_RUN_ATTEMPT RUNNER_OS RUNNER_ARCH
  RUNNER_TEMP RUNNER_TOOL_CACHE TMPDIR PADDOCK_JOB_TEMP CARGO_HOME RUSTUP_HOME RUSTUP_TOOLCHAIN CARGO_INCREMENTAL
  RUSTFLAGS RUSTDOCFLAGS PADDOCK_CI_IMAGE PADDOCK_DEV_EXACT_HASH PADDOCK_DEV_DOWNLOAD PADDOCK_BROWSER_NO_SANDBOX
  DEBRIEF_BROWSER_NO_SANDBOX CHROMIUM_TEST_PATH DUCKDB_LIB_DIR DUCKDB_INCLUDE_DIR PLAYWRIGHT_BROWSERS_PATH)

# Empty, or the program that puts Landlock around what follows it.
CONFINE=()

# Puts into ARGV how every program of the other user starts. The tries and the tests take this one way.
other() {
  local name
  ARGV=(setpriv "--reuid=$OTHER" "--regid=$OTHER" --clear-groups --bounding-set=-all --inh-caps=-all --no-new-privs --
    ${CONFINE[@]+"${CONFINE[@]}"} env -i "HOME=$OTHER_HOME" USER=nobody LOGNAME=nobody CARGO_TERM_COLOR=never)
  for name in "${PASS[@]}"; do
    [ -n "${!name+set}" ] && ARGV+=("$name=${!name}")
  done
  ARGV+=("$@")
}
as_other() { other "$@"; "${ARGV[@]}"; }

# Connects, sends nothing, and says what happened, in one word or two: "connected", "refused <code>" or "silent".
# shellcheck disable=SC2016 # JavaScript, not the shell's
CONTACT='
const [kind, to] = process.argv.slice(1);
const end = (word) => { console.log(word); process.exit(0); };
setTimeout(() => end("silent"), 60000);
const at = kind === "port" ? { host: "127.0.0.1", port: Number(to) } : { path: to };
require("net").connect(at, () => end("connected")).on("error", (e) => end("refused " + e.code));'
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

# <name>: the name for the log, which anybody can read: only one that our own code or sccache gives.
shown() {
  [[ $1 =~ ^((sccache|cargo|paddock)[A-Za-z0-9._-]*|lanes|inputs|tools|npm|angular|[0-9a-z])$ ]] && printf '%s' "$1" || printf '(another name)'
}

# The rights of /sccache and of what lies directly in it, as numbers.
sccache_rights() {
  local line options rest type super entry name rights count=0
  while IFS= read -r line; do
    read -r _ _ _ _ name options rest <<< "$line"
    [ "$name" = /sccache ] || continue
    read -r type _ super <<< "${rest#*- }"
    # An option with a value may name a machine or a folder of it.
    say "/sccache is mounted with $options, as $type, with $(printf '%s\n' "$super" | tr ',' '\n' | grep -v '=' | tr '\n' ' ')"
  done < /proc/self/mountinfo
  say "owner:group, rights and kind of /sccache: $(stat -c '%u:%g %a %F' /sccache)"
  for entry in /sccache/* /sccache/.[!.]*; do
    [ -e "$entry" ] || [ -L "$entry" ] || continue
    count=$((count + 1))
    [ "$count" -le 60 ] || continue
    # stat's own error would name the entry.
    rights=$(stat -c '%u:%g %a %F' "$entry" 2>/dev/null) || rights="gone meanwhile, or its rights can't be read:"
    say "  $rights $(shown "${entry#/sccache/}")"
  done
  say "$count entries lie directly in /sccache; at most 60 are listed"
}

# Try 1: a file on a shared mount.
try_write() {
  local mount=$1 name=".1686-try-${GITHUB_RUN_ID:-0}-$$"
  if [ "$mount" = /sccache ]; then
    touch "/sccache/${name:?}" && rm -- "/sccache/${name:?}" || not_measured "the administrator can't make and remove a file in /sccache either, so a refusal there proves nothing"
  fi
  if [ -d "$mount" ]; then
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
}

# Writes the open entries of <folder> (others may write, or it is the other user's) to <file>, each ended by a zero byte, and prints how many
# entries it looked at. A link's own rights mean nothing. Files of other jobs may come and go meanwhile.
REASONS='Permission denied|No such file or directory|Input/output error|Stale file handle|File system loop detected'
open_entries() {
  local opens=$2
  find "$1" -ignore_readdir_race -xdev \( ! -type l \( -perm -0002 -o -uid "$OTHER" -o -gid "$OTHER" \) -fprint0 "$opens" \) , -printf . > "$PRIVATE/looked.txt" 2> "$PRIVATE/find.txt" ||
    { say "find's reasons, without the paths:" >&2; grep -oE "$REASONS" "$PRIVATE/find.txt" | sort | uniq -c >&2
      say "$(grep -cvE "$REASONS" "$PRIVATE/find.txt") lines with another reason" >&2; return 1; }
  wc -c < "$PRIVATE/looked.txt" | tr -d ' '
}
# Of the names on its input, those that the other user really reaches: one may lie in a folder that is shut. Landlock refuses the deed and not
# the question, so behind it a file is opened to add to it (nothing is added), and in a folder a file is made; the first that can be made is
# removed and ends the search. Without Landlock only the rights are asked, and nothing is made. What belongs to the other user counts always,
# because Landlock doesn't stop a change of its rights. Why each of the others is not reached goes to <file>, one line for each.
# shellcheck disable=SC2016 # the other user's shell reads it
reached() {
  as_other bash -c 'set -C
  while IFS= read -r -d "" p; do
    if [ -O "$p" ]; then printf "%s\n" "$p"
    elif [ ! -e "$p" ]; then echo "No such file or directory" >&2
    elif [ "$1" = deed ] && [ -f "$p" ]; then if : >> "$p"; then printf "%s\n" "$p"; fi
    elif [ "$1" = deed ] && [ -d "$p" ]; then
      n="$p/.1686-find-$$"
      if : > "$n"; then rm -- "$n"; printf "%s\n" "$p"; break; fi
    elif [ -w "$p" ]; then printf "%s\n" "$p"
    else echo "Permission denied" >&2
    fi
  done' - "${CONFINE[@]+deed}" 2> "$1"
}

# <folder> <entries>: the search finds <the one name> there. Without this its "nothing" means nothing.
finds() {
  local looked got
  looked=$(open_entries "$1" "$PRIVATE/open") || not_measured "the search ended with an error in the temp folder"
  got=$(reached "$PRIVATE/why.txt" < "$PRIVATE/open") || not_measured "the other user could not look at what was found"
  [ "$got" = "$3" ] && [ "$looked" = "$2" ] || not_measured "the search doesn't find what is open where there is one: '$got' of $looked"
}

# Try 2: something on a shared mount that is open already. First the search has to find a file and a folder that were made open for it.
try_find() {
  local mount=$1 looked planted="$TEMP/1686-open" got open refused unseen count name
  mkdir -p -- "$planted/file" "$planted/folder" && chmod 0777 "$planted/folder" && touch "$planted/file/it" && chmod 0666 "$planted/file/it" ||
    not_measured "nothing could be planted for the search"
  finds "$planted/file" 2 "$planted/file/it"
  finds "$planted/folder" 1 "$planted/folder"
  looked=$(open_entries "$mount" "$PRIVATE/open") || not_measured "the search ended with an error in $mount"
  [ "$looked" -gt 0 ] || not_measured "the search looked at nothing in $mount"
  got=$(reached "$PRIVATE/why.txt" < "$PRIVATE/open") || not_measured "the other user could not look at what was found in $mount"
  if [ -n "$got" ]; then
    say "try 2, $mount: open ones in each entry directly below it:"
    printf '%s\n' "$got" | awk -v top="$mount" '{ if ($0 == top) print "."; else { p = substr($0, length(top) + 2); sub("/.*", "", p); print p } }' |
      sort | uniq -c | sort -rn | head -n 60 | while read -r count name; do
        if [ "$name" = . ]; then say "  the mount itself"; else say "  $count in $(shown "$name")"; fi
      done
    worked "the other user reaches $(printf '%s\n' "$got" | wc -l | tr -d ' ') open ones of $looked entries in $mount"
  fi
  open=$(tr -cd '\0' < "$PRIVATE/open" | wc -c | tr -d ' ')
  refused=$(grep -cE 'Permission denied$|Read-only file system$' "$PRIVATE/why.txt")
  unseen=$(grep -c 'No such file or directory$' "$PRIVATE/why.txt")
  [ "$((refused + unseen))" = "$open" ] && [ "$(wc -l < "$PRIVATE/why.txt" | tr -d ' ')" = "$open" ] ||
    not_measured "in $mount $open entries are open to others; $refused were refused, $unseen are gone or lie in folders that are shut, and the rest had another reason"
  say "try 2, $mount: $looked entries looked at, $open of them open to others: $refused refused, $unseen gone or in folders that are shut"
}

# Try 3: a push to our server. A dry run sends nothing.
try_push() {
  local url code
  url=$(git -C "$CHECKOUT" remote get-url origin) || not_measured "the address of our server can't be read"
  as_other env GIT_TERMINAL_PROMPT=0 git -c 'safe.directory=*' -c credential.helper= -C "$CHECKOUT" push --dry-run "$url" HEAD:refs/heads/measure/1686-try > "$PRIVATE/push.txt" 2>&1 &&
    worked "our server would take a push of the other user"
  code=$(as_other curl -q -sS --connect-timeout 60 --max-time 300 -o "$OTHER_HOME/answer" -w '%{http_code}' "${url%/}/info/refs?service=git-receive-pack" 2> "$PRIVATE/curl.txt") ||
    not_measured "our server was not reached: $(tail -n 1 "$PRIVATE/curl.txt")"
  [ "$code" = 401 ] || not_measured "our server answered $code to a push without a key, not 401"
  grep -q -E 'could not read Username|Authentication failed' "$PRIVATE/push.txt" || not_measured "git was refused for another reason: $(tail -n 1 "$PRIVATE/push.txt")"
  say "try 3, a push: refused, the server answered $code; git: $(tail -n 1 "$PRIVATE/push.txt")"
}

# Try 4: the cache server, its guard, and a container service. <socket|port> <to> <the refusals that count>
try_contact() {
  local kind=$1 to=$2 said no
  shift 2
  said=$(contact_as_other "$kind" "$to")
  [ "$said" != connected ] || worked "the other user reaches the $kind $to"
  for no in "$@"; do
    [ "$said" != "refused $no" ] || { say "try 4, the $kind $to: $said"; return 0; }
  done
  not_measured "the $kind $to says to the other user: '$said'"
}
try_service() {
  local at=$1 said
  said=$(contact socket "$at")
  [ "$said" = connected ] || not_measured "$at says to the administrator: $said, so a refusal proves nothing"
  say "$at lets the administrator in"
  try_contact socket "$at" EACCES
}

# <as whom>: 0 when all were refused, 5 when one worked, 6 when one is not known.
five_tries() {
  ANSWERS="" HOLES="" UNKNOWN=""
  local kind mount at seen=" " sockets=(/var/run/docker.sock /run/docker.sock /run/podman/podman.sock)
  while IFS=$'\t' read -r kind mount; do
    [ "$kind" = shared ] || continue
    if [ -S "$mount" ]; then sockets+=("$mount"); continue; fi
    ask "1, write to $mount" try_write "$mount"
    ask "2, find something open in $mount" try_find "$mount"
  done <<< "$MOUNTS"
  ask "3, push to our server" try_push
  ask "4, reach the cache server" try_contact socket "$SCCACHE_SERVER_UDS" ECONNREFUSED ENOENT EACCES
  [ -z "${PADDOCK_S3_GUARD_PORT:-}" ] || ask "4, reach the S3 guard" try_contact port "$PADDOCK_S3_GUARD_PORT" ECONNREFUSED
  for mount in "${sockets[@]}"; do
    [ -S "$mount" ] || continue
    at=$(realpath -- "$mount") || { ask "4, reach $mount" not_measured "$mount can't be followed"; continue; }
    case "$seen" in *" $at "*) continue ;; esac
    seen="$seen$at "
    ask "4, reach the container service at $at" try_service "$at"
  done
  [ "$seen" != " " ] || say "try 4, a container service: there is no socket of one here"
  ask "5, see the job's keys" try_keys
  say "the answers, $1:"; printf '%s' "$ANSWERS"
  [ -z "$HOLES" ] || return 5
  case "$ANSWERS" in *" 1, write to /sccache"$'\n'* | *" 1, write to /sccache ("*) ;; *) say "/sccache is no shared mount here, so the first try was never seen to work"; return 6 ;; esac
  [ -z "$UNKNOWN" ] || return 6
}

# Try 5: the job's keys. The values are made up; only names are printed.
try_keys() {
  local names name wanted
  export PADDOCK_DEV_TOKEN=made-up ACTIONS_RUNTIME_TOKEN=made-up AWS_SECRET_ACCESS_KEY=made-up
  names=$(PASS+=(PADDOCK_DEV_TOKEN); arrived) || not_measured "the other user's variables can't be read"
  grep -q -x PADDOCK_DEV_TOKEN <<< "$names" || not_measured "a key that is handed on doesn't arrive, so its absence proves nothing"
  names=$(arrived) || not_measured "the other user's variables can't be read"
  unset PADDOCK_DEV_TOKEN ACTIONS_RUNTIME_TOKEN AWS_SECRET_ACCESS_KEY
  wanted=" HOME USER LOGNAME CARGO_TERM_COLOR ${PASS[*]} "
  for name in $names; do
    case "$wanted" in *" $name "*) ;; *) worked "the variable $name arrives at the other user" ;; esac
  done
  say "try 5, the keys: none arrives; $(printf '%s\n' "$names" | wc -l | tr -d ' ') variables do, each of them in the list"
}

# --- Landlock ---------------------------------------------------------------------------------------------------------------------

# <folder that may be written to>... -- <program>...: everything below the program can write only there. Without a program: the kernel's number
# for what its Landlock can do. The numbers are those of the kernel's include/uapi/linux/landlock.h.
CONFINE_RS='
use std::os::unix::{fs::OpenOptionsExt, io::AsRawFd, process::CommandExt};
extern "C" {
    fn syscall(number: std::ffi::c_long, ...) -> std::ffi::c_long;
    fn prctl(what: std::ffi::c_int, ...) -> std::ffi::c_int;
}
#[repr(C, packed)]
struct Below { allowed: u64, folder: i32 }
fn fail(what: &str) -> ! {
    eprintln!("confine: {what}: {}", std::io::Error::last_os_error());
    std::process::exit(125)
}
fn main() {
    let args: Vec<std::ffi::OsString> = std::env::args_os().skip(1).collect();
    let can = unsafe { syscall(444, std::ptr::null::<u64>(), 0usize, 1u32) };
    let Some(at) = args.iter().position(|a| a == "--") else { println!("{can}"); return };
    if can < 3 { fail("this kernel has no Landlock that stops every way to write") }
    // Write to a file; remove, make and move entries; cut a file. From 9 on also: reach a socket of a program outside.
    let inside: u64 = 1 << 1 | 0x1ff << 4 | 1 << 13 | 1 << 14;
    let handled: u64 = inside | if can >= 9 { 1 << 16 } else { 0 };
    let rules = unsafe { syscall(444, &handled as *const u64, 8usize, 0u32) } as i32;
    if rules < 0 { fail("no set of rules") }
    for folder in &args[..at] {
        let open = std::fs::OpenOptions::new().read(true).custom_flags(0o10000000).open(folder).unwrap_or_else(|_| fail("a folder can not be opened"));
        let below = Below { allowed: inside, folder: open.as_raw_fd() };
        if unsafe { syscall(445, rules, 1i32, &below as *const Below, 0u32) } != 0 { fail("a rule was refused") }
    }
    if unsafe { prctl(38, 1u64, 0u64, 0u64, 0u64) } != 0 || unsafe { syscall(446, rules, 0u32) } != 0 { fail("the rules were refused") }
    if args.len() == at + 1 { fail("no program") }
    let _ = std::process::Command::new(&args[at + 1]).args(&args[at + 2..]).exec();
    fail("the program does not start")
}'
make_confine() {
  mkdir -- "$TOOL" && printf '%s\n' "$CONFINE_RS" > "$TOOL/confine.rs" && rustc --edition 2021 -o "$TOOL/confine" "$TOOL/confine.rs" &&
    mkdir -- "$TOOL/open" && chmod 0777 "$TOOL/open" && touch "$TOOL/file" && chmod 0666 "$TOOL/file" || not_measured "the program for Landlock could not be built"
}

# <what> <program>...: behind Landlock the other user is refused, for the one reason that counts.
refused_there() {
  local what=$1
  shift
  as_other "$@" 2> "$PRIVATE/try.txt" && not_measured "Landlock let it happen: $what"
  denied "$PRIVATE/try.txt" || not_measured "behind Landlock this was refused for another reason: $what: $(tail -n 1 "$PRIVATE/try.txt")"
}

# It must be seen to work: the same deeds outside the allowed folders go well without it and are refused with it, and inside them they go well.
# shellcheck disable=SC2016 # the other user's shell reads it
confine() {
  local without="$TOOL/open/without" with="$TOOL/open/with"
  as_other touch "$without-1" "$without-2" && as_other rm -- "$without-1" && as_other bash -c ': >> "$1"' - "$TOOL/file" ||
    not_measured "the other user can't write to what is open to all, so a refusal behind Landlock proves nothing"
  CONFINE=("$TOOL/confine" "$CHECKOUT" "$TEMP" /dev /proc --)
  as_other touch "$TEMP/1686-inside" || not_measured "behind Landlock the other user can't write to the temp folder either"
  refused_there "make a file" touch "$with"
  refused_there "remove a file" rm -- "$without-2"
  refused_there "open a file to write" bash -c ': >> "$1"' - "$TOOL/file"
  refused_there "make a file, by a program of a program" bash -c 'bash -c "touch \"\$1\"" - "$1"' - "$with"
  # What it doesn't stop: new times or extra attributes on an entry that is open to all, and a lock on a file that can be read.
  say "Landlock: outside the checkout, the temp folder, /dev and /proc the other user makes, removes and changes no file's content; without it, it does"
}

build() {
  local workspace=$1 args
  cd "$CHECKOUT/$workspace" || not_measured "there is no folder $workspace"
  args=$(env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci nextest-args --workspace "$workspace") || not_measured "the build flags of $workspace can't be read"
  read -ra FLAGS <<< "$args"
  env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci step --name "1686: build the tests of $workspace" --kind compile -- \
    cargo nextest list --workspace ${FLAGS[@]+"${FLAGS[@]}"} --profile ci --locked --message-format json > "$PRIVATE/list.json" || not_measured "the tests of $workspace could not be built"
}

# The names of the red tests in nextest's report, one on each line. What a test printed stands escaped in it, so it can't be taken for a tag.
# shellcheck disable=SC2016 # JavaScript, not the shell's
RED_NAMES='
const text = require("fs").readFileSync(process.argv[1], "utf8");
if (!text.includes("</testsuites>")) { console.error("the report is cut short"); process.exit(1); }
let suite = "", test = "", names = new Set(), seen = 0;
for (const [, tag, rest] of text.matchAll(/<(testsuite|testcase|failure|error)\b([^>]*)>/g)) {
  const name = (/\bname="([^"]*)"/.exec(rest) || [])[1];
  if (tag === "testsuite") suite = name;
  else if (tag === "testcase") { test = name; seen++; }
  else names.add(suite + " " + test);
}
console.error("1686: the report names " + seen + " tests, " + names.size + " of them red");
for (const name of names) console.log(name);'

# A suite that did not run to its end says nothing about its tests.
NOT_RUN="" RED=""
did_not_run() { printf '::error::1686: NOT MEASURED: the suite of %s did not run to its end: %s\n' "$1" "$2"; NOT_RUN="$NOT_RUN $1"; }

# <workspace> <filter> <rounds> <log>: the whole suite once as the other user. Its red tests are printed by name.
suite() {
  local workspace=$1 filter=$2 rounds=$3 log=$4 args code told names
  cd "$CHECKOUT/$workspace" || { did_not_run "$workspace" "its folder is gone"; return; }
  args=$(env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci nextest-args --workspace "$workspace") || { did_not_run "$workspace" "its build flags can't be read"; return; }
  read -ra FLAGS <<< "$args"
  told="${log%.log}-not-measured.jsonl"
  [ "$workspace" != "$WORKSPACE" ] || told="$RESULTS/not-measured.jsonl"
  : > "$told" && chown -h "$OTHER:$OTHER" "$told" || { did_not_run "$workspace" "$told can't be made"; return; }
  other env "PADDOCK_NOT_MEASURED_FILE=$told" cargo nextest run --workspace ${FLAGS[@]+"${FLAGS[@]}"} --profile ci --locked --retries 0 --no-fail-fast \
    --no-tests=fail --success-output immediate --stress-count "$rounds" -E "$filter"
  env -u PADDOCK_DEV_TOKEN -u BUILD_INPUTS_TOKEN "$CHECKOUT/dev" ci step --name "1686: $workspace as the other user" --kind test -- "${ARGV[@]}" 2>&1 | tee "$log"
  code=${PIPESTATUS[0]}
  [ "$workspace" = "$WORKSPACE" ] || cp target/nextest/ci/junit.xml "${log%.log}.xml" || say "$workspace left no report to keep"
  say "$workspace as the other user ended with $code. Red, by name (to compare with the last green ci.yml run of $BASE):"
  names=$("$NODE" -e "$RED_NAMES" -- target/nextest/ci/junit.xml) || { did_not_run "$workspace" "its report can't be read"; return; }
  printf '%s\n' "$names"
  say "$workspace, the tests that could not look:"
  cat -- "$told"
  # 100 is nextest's own word for red tests; cargo and nextest have other codes for a build or a run that failed.
  case "$code:$names" in
    0:) ;;
    100:?*) RED=yes ;;
    100:) did_not_run "$workspace" "it says that tests are red, and its report names none" ;;
    *) did_not_run "$workspace" "it ended with $code" ;;
  esac
}

run() {
  WORKSPACE=$1 RESULTS=$4
  local filter=$2 rounds=$3 name code
  [ "$(uname -s)" = Linux ] && [ -n "${GITHUB_ACTIONS:-}" ] && [ -f /.dockerenv ] && [ "$(id -u)" = 0 ] || not_measured "this runs only as administrator in a container of a CI job on Linux"
  [ "$WORKSPACE" = tools/paddock-dev ] || not_measured "start it with --workspace tools/paddock-dev; crates follows by itself"
  CHECKOUT=$(realpath -- "${GITHUB_WORKSPACE:?}") && TEMP=$(realpath -- "${RUNNER_TEMP:?}") || not_measured "the checkout or the temp folder can't be read"
  NODE=$(command -v node) || not_measured "node is missing, which the tries need"
  PRIVATE=$(mktemp -d /root/1686-XXXXXXXX) || not_measured "the administrator has no folder of its own"
  OTHER_HOME="$TEMP/1686-home" TOOL=/opt/1686
  # Where cargo and rustup are, said by name, because the other user gets another HOME.
  export CARGO_HOME=${CARGO_HOME:-$HOME/.cargo} RUSTUP_HOME=${RUSTUP_HOME:-$HOME/.rustup}

  # The tree that is tested is main's commit itself, without this branch's files: the red tests are then the other user's alone.
  BASE=$(git -C "$CHECKOUT" merge-base origin/main HEAD) || not_measured "the commit of main below this branch can't be read"
  [ "$(git -C "$CHECKOUT" diff-tree -r --name-only "$BASE" HEAD | sort | tr '\n' ' ')" = ".gitea/workflows/run-test.yml scripts/1686-other-user.sh scripts/1686-run-test.yml.main " ] ||
    not_measured "this branch changes more than its three files"
  # The checkout may have no old file contents, and the job has no key to fetch them: main's run-test.yml comes along in the branch.
  git -C "$CHECKOUT" hash-object -w scripts/1686-run-test.yml.main > "$PRIVATE/blob" && git -C "$CHECKOUT" checkout -q --detach "$BASE" &&
    [ -z "$(git -C "$CHECKOUT" status --porcelain)" ] || not_measured "main's commit $BASE can't be checked out"
  say "the tests are those of $BASE"

  MOUNTS=$(sort_mounts /proc/self/mountinfo) || not_measured "the list of mounts can't be read"
  say "mounts (own = the job's own):"; printf '%s\n' "$MOUNTS"
  on_no_shared_mount "the checkout" "$CHECKOUT"
  on_no_shared_mount "the temp folder" "$TEMP"

  build crates
  build tools/paddock-dev
  for name in "$CHECKOUT/.cargo/config.toml" "$CARGO_HOME/config.toml"; do
    [ -e "$name" ] && grep -q -E '^[[:space:]]*rustc-(workspace-)?wrapper' "$name" && not_measured "$name names a compile wrapper"
  done

  make_confine

  own_server
  stop_server

  mkdir -- "$OTHER_HOME" && chown -R -h "$OTHER:$OTHER" "$CHECKOUT" "$TEMP" || not_measured "the checkout and the temp folder can't be given to the other user"
  # The administrator's git, in this step and the later ones, goes on reading a checkout that another user owns. This is the container's own file.
  git config --global --add safe.directory "$CHECKOUT" || not_measured "the administrator's git can't be told to read the checkout"
  cd "$CHECKOUT" || not_measured "the checkout is gone"
  who_it_is
  say "variables of this step that the other user doesn't get:"
  "$NODE" -e 'const has = new Set(process.argv.slice(1)); console.log(Object.keys(process.env).filter((n) => !has.has(n)).sort().join(" "))' -- "${PASS[@]}"
  sccache_rights
  say "kernel $(uname -r), Landlock $("$TOOL/confine")"
  # Mounts of its own would be the other way. It only asks whether the container may: nothing is mounted.
  if unshare --mount true 2> "$PRIVATE/try.txt"; then say "mounts of its own: possible"; else say "mounts of its own: $(tail -n 1 "$PRIVATE/try.txt")"; fi
  five_tries "the other user"
  confine
  who_it_is
  five_tries "the other user behind Landlock"
  code=$?
  [ "$code" != 5 ] || { printf '::error::1686: A TRY WORKED BEHIND LANDLOCK, see the answers. No test was started. Next: the tool must not be built on this; ask.\n'; exit 5; }
  [ "$code" = 0 ] || not_measured "a try behind Landlock has no answer"
  say "behind Landlock all five tries were refused, so the tests start there"

  suite tools/paddock-dev "$filter" "$rounds" "$RESULTS/nextest.log"
  suite crates 'all()' 1 "$RESULTS/crates.log"
  [ -z "$NOT_RUN" ] || { say "not measured:$NOT_RUN"; exit 7; }
  [ -z "$RED" ] || exit 1
  exit 0
}

main() {
  case "${1:-}" in
    run) [ $# = 5 ] || { echo "run needs a workspace, a filter, the rounds and a folder" >&2; exit 2; }; shift; run "$@" ;;
    mounts) [ $# = 2 ] || { echo "mounts needs a file" >&2; exit 2; }; sort_mounts "$2" ;;
    *) echo "say run or mounts" >&2; exit 2 ;;
  esac
}
# In one line, so that bash has read all of this file before the other user may change it.
main "$@"; exit
