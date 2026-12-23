#!/usr/bin/env bash
# windows-proof.sh: proof 2 on the Windows runner (Git bash). The old Tauri demo is built with the old-side patch (this checkout only),
# installed for the runner's own user (installMode currentUser), updated by its own updater from a file server on 127.0.0.1 to the trial
# program packed in the installer.nsi that Tauri rendered for the old build (only the files change), then uninstalled; the last step
# removes whatever is left and shows that the folder and the registry entry are gone. Throwaway key made here. Written 23 December, first run.
set -uo pipefail
root=$(pwd)
u="$root/spikes/gpui-trial/update"
temp=$(cygpath -m "$RUNNER_TEMP")
work="$temp/update"
target="$(cygpath -u "$temp")/cargo-target"
tools="$target/.tauri"
id=net.decryptology.paddock-shell-demo
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }
not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
uninstall_key='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall'
entries() { reg query "$uninstall_key" /s /f "Paddock Shell Demo" 2> /dev/null | grep -c 'DisplayName' || true; }
site() { echo "$LOCALAPPDATA/Paddock Shell Demo"; }

case "${1:?build, run or clean}" in
build)
  mkdir -p "$work/key" "$work/new"
  git apply "$u/old-side.patch" || not_measured "the old-side patch does not apply"
  npm ci --workspace ui --workspace apps/shell-demo --no-audit --no-fund --prefer-offline > "$work/npm.log" 2>&1 || { tail -5 "$work/npm.log"; not_measured "npm ci failed"; }
  ( cd apps/shell-demo && TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx tauri signer generate --ci --force --write-keys "$work/key/k" > "$work/keygen.log" 2>&1 ) || { tail -3 "$work/keygen.log"; not_measured "no key pair"; }
  node -e 'const fs=require("fs"),f=process.argv[1],c=JSON.parse(fs.readFileSync(f,"utf8"));c.plugins.updater.pubkey=fs.readFileSync(process.argv[2],"utf8").trim();fs.writeFileSync(f,JSON.stringify(c,null,2))' \
    apps/shell-demo/src-tauri/tauri.conf.json "$work/key/k.pub"
  export TAURI_SIGNING_PRIVATE_KEY="$(cat "$work/key/k")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
  node conformance/ci/tauri-tools.mjs install --bundles nsis --src-tauri apps/shell-demo/src-tauri > "$work/tools.log" 2>&1 || { tail -5 "$work/tools.log"; not_measured "the pinned NSIS tools were not installed"; }
  ( cd apps/shell-demo && npx tauri build --bundles nsis --config '{"bundle":{"useLocalToolsDir":true}}' ) > "$work/tauri.log" 2>&1 || { tail -20 "$work/tauri.log"; not_measured "the old program did not build"; }
  set -- "$target"/release/bundle/nsis/*-setup.exe; old=$1
  cp "$old" "$work/old-setup.exe"
  nsi=$(find "$target/release/nsis" -name installer.nsi -print -quit)
  [ -f "$nsi" ] || not_measured "Tauri left no installer.nsi"
  cp "$nsi" "$work/installer.old.nsi"
  say "old installer: $(basename "$old"), $(du -k "$old" | cut -f1) KB; installer.nsi lines: $(wc -l < "$nsi")"
  # The lines of the script that name files and the version, for the log (what is changed is only these).
  grep -m40 -nE '^!define (VERSION|MAINBINARYSRCPATH|MAINBINARYNAME|OUTFILE|INSTALLMODE|PRODUCTNAME|BUNDLEID)|^ *File ' "$nsi" | cut -c1-200
  # The new program in that script: the main binary is the trial's, no sidecar and no resource of the old program is listed.
  TRIAL_DATA_ID=$id cargo build --release --locked --offline --manifest-path spikes/gpui-trial/app/Cargo.toml > "$work/new-build.log" 2>&1 || { tail -5 "$work/new-build.log"; not_measured "the new program did not build"; }
  new_exe=$(cygpath -w "$target/release/paddock-trial.exe")
  dir=$(dirname "$nsi")
  cp "$nsi" "$dir/installer.new.nsi"
  sed -i -e 's|^!define VERSION ".*"|!define VERSION "0.2.0"|' \
         -e "s|^!define MAINBINARYSRCPATH \".*\"|!define MAINBINARYSRCPATH \"${new_exe//\\/\\\\}\"|" \
         -e '/^ *File .*binaries.*agent/d' "$dir/installer.new.nsi"
  diff -u "$nsi" "$dir/installer.new.nsi" > "$work/installer.diff" || true
  say "installer.nsi changed: $(grep -c '^[-+][^-+]' "$work/installer.diff") lines (diff kept in the artifact)"
  ( cd "$dir" && "$tools/NSIS/makensis.exe" -INPUTCHARSET UTF8 -V3 installer.new.nsi ) > "$work/makensis.log" 2>&1 || { tail -15 "$work/makensis.log"; not_measured "makensis did not build the new installer"; }
  set -- "$dir"/*.exe; new_setup=$1
  cp "$new_setup" "$work/new/Paddock Shell Demo_0.2.0_x64-setup.exe"
  ( cd apps/shell-demo && env -u TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx --no-install tauri signer sign --private-key-path "$work/key/k" "$work/new/Paddock Shell Demo_0.2.0_x64-setup.exe" > /dev/null ) || not_measured "signing failed"
  echo "Paddock trial 0.2.0 (throwaway proof)" > "$work/new/NOTES.md"
  bash "$u/make-latest.sh" "$work/new" 0.2.0 8099 || not_measured "latest.json was not written"
  mkdir -p "$work/srv/files"; cp "$work/new/"*.exe "$work/new/"*.sig "$work/srv/files/"; cp "$work/new/latest.json" "$work/srv/latest.json"
  mkdir -p "$root/spikes/gpui-trial/windows/out-update"; cp "$work/installer.diff" "$work/installer.old.nsi" "$work/makensis.log" "$root/spikes/gpui-trial/windows/out-update/" 2> /dev/null || true
  say "new installer: $(ls "$work/new" | tr '\n' ' ')"
  ;;
run)
  [ -f "$work/old-setup.exe" ] || not_measured "build made no old installer"
  fail=0
  check() { if eval "$2"; then say "ok: $1"; else say "FAIL: $1"; fail=1; fi; }
  node "$u/server.mjs" "$work/srv" 8099 "$work/server.log" > "$work/server.out" 2>&1 < /dev/null & server=$!
  stop_server() { wp=$(cat "/proc/$server/winpid" 2> /dev/null); [ -z "$wp" ] || taskkill //F //PID "$wp" > /dev/null 2>&1; kill $server 2> /dev/null; }
  data="${APPDATA:?}/$id"; rm -rf "${data:?}"
  say "installing the old program silently"
  timeout 240 "$work/old-setup.exe" /S > "$work/install-old.log" 2>&1 < /dev/null; say "old installer ended with exit code $?"
  check "the old program is installed for this user" '[ -d "$(site)" ]'
  say "uninstall entries after the old install: $(entries)"
  mkdir -p "$data"; echo "changed on the old version" > "$data/canary.txt"
  main=""; for f in "$(site)"/*.exe; do case "$f" in *ninstall*) ;; *) main=$f; break ;; esac; done
  say "starting the old program: $main --update-now"
  "$main" --update-now > "$work/old-run.log" 2>&1 < /dev/null &
  for _ in $(seq 240); do [ -s "$data/trial.log" ] && break; sleep 1; done
  sleep 3
  check "the new program wrote its first line" '[ -s "$data/trial.log" ]'
  check "the changed setting's file is still in the same data folder" '[ -f "$data/canary.txt" ]'
  check "exactly one uninstall entry" '[ "$(entries)" = 1 ]'
  say "files of the program folder: $(ls "$(site)" | tr '\n' ' ')"
  check "no file of the old version stays (no old agent or resources)" '[ -z "$(ls "$(site)" | grep -i "agent")" ]'
  say "the old program's log, last lines: $(tail -n 6 "$work/old-run.log" | tr '\n' '|' | cut -c1-600)"
  say "feed requests: $(tr '\n' '|' < "$work/server.log" 2> /dev/null | cut -c1-500)"
  say "the old program's lines about the update: $(grep -m20 -iE 'update|signature|install|failed|panick' "$work/old-run.log" 2> /dev/null | tr '\n' '|' | cut -c1-900)"
  stop_server
  exit $fail
  ;;
clean)
  # Whatever the run left: the program started from the folder, the uninstaller, the folder and the entry; then show that they are gone.
  taskkill //F //IM paddock-trial.exe > /dev/null 2>&1 || true
  taskkill //F //IM shell-demo.exe > /dev/null 2>&1 || true
  [ -f "$(site)/uninstall.exe" ] && "$(site)/uninstall.exe" /S > /dev/null 2>&1
  sleep 5
  say "after uninstall: folder $([ -d "$(site)" ] && echo "STILL THERE" || echo gone), uninstall entries: $(entries)"
  folder=$(site); [ -d "$folder" ] && rm -rf "${folder:?}"
  rm -rf "${APPDATA:?}/$id"
  [ "$(entries)" = 0 ] || say "FAIL: an uninstall entry is left"
  ;;
esac
