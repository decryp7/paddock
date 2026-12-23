#!/usr/bin/env bash
# ci.sh <step>: the steps of .gitea/workflows/gpui-trial-win.yml, in Git bash on the Windows runner.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

rust=$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' ../../rust-toolchain.toml)
target=x86_64-pc-windows-msvc
built="${CARGO_HOME:-}-target"
exe="$built/release/paddock-trial.exe"

not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }

# A dispatch with only_update=true runs the steps update proof 2 needs and ends the others at once, as skipped (never as a pass).
case "${1:-}" in
  tests|seeds|start|program)
    if [ "${ONLY_UPDATE:-}" = true ]; then
      echo "::notice::$1 is skipped: this run is only update proof 2"
      [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1: skipped (run limited to update proof 2)" >> "$GITHUB_STEP_SUMMARY"
      exit 0
    fi ;;
esac

case "${1:-}" in
  prepare)
    command -v rustup > /dev/null || not_measured "rustup is not on this runner; this job installs nothing"
    toolchains=$(rustup toolchain list)
    grep -q "^$rust-$target" <<< "$toolchains" || not_measured "Rust $rust for $target is not on this runner; this job installs nothing"
    temp=$(cygpath -m "$RUNNER_TEMP")
    free=$(df -k --output=avail "$temp" | tail -1 | awk '{ print int($1 / 1048576) }')
    [ "$free" -ge 15 ] || not_measured "only $free GB are free on the runner's disk; the build needs about 10"
    # Crates and build folder go into the job's own folder; the runner's cargo folder is neither read nor changed. The build folder is
    # set in a configuration file, not in a variable, as everywhere in Paddock.
    mkdir -p "$temp/cargo"
    printf '[build]\ntarget-dir = "%s"\n' "$temp/cargo-target" > "$temp/cargo/config.toml"
    {
      echo "CARGO_HOME=$temp/cargo"
      # Named here, rustup does not look into rust-toolchain.toml, which would make it install the parts named there.
      echo "RUSTUP_TOOLCHAIN=$rust"
      echo "RUSTUP_AUTO_INSTALL=0"
      echo "GPUI_SHADERS_DIR=$(cygpath -m "$PWD/windows")"
    } >> "$GITHUB_ENV"
    say "Rust $rust, $free GB free, $(nproc) processors"
    ;;

  crates)
    cargo fetch --locked --manifest-path app/Cargo.toml --target $target
    say "crates: $(du -sm "$CARGO_HOME/registry/cache" | cut -f1) MB downloaded"
    ;;

  shaders)
    (cd windows && cmd //d //c shaders.cmd) || not_measured "the shaders were not compiled; the reason is above"
    count=0
    for f in windows/*.cso; do
      [ "$(head -c 4 "$f")" = DXBC ] || { echo "::error::$f is not a compiled shader"; exit 1; }
      count=$((count + 1))
    done
    [ $count -eq 16 ] || { echo "::error::$count of 16 shaders"; exit 1; }
    say "16 shaders compiled"
    ;;

  program)
    cargo build --release --locked --offline --manifest-path app/Cargo.toml
    # A PC without the Visual C++ runtime could not start it.
    if grep -qa VCRUNTIME140 "$exe"; then echo "::error::the program needs the Visual C++ runtime"; exit 1; fi
    folder="windows/out/Paddock trial for Windows"
    mkdir -p "$folder"
    cp "$exe" "windows/Read me.txt" app/assets/OFL-*.txt "$folder/"
    powershell -NoProfile -NonInteractive -Command "\$ErrorActionPreference = 'Stop'; Compress-Archive -Path '$folder' -DestinationPath '$folder.zip'"
    say "program: $(du -m "$exe" | cut -f1) MB, zip: $(du -m "$folder.zip" | cut -f1) MB"
    ;;

  tests)
    failed=0
    log="$RUNNER_TEMP/tests.log"
    run() { # run <name> <least number of tests> <arguments of cargo test>
      local name=$1 least=$2 rc=0 passed
      shift 2
      cargo test --locked --offline --no-fail-fast --manifest-path app/Cargo.toml "$@" 2>&1 | tee "$log" || rc=$?
      passed=$(sed -n 's/^test result:.* \([0-9]*\) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
      say "$name: $passed passed, exit $rc"
      sed -n 's/^test \(.*\) \.\.\. FAILED.*/failed: \1/p' "$log" | while read -r l; do say "$l"; done
      if [ $rc -ne 0 ]; then
        failed=1
      elif [ "$passed" -lt "$least" ]; then
        echo "::error::NOT MEASURED: $name ran $passed tests, at least $least were expected"
        failed=1
      fi
    }
    run "unit and window tests" 60 --features test-support --lib --test ui
    run "leak tests" 4 --features leak-detection --test ui leaks
    echo "::warning::NOT MEASURED: pictures and frame times. GPUI 0.3.0 draws without a window only on macOS and Linux."
    say "pictures and frame times: NOT MEASURED, GPUI 0.3.0 draws without a window only on macOS and Linux"
    exit $failed
    ;;

  seeds)
    # The window tests 200 times, each with another seed (the way T/runs.sh does it on the Mac).
    bin=$(cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test ui --no-run --message-format=json 2> /dev/null \
      | node -e 'let t="";process.stdin.on("data",d=>t+=d).on("end",()=>{for(const l of t.split("\n")){try{const m=JSON.parse(l);if(m.executable&&m.target?.name==="ui")console.log(m.executable)}catch{}}})' | tail -1)
    bin=$(cygpath -u "$bin" 2> /dev/null || echo "$bin")
    [ -x "$bin" ] || not_measured "the window tests' program was not found"
    red=0; began=$SECONDS
    for s in $(seq 1 200); do
      SEED=$s ITERATIONS=1 "$bin" --test-threads 4 > "$RUNNER_TEMP/seed-$s.txt" 2>&1 || { red=$((red + 1)); echo "red at seed $s"; tail -20 "$RUNNER_TEMP/seed-$s.txt"; }
    done
    say "window tests, 200 runs with seeds 1 to 200: red $red, $((SECONDS - began)) s"
    [ $red -eq 0 ]
    ;;

  start)
    # The runner is a service without a desktop, so this says whether the program starts there, not whether it looks right. Never red:
    # no desktop and a fault cannot be told apart here. Only the program started here is ended.
    data="$(cygpath -m "$RUNNER_TEMP")/first-start"
    "$exe" --data "$data" &
    program=$!
    seen=
    for _ in $(seq 60); do
      seen=$(grep -m1 -E 'graphics adapter:|did not open|panicked' "$data/trial.log" 2> /dev/null || true)
      [ -z "$seen" ] || break
      kill -0 $program 2> /dev/null || break
      sleep 1
    done
    kill $program 2> /dev/null || true
    wait $program 2> /dev/null || true
    cat "$data/trial.log" || true
    case "$seen" in
      *"graphics adapter:"*) say "first start: the window opened; ${seen#*graphics adapter: }" ;;
      *) echo "::warning::NOT MEASURED: the program did not open its window in the runner's service session: ${seen:-no line about it in 60 s}"
         say "first start: NOT MEASURED (${seen:-no line about a window in 60 s})" ;;
    esac
    ;;

  update-build) ( cd ../.. && bash spikes/gpui-trial/update/windows-proof.sh build ) ;;
  update-run) ( cd ../.. && bash spikes/gpui-trial/update/windows-proof.sh run ) ;;
  update-clean) ( cd ../.. && bash spikes/gpui-trial/update/windows-proof.sh clean ) ;;

  *) echo "usage: ci.sh prepare|crates|shaders|program|tests|start|update-build|update-run|update-clean"; exit 2 ;;
esac
