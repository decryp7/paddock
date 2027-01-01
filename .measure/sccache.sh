#!/usr/bin/env bash
# The measurement of roadmap 1976, questions 1 to 4, on Linux. Each line `RESULT` is one build; `PROBE` is one printed path.
set -euo pipefail
M=${MEASURE_ROOT:-$(mktemp -d "${RUNNER_TEMP:-/tmp}/sccache-measure.XXXXXX")}
REPO=$PWD
PORT_22=47122 PORT_23=47123 # never 4226
unset RUSTC_WRAPPER CARGO_BUILD_RUSTC_WRAPPER CARGO_TARGET_DIR
while read -r v; do unset "$v"; done < <(compgen -e | grep '^SCCACHE_' || true)
export CARGO_INCREMENTAL=0 CARGO_TERM_COLOR=never SCCACHE_IDLE_TIMEOUT=0 SCCACHE_IGNORE_SERVER_IO_ERROR=0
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
  (cd "$wt/tools/paddock-dev" && env "${client[@]}" cargo build --locked --config "build.target-dir='$target'") >"$M/build.log" 2>&1 ||
    { tail -40 "$M/build.log"; echo "RESULT $label: BUILD FAILED"; exit 1; }
  s=$(stats "$v")
  jq -r --arg l "$label" --arg t $((SECONDS - begin)) '.stats | (.cache_hits.counts.Rust // 0) as $h | (.cache_misses.counts.Rust // 0) as $m |
    "RESULT \($l): \(.compile_requests) requests, \($h) of \($h + $m) hits (\(if $h + $m > 0 then ($h * 1000 / ($h + $m) | round / 10) else 0 end) %), \($t) s, errors \(.cache_errors.counts.Rust // 0), not cacheable \([.not_cached[]?] | add // 0)"' <<<"$s"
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
(cd "$W1/tools/paddock-dev" && cargo fetch --locked >/dev/null 2>&1)
echo "cores $(nproc), load $(cut -d' ' -f1-3 /proc/loadavg), $(rustc --version)"

echo "--- 1. Do old entries hit?"
build "1a fill, 0.22 list, folder 1" 22 "$M/store-A" "$W1" "$T1" list "$L1"
build "1b 0.22 on its own entries" 22 "$(copy A x)" "$W1" "$T1" list "$L1"
build "1c 0.23 on the entries of 0.22" 23 "$(copy A x)" "$W1" "$T1" list "$L1"
build "1d fill, 0.23 list, folder 1" 23 "$M/store-B" "$W1" "$T1" list "$L1"
build "1e 0.23 on its own entries" 23 "$(copy B x)" "$W1" "$T1" list "$L1"
build "1f 0.22 on the entries of 0.23" 22 "$(copy B x)" "$W1" "$T1" list "$L1"

echo "--- 2. Does a new worktree hit without a restart?"
build "2a 0.22, the list names only worktree 1 (control)" 22 "$(copy A x)" "$W2" "$T2" list "$L1"
build "2b 0.22, the list names both" 22 "$(copy A x)" "$W2" "$T2" list "$L12"
build "2c fill, 0.23 variable, no list, build folder outside" 23 "$M/store-C" "$W1" "$T1" root -
build "2d 0.23 variable, no list, build folder outside" 23 "$(copy C x)" "$W2" "$T2" root -
build "2e fill, 0.23 variable, no list, build folder inside" 23 "$M/store-D" "$W1" "$W1/target-m" root -
build "2f 0.23 variable, no list, build folder inside" 23 "$(copy D x)" "$W2" "$W2/target-m" root -

# The Mac's own list names the worktrees only, never the build folders beside them.
build "2g fill, 0.22, the list names worktree 1 without its build folder (the Mac today)" 22 "$M/store-E" "$W1" "$T1" list "$W1"
build "2h 0.22, a list without worktree 2 (the Mac today, a new worktree)" 22 "$(copy E x)" "$W2" "$T2" list "$W1"
build "2i 0.22, the list names both worktrees (the Mac after a restart)" 22 "$(copy E x)" "$W2" "$T2" list "$W1:$W2"
build "2j 0.22, each compile names its own worktree, a list without worktree 2" 22 "$(copy E x)" "$W2" "$T2" own "$W1"
build "2k 0.23, the same as 2j" 23 "$(copy E x)" "$W2" "$T2" own "$W1"
build "2l 0.23 variable on the Mac's entries, a list without worktree 2" 23 "$(copy E x)" "$W2" "$T2" root "$W1"

