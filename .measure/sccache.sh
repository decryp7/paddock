#!/usr/bin/env bash
# The measurement of roadmap 1976, second run: question 2 with crates/, where cargo gives our own crates the same name in every worktree. Each line `RESULT` is one build; `PROBE` is one printed path.
set -euo pipefail
M=${MEASURE_ROOT:-$(mktemp -d "${RUNNER_TEMP:-/tmp}/sccache-measure.XXXXXX")}
REPO=$PWD
PORT_22=47122 PORT_23=47123 # never 4226
unset RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER CARGO_TARGET_DIR
while read -r v; do unset "$v"; done < <(compgen -e | grep '^SCCACHE_' || true)
export CARGO_TERM_COLOR=never SCCACHE_IDLE_TIMEOUT=0 SCCACHE_IGNORE_SERVER_IO_ERROR=0
# Crates that keep their own path are kept apart in both ways, as our settings do today.
export SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=CARGO_MANIFEST_DIR,CARGO_MANIFEST_PATH

bin() { echo "$M/v$1/sccache"; }
port() { [ "$1" = 22 ] && echo $PORT_22 || echo $PORT_23; }
stop() {
  local v
  for v in 22 23; do
    # No server there is the usual answer; a server that stays would show as a failed start.
    if [ -x "$(bin "$v")" ]; then SCCACHE_SERVER_PORT=$(port "$v") "$(bin "$v")" --stop-server >/dev/null 2>&1 || true; fi
  done
}
trap stop EXIT

fetch() { # fetch <22|23> <version> <sha256>
  local name="sccache-v$2-x86_64-unknown-linux-musl"
  curl -fsSL --retry 3 -o "$M/$1.tgz" "https://github.com/mozilla/sccache/releases/download/v$2/$name.tar.gz"
  echo "$3  $M/$1.tgz" | sha256sum -c -
  mkdir -p "$M/v$1"
  tar -xzf "$M/$1.tgz" -C "$M/v$1" --strip-components=1 "$name/sccache"
  "$(bin "$1")" --version
}

# serve <22|23> <store> <list, "-" for none>: a fresh private server.
serve() {
  stop
  local env=(SCCACHE_SERVER_PORT="$(port "$1")" SCCACHE_DIR="$2" SCCACHE_CACHE_SIZE=20G SCCACHE_ERROR_LOG="$M/server-$1.log")
  [ "$3" = - ] || env+=(SCCACHE_BASEDIRS="$3")
  env "${env[@]}" "$(bin "$1")" --start-server >"$M/start.log" 2>&1 || { cat "$M/start.log"; echo "no private server on port $(port "$1")"; exit 1; }
}
stats() { SCCACHE_SERVER_PORT=$(port "$1") "$(bin "$1")" --show-stats --stats-format=json; }

# build <label> <22|23> <store> <worktree> <target> <root|list|own> <list>: one build of the tool from an empty build folder. The way says what
# each compile tells the server: `list` nothing, `root` the variable of 0.23.0, `own` its own worktree as the only base folder.
build() {
  local label=$1 v=$2 store=$3 wt=$4 target=$5 way=$6 list=$7 begin s client
  rm -rf "$target"
  serve "$v" "$store" "$list"
  client=(SCCACHE_SERVER_PORT="$(port "$v")" RUSTC_WRAPPER="$(bin "$v")")
  [ "$way" != root ] || client+=(SCCACHE_BASEDIRS_GIT_ROOT=1)
  [ "$way" != own ] || client+=(SCCACHE_BASEDIRS="$wt")
  begin=$SECONDS
  # cargo builds our own crates incrementally, as on a developer's machine, when neither CI nor the variable says no.
  if [ "$INC" = 0 ]; then client+=(CARGO_INCREMENTAL=0); else client=(-u CI -u TF_BUILD -u CARGO_INCREMENTAL "${client[@]}"); fi
  (cd "$wt/crates" && env "${client[@]}" cargo check --workspace --lib --locked --config "build.target-dir='$target'") >"$M/build.log" 2>&1 ||
    { tail -40 "$M/build.log"; echo "RESULT $label: BUILD FAILED"; exit 1; }
  s=$(stats "$v")
  jq -r --arg l "$label" --arg t $((SECONDS - begin)) '.stats | (.cache_hits.counts.Rust // 0) as $h | (.cache_misses.counts.Rust // 0) as $m |
    "RESULT \($l): \(.compile_requests) requests, \($h) of \($h + $m) hits (\(if $h + $m > 0 then ($h * 1000 / ($h + $m) | round / 10) else 0 end) %), \($t) s, errors \(.cache_errors.counts.Rust // 0), not cacheable \([.not_cached[]?] | add // 0) \(.not_cached)"' <<<"$s"
  printf '%s' "$label" | cut -d' ' -f1 | sed 's/$/: cargo names of paddock_run and paddock_proc:/' | tr '\n' ' '
  find "$target" \( -name 'libpaddock_run-*.rmeta' -o -name 'libpaddock_proc-*.rmeta' \) -printf '%f ' | tr ' ' '\n' | sort | tr '\n' ' '
  echo
  stop
  rm -rf "$target"
}
copy() { rm -rf "$M/store-$2"; cp -a "$M/store-$1" "$M/store-$2"; echo "$M/store-$2"; }

