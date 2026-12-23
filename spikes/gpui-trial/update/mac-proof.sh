#!/usr/bin/env bash
# mac-proof.sh <build|run|clean>: proof 2 on the Mac runner (a CI job: HOME is a folder of this job, nothing of the user's apps, settings
# or keychain is read). The old Tauri demo is built with the old-side patch (this checkout only) and a key pair made here, started from
# the job's folder with `--update-now` against a file server on 127.0.0.1, and replaced by the trial program (0.2.0) packed as the
# demo's .app. Everything is removed in `clean`, which runs on failure too. If the updater asks for more (a password, a copy into
# /Applications) the run stops and says so. Written 23 December, first run.
set -uo pipefail
root=$(pwd)
u="$root/spikes/gpui-trial/update"
work="${RUNNER_TEMP:?}/gpui-trial-mac"
id=net.decryptology.paddock-shell-demo
target="$work/target"
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }
not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
case "${1:?build, run or clean}" in
build)
  mkdir -p "$work/key" "$work/new" "$work/cargo"
  printf '[build]\ntarget-dir = "%s"\n' "$target" > "$work/cargo/config.toml"
  export CARGO_HOME="$work/cargo"
  git apply "$u/old-side.patch" || not_measured "the old-side patch does not apply"
  npm ci --workspace ui --workspace apps/shell-demo --no-audit --no-fund --prefer-offline > "$work/npm.log" 2>&1 || { tail -5 "$work/npm.log"; not_measured "npm ci failed"; }
  ( cd apps/shell-demo && TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx tauri signer generate --ci --force --write-keys "$work/key/k" > "$work/keygen.log" 2>&1 ) || { tail -3 "$work/keygen.log"; not_measured "no key pair"; }
  node -e 'const fs=require("fs"),f=process.argv[1],c=JSON.parse(fs.readFileSync(f,"utf8"));c.plugins.updater.pubkey=fs.readFileSync(process.argv[2],"utf8").trim();fs.writeFileSync(f,JSON.stringify(c,null,2))' \
    apps/shell-demo/src-tauri/tauri.conf.json "$work/key/k.pub"
  export TAURI_SIGNING_PRIVATE_KEY="$(cat "$work/key/k")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
  # The installer behind the updater (PluginInstaller) verifies with the key compiled in, as a release build has it from the CI secret.
  export TAURI_UPDATER_PUBKEY="$(tr -d '\n' < "$work/key/k.pub")"
  ( cd apps/shell-demo && npx tauri build --bundles app ) > "$work/tauri.log" 2>&1 || { tail -20 "$work/tauri.log"; not_measured "the old program did not build"; }
  mkdir -p "$work/old"; cp -R "$target/release/bundle/macos/Paddock Shell Demo.app" "$work/old/"
  say "old app: $(ls "$work/old/Paddock Shell Demo.app/Contents/MacOS" | tr '\n' ' ')"
  TRIAL_DATA_ID=$id cargo build --release --locked --manifest-path spikes/gpui-trial/app/Cargo.toml > "$work/new-build.log" 2>&1 || { tail -5 "$work/new-build.log"; not_measured "the new program did not build"; }
  KEY="$work/key/k" bash "$u/new-mac.sh" "$target/release/paddock-trial" "$work/new" || not_measured "the new .app was not packed"
  rm -rf "$work/new/Paddock Shell Demo.app"
  echo "Paddock trial 0.2.0 (throwaway proof)" > "$work/new/NOTES.md"
  bash "$u/make-latest.sh" "$work/new" 0.2.0 8099 || not_measured "latest.json was not written"
  mkdir -p "$work/srv/files"; cp "$work/new/"*.tar.gz "$work/new/"*.sig "$work/srv/files/"; cp "$work/new/latest.json" "$work/srv/latest.json"
  say "new side: $(ls "$work/new" | tr '\n' ' ')"
  ;;
run)
  [ -d "$work/old/Paddock Shell Demo.app" ] || not_measured "build made no old app"
  fail=0
  check() { if eval "$2"; then say "ok: $1"; else say "FAIL: $1"; fail=1; fi; }
  export HOME="$work/home"; rm -rf "${HOME:?}"; mkdir -p "$HOME"
  data="$HOME/Library/Application Support/$id"
  app="$work/apps/Paddock Shell Demo.app"
  mkdir -p "$work/apps"; cp -R "$work/old/Paddock Shell Demo.app" "$app"
  node "$u/server.mjs" "$work/srv" 8099 "$work/server.log" & server=$!
  mkdir -p "$data"; echo "changed on the old version" > "$data/canary.txt"
  exe=$(/usr/libexec/PlistBuddy -c 'Print :CFBundleExecutable' "$app/Contents/Info.plist")
  "$app/Contents/MacOS/$exe" --update-now > "$work/old-run.log" 2>&1 &
  for _ in $(seq 240); do [ -s "$data/trial.log" ] && break; sleep 1; done
  sleep 3
  check "the new program wrote its first line" '[ -s "$data/trial.log" ]'
  check "the changed setting's file is still in the same data folder" '[ -f "$data/canary.txt" ]'
  check "the app's version is 0.2.0" '[ "$(/usr/libexec/PlistBuddy -c "Print :CFBundleShortVersionString" "$app/Contents/Info.plist")" = 0.2.0 ]'
  check "no file of the old version stays (no old sidecar)" '[ ! -e "$app/Contents/MacOS/shell-demo-agent" ]'
  say "files of the new app: $(ls "$app/Contents/MacOS" | tr '\n' ' ')"
  say "the old program's log, last lines: $(tail -n 6 "$work/old-run.log" | tr '\n' '|' | cut -c1-600)"
  kill $server 2> /dev/null
  exit $fail
  ;;
clean)
  # Only what runs from this job's own folder: the old and the new program (the updater starts the new one itself).
  pkill -f "$work/apps/" 2> /dev/null || true
  sleep 2
  rm -rf "${work:?}"
  say "cleaned: $([ -e "$work" ] && echo "STILL THERE" || echo "the job's folder is gone")"
  ;;
esac