echo "--- 3. Do both ways share entries?"
build "3a entries of the list (0.23), read with the variable" 23 "$(copy B x)" "$W2" "$T2" root -
build "3b entries of the variable, read with the list (0.23)" 23 "$(copy C x)" "$W2" "$T2" list "$L12"
build "3c entries of the list (0.22), read with the variable" 23 "$(copy A x)" "$W2" "$T2" root -

echo "--- 4. No wrong hit"
# Three libraries, because a program itself is never cached: the folder's path, a text made by the build script, and OUT_DIR itself.
for w in "$W1" "$W2"; do
  for c in manifest include outdir; do
    mkdir -p "$w/probe/$c/src"
    printf '[package]\nname = "probe-%s"\nversion = "0.0.0"\nedition = "2024"\n' "$c" >"$w/probe/$c/Cargo.toml"
  done
  printf '[workspace]\nmembers = ["manifest", "include", "outdir", "show"]\nresolver = "3"\n' >"$w/probe/Cargo.toml"
  echo 'pub fn say() -> &'"'"'static str { env!("CARGO_MANIFEST_DIR") }' >"$w/probe/manifest/src/lib.rs"
  echo 'include!(concat!(env!("OUT_DIR"), "/made.rs"));' >"$w/probe/include/src/lib.rs"
  echo 'pub fn say() -> &'"'"'static str { env!("OUT_DIR") }' >"$w/probe/outdir/src/lib.rs"
  cat >"$w/probe/include/build.rs" <<'R'
fn main() {
    let here = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let out = std::path::PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out.join("made.rs"), format!("pub fn say() -> &'static str {{ {here:?} }}\n")).unwrap();
}
R
  echo 'fn main() {}' >"$w/probe/outdir/build.rs"
  mkdir -p "$w/probe/show/src"
  printf '[package]\nname = "show"\nversion = "0.0.0"\nedition = "2024"\n[dependencies]\nprobe-manifest = { path = "../manifest" }\nprobe-include = { path = "../include" }\nprobe-outdir = { path = "../outdir" }\n' >"$w/probe/show/Cargo.toml"
  # shellcheck disable=SC2028
  echo 'fn main() { println!("manifest {}\ninclude {}\noutdir {}", probe_manifest::say(), probe_include::say(), probe_outdir::say()); }' >"$w/probe/show/src/main.rs"
done
# probe <label> <22|23> <root|list|own> <list> <in|out> [no-verbatim]: fills from worktree 1, then builds and asks in worktree 2.
probe() {
  local label=$1 v=$2 way=$3 list=$4 where=$5 open=${6:-} client own n w t said
  rm -rf "$M/store-p"
  serve "$v" "$M/store-p" "$list"
  client=(SCCACHE_SERVER_PORT="$(port "$v")" RUSTC_WRAPPER="$(bin "$v")")
  [ "$way" != root ] || client+=(SCCACHE_BASEDIRS_GIT_ROOT=1)
  [ -z "$open" ] || client+=(SCCACHE_BASEDIRS_VERBATIM_ENV_DEPS=)
  for n in 1 2; do
    w=$M/wt$n t=$M/t$n
    [ "$where" = out ] || t=$w/target-m
    rm -rf "$t"
    own=()
    [ "$way" != own ] || own=(SCCACHE_BASEDIRS="$w")
    said=$(cd "$w/probe" && env "${client[@]}" "${own[@]}" cargo run -q --config "build.target-dir='$t'")
    while read -r what path; do
      case "$what:$path" in
        outdir:"$t"/* | manifest:"$w"/* | include:"$w"/*) echo "PROBE $label, worktree $n, $what: its own" ;;
        *) echo "PROBE $label, worktree $n, $what: WRONG, it prints $path" ;;
      esac
    done <<<"$said"
  done
  echo "PROBE $label: $(stats "$v" | jq -r '"\(.stats.cache_hits.counts.Rust // 0) hits, \(.stats.cache_misses.counts.Rust // 0) misses"')"
  stop
  rm -rf "$M/t1" "$M/t2" "$W1/target-m" "$W2/target-m"
}
probe "0.22 list (today)" 22 list "$L12" out
probe "0.22, each compile names its own worktree" 22 own "$W1" out
probe "0.23 list" 23 list "$L12" out
probe "0.23 variable, outside" 23 root - out
probe "0.23 variable, inside" 23 root - in
probe "0.23 variable, inside, nothing verbatim (control, has to be wrong)" 23 root - in open
probe "0.22 list, nothing verbatim (control, has to be wrong)" 22 list "$L12" out open
echo "load at the end $(cut -d' ' -f1-3 /proc/loadavg); servers' logs: $(grep -ci 'error\|panic' "$M"/server-*.log | tr '\n' ' ')"
cd / && stop && rm -rf "$M"
echo DONE