fetch 22 0.22.0 4b3f16ecc0fb2062961848ec79443fe1a925be80b9d1f9a6985a4fbd839e357c
fetch 23 0.23.0 14a7dbbc66390341a5107c442d01e2c79b384d9730eaa5e480c7fbb75133fecb
git config --global --add safe.directory '*'
git -C "$REPO" worktree add -q --detach "$M/wt1"
git -C "$REPO" worktree add -q --detach "$M/wt2"
W1=$M/wt1 W2=$M/wt2 T1=$M/t1 T2=$M/t2
L1=$W1:$T1 L12=$W1:$T1:$W2:$T2
(cd "$W1/crates" && cargo fetch --locked >/dev/null 2>&1)
echo "cores $(nproc), load $(cut -d' ' -f1-3 /proc/loadavg), $(rustc --version)"

INC=0
echo "--- crates/, every library, no incremental builds (as in CI)"
build "A fill, 0.22 list, worktree 1" 22 "$M/store-A" "$W1" "$T1" list "$L1"
build "B 0.23 on the entries of 0.22, worktree 1" 23 "$(copy A x)" "$W1" "$T1" list "$L1"
build "C 0.22, the list names only worktree 1 (control)" 22 "$(copy A x)" "$W2" "$T2" list "$L1"
build "D 0.22, the list names both" 22 "$(copy A x)" "$W2" "$T2" list "$L12"
build "E 0.22, each compile names its own worktree, a list without worktree 2" 22 "$(copy A x)" "$W2" "$T2" own "$L1"
build "F 0.23 variable on the entries of the list (0.22)" 23 "$(copy A x)" "$W2" "$T2" root -
build "G fill, 0.23 variable, no list, worktree 1" 23 "$M/store-G" "$W1" "$T1" root -
build "H 0.23 variable, no list" 23 "$(copy G x)" "$W2" "$T2" root -
build "I entries of the variable, read with the list (0.23)" 23 "$(copy G x)" "$W2" "$T2" list "$L12"
INC=1
echo "--- crates/, every library, incremental builds (an agent's build on the Mac)"
build "K fill, 0.22 list, worktree 1" 22 "$M/store-K" "$W1" "$T1" list "$L1"
build "L 0.22, the list names only worktree 1" 22 "$(copy K x)" "$W2" "$T2" list "$L1"
build "M 0.22, the list names both" 22 "$(copy K x)" "$W2" "$T2" list "$L12"
build "N 0.23 variable, no list, on the same entries" 23 "$(copy K x)" "$W2" "$T2" root -
echo "load at the end $(cut -d' ' -f1-3 /proc/loadavg); servers' logs: $(grep -ci 'error\|panic' "$M"/server-*.log | tr '\n' ' ')"
cd / && stop && rm -rf "$M"
echo DONE
