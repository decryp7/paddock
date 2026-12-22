#!/bin/bash
# Tests for scripts/run-latest.sh (build decision 800). Run: bash .claude/hooks/run-latest.test.sh
# Everything happens in temporary repositories under one temporary folder; no real repository, HOME or network (ER-14).
here=$(cd "$(dirname "$0")" && pwd)
L="$here/../../scripts/run-latest.sh"
T=$(mktemp -d "${TMPDIR:-/tmp}/run-latest-test.XXXXXX") || exit 1
trap 'rm -rf "$T"' EXIT
export HOME="$T/home" GIT_CONFIG_GLOBAL=/dev/null GIT_CONFIG_SYSTEM=/dev/null GIT_TERMINAL_PROMPT=0
export GIT_AUTHOR_NAME=t GIT_AUTHOR_EMAIL=t@t GIT_COMMITTER_NAME=t GIT_COMMITTER_EMAIL=t@t
unset CLAUDE_PROJECT_DIR RUN_LATEST_REPO RUN_LATEST_REF RUN_LATEST_FETCH_MINUTES
mkdir -p "$HOME"
fail=0
check() { # name want got
  if [ "$2" = "$3" ]; then echo "ok: $1"; else echo "FAIL: $1 (want '$2', got '$3')"; fail=1; fi
}
has() { case "$3" in *"$2"*) echo "ok: $1" ;; *) echo "FAIL: $1 (no '$2' in '$3')"; fail=1 ;; esac; }

hook() { # file version exit-code: a script that prints its version, its args and stdin, and exits with a code
  printf '#!/bin/bash\necho "%s [$*] [$(cat)]"\nexit %s\n' "$2" "$3" >"$1"; chmod +x "$1"
}
commit_hook() { # repo version code
  mkdir -p "$1/tools"; hook "$1/tools/h.sh" "$2" "$3"
  git -C "$1" add -A >/dev/null; git -C "$1" commit -qm "v $2"
}
setup() { # name: bare origin + a checkout whose own copy of the hook says WORKING
  rm -rf "$T/$1"; mkdir -p "$T/$1"
  git init -q --bare -b main "$T/$1/origin.git"
  git clone -q "$T/$1/origin.git" "$T/$1/co" 2>/dev/null
  git -C "$T/$1/co" checkout -q -b main 2>/dev/null
  commit_hook "$T/$1/co" main-v1 0
  git -C "$T/$1/co" push -q origin main 2>/dev/null
  git clone -q "$T/$1/origin.git" "$T/$1/other" 2>/dev/null
  hook "$T/$1/co/tools/h.sh" WORKING 0 # uncommitted working-tree edit: must never run
}
run() { # name args...: run the launcher inside the checkout
  local n=$1; shift
  (cd "$T/$n/co" && "$L" "$@")
}
events() { cat "$T/$1/co/.git/paddock/run-latest/run-latest.log" 2>/dev/null; }

# 1. the launcher picks the main tree, not the working tree; stdout, args and exit code pass through
setup a
hook "$T/a/co/tools/h.sh" WORKING 0
out=$(echo in | run a tools/h.sh x y 2>/dev/null); check "main tree, not the working tree; args and stdin pass" "main-v1 [x y] [in]" "$out"
git -C "$T/a/co" commit -qam wip 2>/dev/null; setup a
commit_hook "$T/a/co" main-v1 7 >/dev/null; git -C "$T/a/co" push -q origin main
out=$(run a tools/h.sh </dev/null 2>/dev/null); rc=$?; check "exit code passes through" 7 "$rc"
check "stdout passes through" "main-v1 [] []" "$out"
has "an event names the tree" '"tree":"' "$(events a)"

