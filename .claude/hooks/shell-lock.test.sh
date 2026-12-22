#!/bin/bash
# Tests for scripts/shell-lock.sh (decision 871): the one kernel lock of ./dev and scripts/run-latest.sh. Run: bash .claude/hooks/shell-lock.test.sh
# Everything happens in one temporary folder; no real repository, HOME or network (ER-14). Each case runs under every shell the
# helper has to work in (bash 3.2 or 5 as `bash`, and `sh`, and `dash` when it is installed: its failed `exec` redirection ends the shell).
here=$(cd "$(dirname "$0")" && pwd)
H="$here/../../scripts/shell-lock.sh"
T=$(mktemp -d "${TMPDIR:-/tmp}/shell-lock-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
fail=0
check() { # name want got
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1 (want '$2', got '$3')"; fail=1; fi
}
shells="bash sh"
command -v dash >/dev/null 2>&1 && shells="$shells dash"
[ -z "${SHELL_LOCK_TEST_REQUIRE_DASH:-}" ] || command -v dash >/dev/null 2>&1 || { echo "FAIL: dash is not installed here (not measured)"; exit 1; }

# under <shell> <script>: runs the script text under the shell with the helper sourced, prints what it prints
under() { "$1" -c ". '$H'; $2" 2>&1; }

for sh in $shells; do
  L=$T/$sh.flock
  # taken, then busy for a second taker (its descriptor 9 is closed again), then free after the first drops it
  out=$(under "$sh" "shell_lock_take '$L' 3 3; echo held=\$?;
    ( . '$H'; shell_lock_take '$L' 1 3; echo second=\$?; if { true >&9; } 2>/dev/null; then echo fd9=open; else echo fd9=closed; fi ); :;
    shell_lock_drop; if { true >&9; } 2>/dev/null; then echo dropped=open; else echo dropped=closed; fi;
    shell_lock_take '$L' 1 3; echo again=\$?")
  check "$sh: held, then busy and closed for a second taker, then free after drop" "held=0 second=1 fd9=closed dropped=closed again=0" "$(echo $out)"

  # a holder that is killed frees the lock at once: nothing is left behind to judge
  perl -MFcntl=:flock -e 'alarm 60; open(my $l, ">>", $ARGV[0]) or die; flock($l, LOCK_EX) or die; select(undef, undef, undef, 60)' "$L.k" &
  holder=$!
  for _ in 1 2 3 4 5 6 7 8 9 10 11 12 13 14 15 16 17 18 19 20 21 22 23 24 25 26 27 28 29 30; do [ -e "$L.k" ] && break; sleep 0.1; done
  sleep 0.3 # the file exists once perl opened it; the flock follows in the same breath
  busy=$(under "$sh" "shell_lock_take '$L.k' 1 3; echo \$?")
  kill "$holder"; wait "$holder" 2>/dev/null
  free=$(under "$sh" "shell_lock_take '$L.k' 1 3; echo \$?")
  check "$sh: busy while a holder lives" 1 "$busy"
  check "$sh: free the moment the holder is killed" 0 "$free"

  # a file that cannot be opened is 2, not the end of the shell (dash exits on a failed exec redirection)
  check "$sh: an unopenable file is 2 and the shell goes on" "2 alive" "$(under "$sh" "shell_lock_take '$T/no/such/dir/f' 1 3; echo \$? alive")"
  # no working perl is 2
  mkdir -p "$T/noperl"; printf '#!/bin/sh\nexit 127\n' >"$T/noperl/perl"; chmod +x "$T/noperl/perl"
  check "$sh: a perl that cannot lock is 2, descriptor 9 closed" "2 closed" "$(PATH="$T/noperl:$PATH" under "$sh" "shell_lock_take '$T/$sh.np' 1 3; printf '%s' \$?; if { true >&9; } 2>/dev/null; then echo ' open'; else echo ' closed'; fi")"
  # the file is private and the caller's umask is back
  rm -f "$T/$sh.m"
  out=$(under "$sh" "umask 022; shell_lock_take '$T/$sh.m' 1 3; echo \$(umask)")
  check "$sh: the caller's umask is restored" "0022" "$out"
  check "$sh: the lock file is 0600 whatever the umask" "-rw-------" "$(ls -l "$T/$sh.m" | cut -c1-10)"

  # seconds: leading zeros are decimal, never octal (08 is not a number in bash arithmetic); bad values read as the default
  check "$sh: 08 is read as 8 (a free lock is taken, no arithmetic error)" "0" "$(under "$sh" "shell_lock_take '$T/$sh.z' 08 3; echo \$?")"
  check "$sh: a non-number reads as the default (a free lock is taken)" "0" "$(under "$sh" "shell_lock_take '$T/$sh.n' abc 3; echo \$?")"
  # 00 and 000 are 0: one try, then busy. (A subshell that ends a `dash -c` text runs in the shell itself, hence the `:` after it.)
  out=$(under "$sh" "shell_lock_take '$T/$sh.zz' 1 3; ( . '$H'; shell_lock_take '$T/$sh.zz' 00 3; echo \$? ); :")
  check "$sh: 00 is 0 s, one try" "1" "$out"

  # an old lock folder (the mkdir lock), with or without an owner, is never looked at
  mkdir -p "$T/$sh.old.lock"; mkdir -p "$T/$sh.old2.lock"; echo 1 >"$T/$sh.old2.lock/owner"
  check "$sh: an ownerless old lock folder blocks nothing" 0 "$(under "$sh" "shell_lock_take '$T/$sh.old.lock.flock' 1 3; echo \$?")"
  check "$sh: an old lock folder with an owner is kept" "yes" "$([ -f "$T/$sh.old2.lock/owner" ] && echo yes || echo no)"
done
[ "$fail" = 0 ] && echo "shell-lock tests: all passed"
exit $fail
