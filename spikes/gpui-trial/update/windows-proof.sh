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
winps() { # winps <what>: the processes of this proof (pid, parent, name, command line), with the windows that have a title
  say "$1: processes (pid ppid name command line): $(powershell -NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { \$_.Name -match 'setup|nsis|nsu|msiexec|paddock|shell-demo|uninstall' } | ForEach-Object { \$_.ProcessId.ToString() + ' ' + \$_.ParentProcessId.ToString() + ' ' + \$_.Name + ' ' + \$_.CommandLine }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-1200)"
  say "$1: windows with a title: $(powershell -NoProfile -Command "Get-Process | Where-Object { \$_.MainWindowTitle } | ForEach-Object { \$_.ProcessName + ' / ' + \$_.MainWindowTitle }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-500)"
}
not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
uninstall_key='HKCU\Software\Microsoft\Windows\CurrentVersion\Uninstall'
entries() { # the uninstall entries of this program: HKCU and HKLM, 32-bit and 64-bit view (the count only; entry_keys prints them)
  n=0; for hive in HKCU HKLM; do for view in 32 64; do
    c=$(MSYS2_ARG_CONV_EXCL='*' reg query "$hive\\Software\\Microsoft\\Windows\\CurrentVersion\\Uninstall" /s /f "Paddock Shell Demo" /reg:$view 2> /dev/null | grep -c 'DisplayName') || c=0
    n=$((n + c))
  done; done; echo "$n"
}
entry_keys() { for hive in HKCU HKLM; do for view in 32 64; do MSYS2_ARG_CONV_EXCL='*' reg query "$hive\\Software" /s /f "Paddock Shell Demo" /reg:$view 2> /dev/null | grep -E '^HKEY' | sed "s|^|[$hive $view-bit] |"; done; done | tr '\n' '|' | cut -c1-900; }
watch() { powershell -NoProfile -ExecutionPolicy Bypass -File "$(cygpath -w "$u/winwatch.ps1")" "$(cygpath -w "$main")" "$1" 2>&1 | tr -d '\r' | cut -c1-400 | sed -n '1,60p' | while IFS= read -r line; do say "$line"; done; }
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
  # The installer behind the updater (PluginInstaller) verifies with the key compiled in, as a release build has it from the CI secret.
  export TAURI_UPDATER_PUBKEY="$(tr -d '\n' < "$work/key/k.pub")"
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
  ( cd apps/shell-demo && env -u TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx --no-install tauri signer sign --app-version 0.2.0 --private-key-path "$work/key/k" "$work/new/Paddock Shell Demo_0.2.0_x64-setup.exe" > /dev/null ) || not_measured "signing failed"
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
  # What the generated script does with /S (read in installer.nsi of the old build): installMode currentUser, RequestExecutionLevel user, so no
  # elevation prompt. Its WebView2 section, when neither HKLM nor HKCU names the runtime, DOWNLOADS the bootstrapper from go.microsoft.com
  # unless /UPDATE is given (`$UpdateMode <> 1`); a run on this runner must not download it, so the old program is installed with
  # `/S /UPDATE`, the flag the Tauri updater itself passes. /UPDATE also skips the "reinstall" page. The state is printed.
  wv=$(reg query 'HKLM\SOFTWARE\WOW6432Node\Microsoft\EdgeUpdate\Clients\{F3017226-FE2A-4295-8BDF-00C3A9A7E4C5}' //v pv 2> /dev/null | tr -s ' ' | tr '\n' ' ' | cut -c1-200)
  say "WebView2 runtime on this runner (HKLM): ${wv:-not found}"
  say "installing the old program silently with /S /UPDATE (no WebView2 download)"
  # Git bash turns an argument that starts with a slash into a path (/S became a drive, /UPDATE a path under Git): the setup then ran with
  # neither flag, as a window installer. MSYS2_ARG_CONV_EXCL='*' passes every argument as it is; the process's own command line is printed.
  MSYS2_ARG_CONV_EXCL='*' "$work/old-setup.exe" /S /UPDATE > "$work/install-old.log" 2>&1 < /dev/null & setup=$!
  sleep 3
  say "command line of the setup process: $(powershell -NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { \$_.Name -eq 'old-setup.exe' } | ForEach-Object { \$_.CommandLine }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-300)"
  for _ in $(seq 120); do [ -d "$(site)" ] && break; kill -0 $setup 2> /dev/null || break; sleep 1; done
  if kill -0 $setup 2> /dev/null; then
    say "the old installer is still running after waiting: folder $([ -d "$(site)" ] && echo present || echo absent)"
    say "setup processes (pid, parent, name): $(powershell -NoProfile -Command "Get-CimInstance Win32_Process | Where-Object { \$_.Name -match 'setup|nsis|nsu|msiexec|paddock|shell-demo|uninstall' } | ForEach-Object { \$_.ProcessId.ToString() + ' ' + \$_.ParentProcessId.ToString() + ' ' + \$_.Name }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-600)"
    say "processes with a window (name, title): $(powershell -NoProfile -Command "Get-Process | Where-Object { \$_.MainWindowTitle } | ForEach-Object { \$_.ProcessName + ' / ' + \$_.MainWindowTitle }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-600)"
    say "cpu seconds of the setup: $(powershell -NoProfile -Command "Get-Process | Where-Object { \$_.ProcessName -match 'old-setup' } | ForEach-Object { \$_.ProcessName + ' cpu ' + \$_.CPU + ' responding ' + \$_.Responding + ' threads ' + \$_.Threads.Count }" 2>&1 | tr -d '\r' | tr '\n' '|' | cut -c1-300)"
    say "newest in the temp folder: $(ls -t "$TEMP" 2> /dev/null | tr '\n' ' ' | cut -c1-400)"
    say "local app data: $(ls "$LOCALAPPDATA" 2> /dev/null | tr '\n' ' ' | cut -c1-500)"
    wp=$(cat "/proc/$setup/winpid" 2> /dev/null); [ -z "$wp" ] || taskkill //F //T //PID "$wp" > /dev/null 2>&1
  fi
  say "old installer done"
  check "the old program is installed for this user" '[ -d "$(site)" ]'
  say "uninstall entries after the old install: $(entries); keys: $(entry_keys)"
  mkdir -p "$data"; echo "changed on the old version" > "$data/canary.txt"
  main=""; for f in "$(site)"/*.exe; do case "$f" in *ninstall*) ;; *) main=$f; break ;; esac; done
  say "starting the old program: $main (PADDOCK_UPDATE_NOW=1 in its environment, no argument that a relaunch could carry)"
  PADDOCK_UPDATE_NOW=1 "$main" > "$work/old-run.log" 2>&1 < /dev/null &
  for i in $(seq 240); do
    [ -s "$data/trial.log" ] && break
    if [ "$i" = 8 ] || [ "$i" = 40 ]; then watch "after $i s"; fi
    sleep 1
  done
  sleep 3
  if [ ! -s "$data/trial.log" ]; then
    winps "after the wait for the new program"
    watch "after the wait for the new program"
    for f in "$(site)"/logs/*; do [ -f "$f" ] && say "log $f, errors and install lines: $(grep -iE 'install|update|fail|error' "$f" 2> /dev/null | tail -n 12 | cut -c1-260 | tr '\n' '|' | cut -c1-1800)"; done
  fi
  check "the new program wrote its first line" '[ -s "$data/trial.log" ]'
  check "the changed setting's file is still in the same data folder" '[ -f "$data/canary.txt" ]'
  say "uninstall entries now: $(entries); keys: $(entry_keys)"
  check "exactly one uninstall entry" '[ "$(entries)" = 1 ]'
  say "files of the program folder: $(ls "$(site)" | tr '\n' ' ')"
  check "no file of the old version stays (no old agent or resources)" '[ -z "$(ls "$(site)" | grep -i "agent")" ]'
  say "the old program's log, last lines: $(tail -n 6 "$work/old-run.log" | tr '\n' '|' | cut -c1-600)"
  for f in $(find "$APPDATA/$id" "$LOCALAPPDATA/$id" -maxdepth 2 -name updates.json 2> /dev/null); do say "updater record $f: $(tr '\n' ' ' < "$f" | cut -c1-600)"; done
  say "feed requests: $(tr '\n' '|' < "$work/server.log" 2> /dev/null | cut -c1-500)"
  say "the old program's lines about the update: $(grep -m20 -iE 'update|signature|install|failed|panick' "$work/old-run.log" 2> /dev/null | tr '\n' '|' | cut -c1-900)"
  stop_server
  exit $fail
  ;;
clean)
  # Whatever the run left: the program started from the folder, the uninstaller, the folder and the entry; then show that they are gone.
  taskkill //F //IM paddock-trial.exe > /dev/null 2>&1 || true
  taskkill //F //IM shell-demo.exe > /dev/null 2>&1 || true
  [ -f "$(site)/uninstall.exe" ] && MSYS2_ARG_CONV_EXCL='*' "$(site)/uninstall.exe" /S > /dev/null 2>&1
  sleep 5
  say "after uninstall: folder $([ -d "$(site)" ] && echo "STILL THERE" || echo gone), uninstall entries: $(entries)"
  folder=$(site); [ -d "$folder" ] && rm -rf "${folder:?}"
  rm -rf "${APPDATA:?}/$id"
  [ "$(entries)" = 0 ] || say "FAIL: an uninstall entry is left"
  ;;
esac