# 2. the cache is reused: no second export, no fetch inside the window
setup b
run b tools/h.sh </dev/null >/dev/null 2>&1
d=$(ls -d "$T"/b/co/.git/paddock/run-latest/tools/*/ | head -1); touch "$d/marker"
run b tools/h.sh </dev/null >/dev/null 2>&1
check "the cached export is reused" yes "$([ -e "$d/marker" ] && echo yes || echo no)"
has "second event is cached" '"source":"cached"' "$(events b | tail -n 1)"
has "second event skipped the fetch" '"fetch":"skipped"' "$(events b | tail -n 1)"

# 3. a new commit on origin is picked up after the fetch window; the old export is kept (last 3)
commit_hook "$T/b/other" main-v2 0; git -C "$T/b/other" push -q origin main 2>/dev/null
out=$(RUN_LATEST_FETCH_MINUTES=0 run b tools/h.sh </dev/null 2>/dev/null); check "fetch brings the newest main" "main-v2 [] []" "$out"
for v in 3 4 5; do
  commit_hook "$T/b/other" main-v$v 0; git -C "$T/b/other" push -q origin main 2>/dev/null
  RUN_LATEST_FETCH_MINUTES=0 run b tools/h.sh </dev/null >/dev/null 2>&1
done
check "only the last 3 exports are kept" 3 "$(ls "$T"/b/co/.git/paddock/run-latest/tools | grep -c "^[0-9a-f]\{40\}\$")"

# 4. a fetch failure falls back to the cache, with one warning line
git -C "$T/b/co" remote set-url origin "$T/nowhere.git"
err=$(RUN_LATEST_FETCH_MINUTES=0 run b tools/h.sh </dev/null 2>&1 >/dev/null)
out=$(RUN_LATEST_FETCH_MINUTES=0 run b tools/h.sh </dev/null 2>/dev/null)
check "the cache is used when the fetch fails" "main-v5 [] []" "$out"
check "one warning line" 1 "$(printf '%s\n' "$err" | grep -c '^run-latest:')"
has "the warning names the fetch" "fetch" "$err"

# 5. nothing cached and no ref: the checkout's own script runs, with a warning
rm -rf "$T/c"; mkdir -p "$T/c"; git init -q -b main "$T/c/co"; mkdir -p "$T/c/co/tools"; hook "$T/c/co/tools/h.sh" WORKING 0
err=$(cd "$T/c/co" && "$L" tools/h.sh </dev/null 2>&1 >/dev/null)
out=$(cd "$T/c/co" && "$L" tools/h.sh a </dev/null 2>/dev/null)
check "in-checkout fallback runs" "WORKING [a] []" "$out"
has "fallback warns" "run-latest:" "$err"
has "fallback is logged" '"source":"in-checkout"' "$(events c)"
out=$(cd "$T" && RUN_LATEST_REPO="$T/c/co" "$L" tools/h.sh </dev/null 2>/dev/null); check "RUN_LATEST_REPO names the repository" "WORKING [] []" "$out"

# 6. concurrent calls: one lock, one export, every call runs
setup d
for i in 1 2 3 4 5 6; do (RUN_LATEST_LOCK_SECS=60 run d tools/h.sh "$i" </dev/null >"$T/d/out.$i" 2>/dev/null) & done
wait
check "all concurrent calls ran" 6 "$(cat "$T"/d/out.* | grep -c "^main-v1")"
check "one export was made" 1 "$(events d | grep -c '"source":"fresh"')"
check "the others used it" 5 "$(events d | grep -c '"source":"cached"')"
check "no lock left behind" 0 "$(ls "$T"/d/co/.git/paddock/run-latest/ | grep -c '\.lock$')"

# 7. a path that leaves the repository is refused
(cd "$T/d/co" && "$L" ../x.sh >/dev/null 2>&1); check "a path with .. is refused" 2 "$?"
# 8. an installed copy outside the repository works: the repository comes from CLAUDE_PROJECT_DIR, or from the current folder
mkdir -p "$T/inst/bin"; cp "$L" "$T/inst/bin/run-latest.sh"
out=$(cd "$T" && CLAUDE_PROJECT_DIR="$T/a/co" "$T/inst/bin/run-latest.sh" tools/h.sh </dev/null 2>/dev/null); check "installed copy, CLAUDE_PROJECT_DIR names the repository" "main-v1 [] []" "$out"
out=$(cd "$T/a/co" && "$T/inst/bin/run-latest.sh" tools/h.sh </dev/null 2>/dev/null); check "installed copy, repository of the current folder" "main-v1 [] []" "$out"
err=$(cd "$T" && "$T/inst/bin/run-latest.sh" tools/h.sh </dev/null 2>&1); rc=$?; check "no repository anywhere is refused" 2 "$rc"
has "the refusal names the next step" "RUN_LATEST_REPO" "$err"
# 9. a lock without an owner (left by a process killed between mkdir and writing it) never blocks. RUN_LATEST_LOCK_SECS=1
# keeps the red run short; the verdict is what the launcher said and ran, never the time it took.
lockdir() { printf %s "$T/$1/co/.git/paddock/run-latest/tools.lock"; }
ownerless() { mkdir -p "$(lockdir "$1")"; touch -t 202001010000 "$(lockdir "$1")"; } # old: nobody is just starting
setup e
run e tools/h.sh </dev/null >/dev/null 2>&1
ownerless e
out=$(RUN_LATEST_FETCH_MINUTES=0 RUN_LATEST_LOCK_SECS=1 run e tools/h.sh </dev/null 2>"$T/e/err")
check "ownerless lock, cached export: the script runs" "main-v1 [] []" "$out"
check "ownerless lock, cached export: not waited for" 0 "$(grep -c "lock busy" "$T/e/err")"
check "the leftover ownerless folder is removed" no "$([ -e "$(lockdir e)" ] && echo yes || echo no)"
has "its removal is logged" 'ownerless lock' "$(events e | tail -n 1)"
setup f
ownerless f
out=$(RUN_LATEST_LOCK_SECS=1 run f tools/h.sh </dev/null 2>"$T/f/err")
check "ownerless lock, nothing cached: main's script runs" "main-v1 [] []" "$out"
check "ownerless lock, nothing cached: not waited for" 0 "$(grep -c "lock busy" "$T/f/err")"

# 10. a live holder is not robbed. A young ownerless folder may be an older launcher just starting: kept.
setup g
run g tools/h.sh </dev/null >/dev/null 2>&1
mkdir -p "$(lockdir g)"; touch -t 203701010000 "$(lockdir g)" # never older than a minute, however slow the host
run g tools/h.sh </dev/null >/dev/null 2>&1
check "a young ownerless folder is kept" yes "$([ -d "$(lockdir g)" ] && echo yes || echo no)"
rmdir "$(lockdir g)"
# the holder of the kernel lock: it says when it holds it and lives until told (the alarm is a hang guard only)
flockfile=$T/g/co/.git/paddock/run-latest/tools.flock
mkfifo "$T/g/held" "$T/g/go"
perl -MFcntl=:flock -e 'alarm 300; open(my $l, ">>", $ARGV[0]) or die; flock($l, LOCK_EX) or die;
  open(my $h, ">", $ARGV[1]) or die; print $h "held\n"; close $h; open(my $g, "<", $ARGV[2]) or die; <$g>' \
  "$flockfile" "$T/g/held" "$T/g/go" &
holder=$!
exec 8<>"$T/g/held" # read-write: opening never blocks, so the limit below covers a holder that dies early
read -r -t 300 _ <&8 || { echo "FAIL: the test's lock holder never said it holds the lock"; exit 1; }
exec 8<&-
commit_hook "$T/g/other" main-v2 0; git -C "$T/g/other" push -q origin main 2>/dev/null
out=$(run g tools/h.sh </dev/null 2>"$T/g/err")
check "held lock, cached and no fetch due: the script runs" "main-v1 [] []" "$out"
check "held lock, cached and no fetch due: the lock is not needed" 0 "$(grep -c . "$T/g/err")"
out=$(RUN_LATEST_FETCH_MINUTES=0 RUN_LATEST_LOCK_SECS=1 run g tools/h.sh </dev/null 2>"$T/g/err")
check "held lock, fetch due: the cached export runs, the holder's work is not done for it" "main-v1 [] []" "$out"
has "the fallback warns why" "lock busy" "$(cat "$T/g/err")"
has "the fallback logs why" '"reason":"lock busy' "$(events g | tail -n 1)"
rm -rf "$T/g/co/.git/paddock/run-latest/tools"
out=$(RUN_LATEST_LOCK_SECS=1 run g tools/h.sh </dev/null 2>/dev/null)
check "held lock, nothing cached: the checkout's script runs" "WORKING [] []" "$out"
has "that fallback logs why" '"reason":"lock busy' "$(events g | tail -n 1)"
check "the holder still lives and holds the lock" busy "$(perl -MFcntl=:flock -e 'open(my $l, ">>", $ARGV[0]) or die; print flock($l, LOCK_EX | LOCK_NB) ? "free" : "busy"' "$flockfile")"
echo >"$T/g/go"
wait "$holder"

# 11. a holder that was killed leaves nothing that blocks: the kernel freed its lock
out=$(RUN_LATEST_FETCH_MINUTES=0 RUN_LATEST_LOCK_SECS=1 run g tools/h.sh </dev/null 2>"$T/g/err")
check "after the holder ended: main's newest script" "main-v2 [] []" "$out"

# 12. gaps found in review (decision 871): the default wait, descriptor 9 on the exec and on the fetch, an old lock folder with an owner,
# no perl, and a zero-padded wait.
hold() { # name: a holder of the kernel lock of tools in repository <name>; it lives until `release`
  mkfifo "$T/$1/held" "$T/$1/go"
  perl -MFcntl=:flock -e 'alarm 300; open(my $l, ">>", $ARGV[0]) or die; flock($l, LOCK_EX) or die;
    open(my $h, ">", $ARGV[1]) or die; print $h "held\n"; close $h; open(my $g, "<", $ARGV[2]) or die; <$g>' \
    "$T/$1/co/.git/paddock/run-latest/tools.flock" "$T/$1/held" "$T/$1/go" &
  holder=$!
  exec 8<>"$T/$1/held"
  read -r -t 300 _ <&8 || { echo "FAIL: the test's lock holder never said it holds the lock"; exit 1; }
  exec 8<&-
}
release() { echo >"$T/$1/go"; wait "$holder"; }
real_git=$(command -v git)
mkdir -p "$T/shim"
# a git that says whether descriptor 9 is open in it for a fetch, and is slow to export when asked
cat >"$T/shim/git" <<SHIM
#!/bin/bash
case " \$* " in
  *" fetch "*) if { true >&9; } 2>/dev/null; then echo open >>"\$SHIM_LOG"; else echo closed >>"\$SHIM_LOG"; fi ;;
  *" archive "*) [ -z "\${SHIM_ARCHIVE_SLEEP:-}" ] || sleep "\$SHIM_ARCHIVE_SLEEP" ;;
esac
exec "$real_git" "\$@"
SHIM
chmod +x "$T/shim/git"
mkdir -p "$T/noperl"; printf '#!/bin/sh\nexit 127\n' >"$T/noperl/perl"; chmod +x "$T/noperl/perl"

# 12a. the default wait is 2 s: a busy lock is named with it when nothing sets RUN_LATEST_LOCK_SECS
setup h
run h tools/h.sh </dev/null >/dev/null 2>&1
hold h
err=$(RUN_LATEST_FETCH_MINUTES=0 run h tools/h.sh </dev/null 2>&1 >/dev/null)
has "the default wait is 2 s" "lock busy for 2 s" "$err"
release h

# 12b. descriptor 9 is closed before the script runs, on every path that took the lock
setup i
printf '#!/bin/bash\nif { true >&9; } 2>/dev/null; then echo fd9-open; else echo fd9-closed; fi\n' >"$T/i/co/tools/h.sh"
cp "$T/i/co/tools/h.sh" "$T/i/other/tools/h.sh"; git -C "$T/i/other" add -A; git -C "$T/i/other" commit -qm fd; git -C "$T/i/other" push -q origin main 2>/dev/null
out=$(RUN_LATEST_FETCH_MINUTES=0 run i tools/h.sh </dev/null 2>/dev/null)
check "descriptor 9 is closed in the script after a fill under the lock" fd9-closed "$out"
out=$(RUN_LATEST_FETCH_MINUTES=0 run i tools/h.sh </dev/null 2>/dev/null)
check "descriptor 9 is closed in the script after a fetch under the lock, nothing to fill" fd9-closed "$out"

# 12c. the fetch never inherits the lock
setup j
: >"$T/j/shim.log"
SHIM_LOG="$T/j/shim.log" PATH="$T/shim:$PATH" RUN_LATEST_FETCH_MINUTES=0 run j tools/h.sh </dev/null >/dev/null 2>&1
check "the fetch ran, with descriptor 9 closed" closed "$(sort -u "$T/j/shim.log")"

# 12d. a lock folder of an older launcher that has an owner is kept (its launcher may be running), and blocks nothing
setup k
run k tools/h.sh </dev/null >/dev/null 2>&1
mkdir -p "$(lockdir k)"; echo 1 >"$(lockdir k)/owner"; touch -t 202001010000 "$(lockdir k)"
out=$(RUN_LATEST_FETCH_MINUTES=0 RUN_LATEST_LOCK_SECS=1 run k tools/h.sh </dev/null 2>"$T/k/err")
check "an old lock folder with an owner does not block" "main-v1 [] []" "$out"
check "an old lock folder with an owner is kept" yes "$([ -f "$(lockdir k)/owner" ] && echo yes || echo no)"
check "an old lock folder with an owner is not waited for" 0 "$(grep -c "lock busy" "$T/k/err")"

# 12e. without a working perl there is no kernel lock: every call still runs, the warning says so, and a fill that raced another
# leaves no temporary folder inside the export (`mv` of a folder onto an existing one moves it inside)
setup l
for i in 1 2 3 4 5 6; do (SHIM_ARCHIVE_SLEEP=0.6 PATH="$T/noperl:$T/shim:$PATH" run l tools/h.sh "$i" </dev/null >"$T/l/out.$i" 2>"$T/l/err.$i") & done
wait
check "no perl: every call ran" 6 "$(cat "$T"/l/out.* | grep -c "^main-v1")"
has "no perl: the warning says there is no kernel lock" "no kernel lock here" "$(cat "$T"/l/err.*)"
check "no perl: no temporary folder inside the export" 0 "$(find "$T/l/co/.git/paddock/run-latest/tools" -mindepth 2 -name '.tmp.*' | wc -l | tr -d ' ')"

# 12f. a zero-padded wait is decimal: `08` is not an octal number
setup m
out=$(RUN_LATEST_LOCK_SECS=08 run m tools/h.sh </dev/null 2>"$T/m/err")
check "RUN_LATEST_LOCK_SECS=08 runs the script" "main-v1 [] []" "$out"
check "RUN_LATEST_LOCK_SECS=08 prints no arithmetic error" 0 "$(grep -c "too great\|syntax error\|arithmetic" "$T/m/err")"
setup n
run n tools/h.sh </dev/null >/dev/null 2>&1
hold n
err=$(RUN_LATEST_FETCH_MINUTES=0 RUN_LATEST_LOCK_SECS=00 run n tools/h.sh </dev/null 2>&1 >/dev/null)
has "RUN_LATEST_LOCK_SECS=00 is a try and no wait" "lock busy" "$err"
release n

# 13. an installed copy finds its helper beside it; without the helper it goes on without the lock, with a warning
mkdir -p "$T/inst2"; cp "$L" "$T/inst2/run-latest.sh"
setup o
err=$(cd "$T/o/co" && "$T/inst2/run-latest.sh" tools/h.sh </dev/null 2>&1 >/dev/null)
has "an installed copy without its helper warns" "no kernel lock here" "$err"
out=$(cd "$T/o/co" && "$T/inst2/run-latest.sh" tools/h.sh </dev/null 2>/dev/null)
check "an installed copy without its helper still runs main's script" "main-v1 [] []" "$out"
cp "$here/../../scripts/shell-lock.sh" "$T/inst2/shell-lock.sh"
setup p
err=$(cd "$T/p/co" && "$T/inst2/run-latest.sh" tools/h.sh </dev/null 2>&1 >/dev/null)
check "an installed copy with its helper takes the lock quietly" 0 "$(printf '%s' "$err" | grep -c .)"
exit $fail
