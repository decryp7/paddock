#!/usr/bin/env bash
# ci.sh <step>: the steps of .gitea/workflows/gpui-trial-linux.yml, in the paddock-ci container on the Linux runner.
# Nothing is kept: crates, build folder and every file of a test are below the job's temp folder; the packages are installed in the
# container and go with it. No screen: the processor draws (Mesa lavapipe), so this shows that it works, not how fast.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."

rust=$(sed -n 's/^channel *= *"\(.*\)".*/\1/p' ../../rust-toolchain.toml)
work="${RUNNER_TEMP:-/tmp}/gpui-trial"
exe="$work/target/debug/paddock-trial"

# The first run of a push is the short one (build, unit tests, one start under X11 and Wayland); the long steps wait for a push that sets
# `linux/stage.txt` to `second`, which is made in a gap between landings (coordinator, 23 December).
stage=$(tr -d '[:space:]' < linux/stage.txt 2> /dev/null || echo first)
second_only() { # second_only <step>: ends the step as skipped, never as a pass, in the first run
  [ "$stage" = second ] && return 0
  echo "::notice::$1 is not run in the first run (stage: $stage); it is NOT MEASURED until the second run"
  [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1: NOT MEASURED in the first run" >> "$GITHUB_STEP_SUMMARY"
  exit 0
}
not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }

# A dispatch with only_update=true runs the steps update proof 2 needs and ends every other step at once, as skipped (never as a pass).
case "${1:-}" in
  prepare|packages|deny|crates|build|update-build|update-run|update-depends) ;;
  *) if [ "${ONLY_UPDATE:-}" = true ]; then
       echo "::notice::$1 is skipped: this run is only update proof 2"
       [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1: skipped (run limited to update proof 2)" >> "$GITHUB_STEP_SUMMARY"
       exit 0
     fi ;;
esac

case "${1:-}" in
  prepare)
    command -v rustup > /dev/null || not_measured "rustup is not in this container; this job installs no toolchain"
    toolchains=$(rustup toolchain list)
    grep -q "^$rust-" <<< "$toolchains" || not_measured "Rust $rust is not in this container; this job installs no toolchain"
    mkdir -p "$work/cargo"
    printf '[build]\ntarget-dir = "%s"\n' "$work/target" > "$work/cargo/config.toml"
    {
      echo "CARGO_HOME=$work/cargo"
      echo "RUSTUP_TOOLCHAIN=$rust"
      echo "RUSTUP_AUTO_INSTALL=0"
    } >> "$GITHUB_ENV"
    say "Rust $rust, $(df -k --output=avail "$work" | tail -1 | awk '{ print int($1 / 1048576) }') GB free, $(nproc) processors, $(. /etc/os-release && echo "$PRETTY_NAME")"
    ;;

  packages)
    # Ubuntu's own server; the packages stay in this container.
    sudo=""; [ "$(id -u)" = 0 ] || sudo=sudo
    $sudo apt-get update -qq
    $sudo env DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends \
      libxkbcommon-x11-dev libxkbcommon-dev libvulkan1 mesa-vulkan-drivers weston xvfb dbus libgl1 libegl1 > "$work/apt.log" 2>&1 \
      || { tail -20 "$work/apt.log"; not_measured "the packages did not install; the reason is above"; }
    say "packages: $(dpkg -l libxkbcommon-x11-dev libvulkan1 mesa-vulkan-drivers weston xvfb 2> /dev/null | awk '/^ii/ { print $2 "=" $3 }' | tr '\n' ' ')"
    ;;

  deny)
    cargo deny --manifest-path app/Cargo.toml check bans licenses sources 2>&1 | tail -5
    ;;

  crates)
    cargo fetch --locked --manifest-path app/Cargo.toml --target x86_64-unknown-linux-gnu
    say "crates: $(du -sm "$CARGO_HOME/registry/cache" | cut -f1) MB downloaded"
    ;;

  build)
    cargo build --locked --offline --manifest-path app/Cargo.toml --bin paddock-trial 2>&1 | tail -40
    say "program: $(du -m "$exe" | cut -f1) MB (debug)"
    ;;

  tests)
    failed=0
    log="$work/tests.log"
    run() { # run <name> <least number of tests> <arguments of cargo test>
      local name=$1 least=$2 rc=0 passed
      shift 2
      cargo test --locked --offline --no-fail-fast --manifest-path app/Cargo.toml "$@" 2>&1 | tee "$log" || rc=${PIPESTATUS[0]}
      passed=$(sed -n 's/^test result:.* \([0-9]*\) passed.*/\1/p' "$log" | awk '{ n += $1 } END { print n + 0 }')
      say "$name: $passed passed, exit $rc"
      sed -n 's/^test \(.*\) \.\.\. FAILED.*/failed: \1/p' "$log" | while read -r l; do say "$l"; done
      if [ "$rc" -ne 0 ]; then
        failed=1
      elif [ "$passed" -lt "$least" ]; then
        echo "::error::NOT MEASURED: $name ran $passed tests, at least $least were expected"
        failed=1
      fi
    }
    run "unit and window tests" 60 --features test-support --lib --test ui
    run "leak tests" 4 --features leak-detection --test ui leaks
    # The crash test has no harness and so no "test result" line: its exit code and the four lines it prints are the evidence.
    rc=0
    cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test crash 2>&1 | tee "$log" || rc=${PIPESTATUS[0]}
    kinds=$(grep -c '^\(view\|worker\|thread\|dialog\): report with message' "$log" || true)
    say "crash tests: $kinds of 4 kinds ended with a report and a told restart, exit $rc"
    if [ "$rc" -ne 0 ] || [ "$kinds" -ne 4 ]; then failed=1; fi
    exit $failed
    ;;

  seeds)
    second_only seeds
    if [ -f linux/seeds-done.txt ]; then
      say "seeds: not repeated in this run; $(tr -d '\n' < linux/seeds-done.txt)"
      exit 0
    fi
    # The window tests 200 times, each with another seed (the way T/runs.sh does it on the Mac).
    bin=$(cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test ui --no-run --message-format=json 2> /dev/null \
      | node -e 'let t="";process.stdin.on("data",d=>t+=d).on("end",()=>{for(const l of t.split("\n")){try{const m=JSON.parse(l);if(m.executable&&m.target?.name==="ui")console.log(m.executable)}catch{}}})' | tail -1)
    [ -x "$bin" ] || not_measured "the window tests' program was not found"
    red=0; began=$SECONDS
    for s in $(seq 1 200); do
      SEED=$s ITERATIONS=1 "$bin" --test-threads 4 > "$work/seed-$s.txt" 2>&1 || { red=$((red + 1)); echo "red at seed $s"; tail -20 "$work/seed-$s.txt"; }
    done
    say "window tests, 200 runs with seeds 1 to 200: red $red, $((SECONDS - began)) s"
    [ $red -eq 0 ]
    ;;

  pictures)
    second_only pictures
    # The shell's pictures drawn without a window (GPUI's headless renderer, Vulkan on the processor), stored apart from the macOS set.
    out="$work/pictures-linux"
    rm -rf "$out"
    # The planted fault first: a blank picture must turn the test red.
    if UPDATE_PICTURES=1 PICTURES_DIR="$work/pictures-plant" PICTURES_PLANT_BLANK=1 PICTURES=events \
      cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test picture > "$work/plant.log" 2>&1; then
      echo "::error::the planted blank picture did not turn the picture test red"; exit 1
    fi
    grep -q "was not drawn" "$work/plant.log" || { tail -30 "$work/plant.log"; not_measured "the planted run ended red for another reason"; }
    say "pictures: the planted blank picture turns the test red"
    UPDATE_PICTURES=1 PICTURES_DIR="$out" cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test picture -- --nocapture 2>&1 | tail -30
    count=$(ls "$out"/*.png | wc -l)
    say "pictures: $count Linux pictures stored in the job's folder (the macOS set is app/tests/pictures)"
    mkdir -p linux/out && rm -rf linux/out/pictures-linux linux/out/pictures-macos
    cp -r "$out" linux/out/pictures-linux
    cp -r app/tests/pictures linux/out/pictures-macos
    ;;

  x11)
    # Real program under an X11 server without a screen: window drawn (the server's own framebuffer is read), dialog, view out and back, quit.
    [ -x "$exe" ] || not_measured "the program was not built"
    command -v xvfb-run > /dev/null || not_measured "xvfb-run is not in this container"
    export exe work
    fb="$work/fb"; rm -rf "$fb"; mkdir -p "$fb"
    failed=0
    names=window; [ "$stage" = second ] && names="window dialogs popout"
    for name in $names; do
      FB="$fb" xvfb-run -a -s "-screen 0 1440x900x24 -fbdir $fb" bash linux/selftest.sh x11 "$name" || failed=1
    done
    mkdir -p linux/out
    cp "$work"/screen-x11.xwd linux/out/ 2> /dev/null || true
    exit $failed
    ;;

  wayland)
    # The same under weston without a screen (headless backend, pixman). What it draws cannot be read back here: the frames that came
    # from the compositor are the evidence, and the pixels are NOT MEASURED.
    [ -x "$exe" ] || not_measured "the program was not built"
    command -v weston > /dev/null || not_measured "weston is not in this container"
    export exe work
    failed=0
    names=window; [ "$stage" = second ] && names="window dialogs popout"
    for name in $names; do
      bash linux/weston.sh wayland "$name" || failed=1
    done
    say "wayland: what is on the compositor's screen is NOT MEASURED (no screenshot tool), the frames the compositor asked for are"
    if [ -f "$work/wayland-not-measured" ]; then
      echo "::warning::wayland: NOT MEASURED. The program was not run under Wayland: the headless compositor has no wl_seat (weston 13 offers --seat=NAME only, no fake seat)"
      say "wayland: NOT MEASURED ($(sort -u "$work/wayland-not-measured" | tr '\n' ' ')): this step is green only because nothing was measured"
    fi
    exit $failed
    ;;

  tray)
    second_only tray
    # The tray on a private session bus, with a stand-in host for it in the program's self-test (src/selftest_linux/host.rs).
    [ -x "$exe" ] || not_measured "the program was not built"
    command -v dbus-run-session > /dev/null || not_measured "dbus-run-session is not in this container"
    export exe work
    dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" bash linux/selftest.sh x11 tray
    ;;

  planted)
    second_only planted
    # Each new test goes red once, by a planted fault: the program's own self-tests, and the check that a screen was drawn.
    [ -x "$exe" ] || not_measured "the program was not built"
    export exe work TRIAL_STUCK_SECONDS=5
    failed=0
    for name in dialogs popout; do
      TRIAL_PLANT=$name EXPECT=fail xvfb-run -a -s "-screen 0 1440x900x24" bash linux/selftest.sh planted "$name" || failed=1
    done
    TRIAL_PLANT=tray EXPECT=fail dbus-run-session -- xvfb-run -a -s "-screen 0 1440x900x24" bash linux/selftest.sh planted tray || failed=1
    # The crash test with the report left out must go red.
    if CRASH_PLANT=no-report cargo test --locked --offline --manifest-path app/Cargo.toml --features test-support --test crash > "$work/crash-planted.log" 2>&1; then
      echo "::error::the crash test stayed green with its hook left out"; failed=1
    else
      say "planted: the crash test is red without the hook"
    fi
    # A screen with nothing drawn on it must be called blank: exit 1 of the reader, read while the server still runs (it removes its
    # framebuffer file when it ends, which made run 11759's control read a missing file and print "blank" for exit 6). Anything but 1 fails it.
    fb="$work/fb-blank"; rm -rf "$fb"; mkdir -p "$fb"
    rc=0
    xvfb-run -a -s "-screen 0 1440x900x24 -fbdir $fb" bash -c 'sleep 1; node "$1" "$2"' _ linux/xwd-drawn.mjs "$fb/Xvfb_screen0" || rc=$?
    case $rc in
      1) say "planted: a blank screen is called blank" ;;
      *) echo "::error::the blank-screen control gave exit $rc (1 is blank, 0 drawn, 6 not measured)"; failed=1 ;;
    esac
    exit $failed
    ;;

  update-build)
    # Proof 2 on Linux: the old Tauri demo (patched in this checkout only), the new program in its packages, signed with a key made here.
    second_only update-build
    [ -x "$exe" ] || not_measured "the program was not built"
    ( cd ../.. && work="$work" bash spikes/gpui-trial/update/linux-proof.sh build )
    ;;

  update-run)
    second_only update-run
    [ -d "$work/update/srv" ] || not_measured "update-build made nothing to run"
    ( cd ../.. && work="$work" bash spikes/gpui-trial/update/linux-proof.sh run )
    ;;

  update-depends)
    second_only update-depends
    ( cd ../.. && work="$work" bash spikes/gpui-trial/update/depends.sh ) ;;

  *) echo "usage: ci.sh prepare|packages|deny|crates|build|tests|seeds|pictures|x11|wayland|tray|planted|update-build|update-run|update-depends"; exit 2 ;;
esac
