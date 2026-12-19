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
for i in 1 2 3 4 5 6; do (run d tools/h.sh "$i" </dev/null >"$T/d/out.$i" 2>/dev/null) & done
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
exit $fail
