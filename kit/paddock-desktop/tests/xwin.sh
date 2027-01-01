#!/usr/bin/env bash
# Measurement for roadmap 2062, never lands. Started only by tests/xwin.rs in a container of CI. Everything lies in $own and goes at the end.
set -uo pipefail
root=$(cd "$(dirname "$0")/../../.." && pwd); own=$RUNNER_TEMP/xwin-trial; T=x86_64-pc-windows-msvc; red=0
# What nextest and the job set for themselves. The compile cache is one of our own: nothing of this goes to the shared one.
unset CARGO RUSTC_WRAPPER "${!CARGO_PKG_@}" "${!CARGO_MANIFEST_@}" "${!SCCACHE_@}"
export XWIN_ARCH=x86_64 XWIN_SDK_VERSION=10.0.26100 XWIN_CRT_VERSION=14.44.17.14 XWIN_CACHE_DIR=$own/files PATH=$own/bin:$PATH
# No end by itself after ten quiet minutes: its numbers would begin anew.
export SCCACHE_DIR=$own/cache SCCACHE_SERVER_PORT=4399 SCCACHE_IDLE_TIMEOUT=0
trap 'sccache --stop-server >/dev/null 2>&1; rm -rf "$own"' EXIT
stop() { echo "RESULT not measured: $*"; exit 1; }

mkdir -p "$own/bin"; df -h "$own"
case "$(realpath "$own")" in /sccache/*) stop "$own lies in the folder that all jobs share";; esac
# What came over the network so far, in MB, all cards together.
net() { awk 'NR > 2 { sub(/^.*:/, ""); sum += $1 } END { printf "%d", sum / 1000000 }' /proc/net/dev; }
echo "RESULT in the image: $(command -v clang || echo "no clang"), $(command -v llvm-rc || echo "no llvm-rc")"
{ apt-get update -q && apt-get install -yq --no-install-recommends clang llvm; } || stop "no clang"
echo "RESULT clang: $(clang --version | head -n 1)"; command -v llvm-rc || ls /usr/lib/llvm-*/bin/llvm-rc || echo "RESULT no llvm-rc"
bash "$root/ci-image/fetch-verified.sh" \
  https://github.com/rust-cross/cargo-xwin/releases/download/v0.23.1/cargo-xwin-v0.23.1.x86_64-unknown-linux-musl.tar.gz \
  c492c6dfb7e5ac0eee586b796e0fc950ba13077e7f0bbb046f445d71790d5360 "$own/x.tgz" || stop "no cargo-xwin"
tar -xzf "$own/x.tgz" -C "$own/bin" || stop "cargo-xwin can't be unpacked"
(cd "$root" && rustup target add "$T") || stop "no Rust target"
from=$SECONDS; before=$(net); (cd "$root" && cargo xwin cache xwin) || stop "Microsoft's files can't be had"
echo "RESULT Microsoft's files: $((SECONDS - from)) s, $(du -sh "$own/files" | cut -f1) on the disk, $(($(net) - before)) MB fetched"

# run <name> <command...>: its time and exit code.
run() {
  local name=$1 from=$SECONDS rc=0; shift
  "$@" || rc=$?
  echo "RESULT $name: exit $rc, $((SECONDS - from)) s"; [ "$rc" = 0 ] || red=1
  return "$rc"
}
# lint <folder> <flags...>: Clippy for Windows, as the push check starts it.
lint() {
  local ws=$1; shift
  (cd "$root/$ws" && cargo xwin clippy --config "build.target-dir='$own/build'" --target "$T" --workspace --all-targets "$@" --locked -- -D warnings)
}
look() { (cd "$root" && ./dev check dropped-errors "$@" --windows --target-dir "$own/look"); }
clean() { rm -rf "$own/build" "$own/look"; sccache --zero-stats >/dev/null; }
# twice <name> <command...>: with what the cache has by then, and again from a new build folder with a full one, as a job of CI sees it.
twice() {
  local name=$1; shift; clean
  if run "$name, first" "$@"; then
    sccache --show-stats; clean; run "$name, warm" "$@"; sccache --show-stats
  else
    clean; RUSTC_WRAPPER='' run "$name, without sccache" "$@"
  fi
}

# control <file> <folder> <flags...>: a fault that only Windows' code has, in the build folder of the green look before it. It has to be red, by its name.
control() {
  local file=$root/$1 rc=0; shift
  cp "$file" "$own/keep"
  printf '\n#[cfg(windows)]\nuse std::collections::BTreeMap as PlantedForTheTrial;\n' >> "$file"
  lint "$@" > "$own/control.txt" 2>&1 || rc=$?
  cp "$own/keep" "$file"
  tail -n 15 "$own/control.txt"
  if [ "$rc" != 0 ] && grep -q 'unused import.*PlantedForTheTrial' "$own/control.txt"; then
    echo "RESULT control of $1: seen"
  else
    red=1; echo "RESULT control of $1: NOT seen, exit $rc"
  fi
}

export RUSTC_WRAPPER=sccache
sccache --start-server || stop "no sccache server"
twice "tool" lint tools/paddock-dev
control tools/paddock-dev/src/lib.rs tools/paddock-dev
twice "look at the tool" look --tool
twice "kit" lint kit --all-features
control kit/paddock-desktop/src/lib.rs kit --all-features
run "kit, default features, same folder" lint kit
twice "look at the kit" look --kit
twice "dyno" lint apps/dyno
control apps/dyno/crates/dyno-core/src/lib.rs apps/dyno
twice "look at crates" look
twice "crates" lint crates --all-features
control crates/paddock-proc/src/lib.rs crates --all-features
df -h "$own"

exit "$red"
