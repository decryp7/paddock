#!/usr/bin/env bash
# Proof for roadmap 2062, never lands. Started only by tests/planted_windows.rs in a job of CI: planted.sh <case> <paddock-dev>.
set -uo pipefail
case=$1; tool=$2; root=$(cd "$(dirname "$0")/../../.." && pwd); own=$RUNNER_TEMP/planted-$case; target=x86_64-pc-windows-msvc
stop() { echo "RESULT $case: not measured: $*"; exit 1; }
# What cargo and nextest set for this test would change the builds below. No compile cache: nothing of a planted fault goes where others read.
unset CARGO CARGO_TARGET_DIR NEXTEST_PROFILE "${!CARGO_PKG_@}" "${!CARGO_MANIFEST_@}" "${!CARGO_BIN_EXE_@}"; export RUSTC_WRAPPER=''
uname -s
mkdir -p "$own" || stop "no folder of its own"
# The cases run side by side. Those of one workspace share a copy of the tree and its build folder, and the test lets them in one at a time;
# a fault in one copy is in no other.
case "$case" in *-dyno | programs) group=dyno;; *) group=${case##*-};; esac
copy=$RUNNER_TEMP/planted-tree-$group
[ -d "$copy" ] || git -C "$root" worktree add --quiet --detach "$copy" HEAD || stop "no copy of the tree"
[ "$(git -C "$copy" rev-parse HEAD)" = "$(git -C "$root" rev-parse HEAD)" ] && [ -z "$(git -C "$copy" status --porcelain --untracked-files=no)" ] || stop "the copy isn't this commit"
root=$copy
echo "RESULT $case: starts $(date -u +%T) in the copy $group"
file=''; put_back() { [ -z "$file" ] || { cp "$own/keep" "$file" && cmp -s "$own/keep" "$file" && file='' && echo "RESULT $case: the file is back"; }; }
trap 'put_back || { echo "RESULT $case: the file is NOT back: $file"; exit 1; }; rm -rf "$own"' EXIT

if [ "$(uname -s)" = Linux ]; then
  # Only the files that are there: a branch that never lands puts nothing into the folder that all jobs share.
  compgen -G "/sccache/xwin/*-x86_64" > /dev/null || stop "Microsoft's files aren't on this machine"
  : > "$own/env"; GITHUB_ENV=$own/env "$tool" ci windows-files "$own/files" || stop "no Microsoft's files"
  set -a; . "$own/env"; set +a; export XWIN_CACHE_DIR=$own/files
  clippy=(cargo xwin clippy --target "$target"); programs=(--windows); look=(--windows)
else
  clippy=(cargo clippy); programs=(); look=()
fi

# The same words as in .gitea/workflows/ci.yml and .gitea/actions/app-gates/action.yml.
lint() { local ws=$1; shift; (cd "$root/$ws" && "${clippy[@]}" --workspace --all-targets "$@" --locked -- -D warnings); }
by_type() { local ws=$1; shift; (cd "$root" && "$tool" check dropped-errors "$@" ${look[@]+"${look[@]}"} --target-dir "$root/$ws/target"); }
alone() { (cd "$root" && "$tool" ci run dyno hostRustChecks ${programs[@]+"${programs[@]}"} --kind check); }
here() { (cd "$root" && "$tool" ci run dyno hostRustChecks --kind check); }

# green|red <words that the output has to hold, or ''> <command...>
want() {
  local colour=$1 words=$2 rc=0 from=$SECONDS seen=green; shift 2
  "$@" > "$own/out.txt" 2>&1 || rc=$?
  [ "$rc" = 0 ] || seen=red
  tail -n 25 "$own/out.txt"
  echo "RESULT $case: $* is $seen (exit $rc, $((SECONDS - from)) s), wanted $colour"
  [ "$seen" = "$colour" ] || stop "the colour is wrong"
  [ -z "$words" ] || grep -qE "$words" "$own/out.txt" || stop "the output doesn't name the fault ($words)"
}
# plant <file>: puts "$own/new" in its place. Never behind a pipe: there it would run in a shell of its own, and nobody would put the file back.
plant() {
  cp "$root/$1" "$own/keep" || stop "$1 can't be kept"
  [ -s "$own/new" ] && ! cmp -s "$own/new" "$own/keep" || stop "there is nothing to plant in $1"
  file=$root/$1; cp "$own/new" "$file" || stop "nothing was planted in $1"
}

clippy_case() {
  local in=$1 ws=$2; shift 2
  want green '' lint "$ws" "$@"
  { cat "$root/$in"; printf '\n#[cfg(windows)]\nuse std::collections::BTreeMap as PlantedForTheTrial;\n'; } > "$own/new"
  plant "$in"
  want red 'unused import.*PlantedForTheTrial' lint "$ws" "$@"
}
look_case() {
  local in=$1 ws=$2; shift 2
  want green '' by_type "$ws" "$@"
  { cat "$root/$in"; printf '\n/// Planted for the trial.\n#[cfg(windows)]\npub fn planted_for_the_trial(r: Result<u8, std::io::Error>) -> u8 {\n    r.unwrap_or_default()\n}\n'; } > "$own/new"
  plant "$in"
  want red "C202 $in:" by_type "$ws" "$@"
}

case "$case" in
  programs)
    want green '' alone
    grep -v '"Win32_Graphics_Gdi",' "$root/apps/dyno/crates/dyno-platform/Cargo.toml" > "$own/new"
    plant apps/dyno/crates/dyno-platform/Cargo.toml
    # Clippy reads the crate together with its tests and is green, and so is a look from Linux at Linux' code: neither sees it.
    want green '' lint apps/dyno
    [ "$(uname -s)" != Linux ] || want green '' here
    want red 'could not compile .dyno-platform. \(lib\)' alone
    grep -q 'RegisterClassW' "$own/out.txt" || stop "red for another reason than in run 14340";;
  clippy-tool) clippy_case tools/paddock-dev/src/lib.rs tools/paddock-dev;;
  clippy-kit) clippy_case kit/paddock-desktop/src/lib.rs kit --all-features;;
  clippy-crates) clippy_case crates/paddock-proc/src/lib.rs crates --all-features;;
  clippy-dyno) clippy_case apps/dyno/crates/dyno-core/src/lib.rs apps/dyno;;
  look-tool) look_case tools/paddock-dev/src/ci_windows_files.rs tools/paddock-dev --tool;;
  look-kit) look_case kit/paddock-desktop/src/lib.rs kit --kit;;
  look-crates) look_case crates/paddock-proc/src/lib.rs crates;;
  *) stop "no such case";;
esac
echo "RESULT $case: seen"
