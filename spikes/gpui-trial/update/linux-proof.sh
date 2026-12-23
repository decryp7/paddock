#!/usr/bin/env bash
# linux-proof.sh <build|run>: proof 2 on Linux, in the CI container (paddock-ci:v3). Everything here is a throwaway: the old Tauri demo
# (apps/shell-demo, with the old-side patch applied in this job's checkout only), a key pair made here, a file server on 127.0.0.1.
# No real key, no real feed. Written on 23 December, first run is the test of it.
#   build: old programs (without and with installer_kind("deb")), the new program (0.2.0) as deb (3 kinds) and AppImage, signed, latest.json
#   run:   the update runs (deb refuse, deb pass, AppImage pass)
set -uo pipefail
step=${1:?build or run}
root=$(pwd)
u="$root/spikes/gpui-trial/update"
work=${work:?}
out="$work/update"
say() { echo "$1"; [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "- $1" >> "$GITHUB_STEP_SUMMARY"; }
not_measured() { echo "::error::NOT MEASURED: $1"; exit 6; }
id=net.decryptology.paddock-shell-demo
case "$step" in
build)
  mkdir -p "$out/old-refuse" "$out/old-pass" "$out/new" "$out/key"
  git apply "$u/old-side.patch" || not_measured "the old-side patch does not apply to this checkout"
  say "old side: throwaway patch applied in this job's checkout ($(git diff --shortstat))"
  npm ci --workspace ui --workspace apps/shell-demo --no-audit --no-fund --prefer-offline > "$work/npm.log" 2>&1 || { tail -5 "$work/npm.log"; not_measured "npm ci failed"; }
  ( cd apps/shell-demo && TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx tauri signer generate --ci --force --write-keys "$out/key/k" > "$work/keygen.log" 2>&1 ) || { tail -3 "$work/keygen.log"; not_measured "no key pair"; }
  [ -s "$out/key/k" ] && [ -s "$out/key/k.pub" ] || not_measured "the key pair files are missing"
  node -e 'const fs=require("fs"),f=process.argv[1],c=JSON.parse(fs.readFileSync(f,"utf8"));c.plugins.updater.pubkey=fs.readFileSync(process.argv[2],"utf8").trim();fs.writeFileSync(f,JSON.stringify(c,null,2))' \
    apps/shell-demo/src-tauri/tauri.conf.json "$out/key/k.pub"
  export APPIMAGE_EXTRACT_AND_RUN=1  # no FUSE in a container
  export TAURI_SIGNING_PRIVATE_KEY="$(cat "$out/key/k")" TAURI_SIGNING_PRIVATE_KEY_PASSWORD=""
  # The installer behind the updater (PluginInstaller) verifies with the key compiled in, as a release build has it from the CI secret.
  export TAURI_UPDATER_PUBKEY="$(tr -d '\n' < "$out/key/k.pub")"
  # The bundler's tools, pinned and hash-checked, as CI does (no download of anything unpinned).
  node conformance/ci/tauri-tools.mjs install --bundles appimage --src-tauri apps/shell-demo/src-tauri > "$work/tools.log" 2>&1 || { tail -5 "$work/tools.log"; not_measured "the pinned bundler tools were not installed"; }
  target="$work/target"  # the one build folder of this job (ci.sh prepare wrote it into CARGO_HOME's config)
  tauri_build() { # tauri_build <bundles> <out folder> <installer kind or empty>
    rm -rf "$target/release/bundle"
    ( cd apps/shell-demo && DEMO_INSTALLER_KIND="$3" npx tauri build --bundles "$1" --config '{"bundle":{"useLocalToolsDir":true}}' ) > "$work/tauri-$2.log" 2>&1 \
      || { tail -15 "$work/tauri-$2.log"; not_measured "the old program ($2) did not build"; }
    find "$target/release/bundle" -type f \( -name '*.deb' -o -name '*.AppImage' \) -exec cp {} "$out/$2/" \;
    say "old program $2: $(ls "$out/$2" | tr '\n' ' ')"
  }
  tauri_build deb,appimage old-refuse ""
  tauri_build deb old-pass deb
  # The new program: the trial under the demo's data folder, then packed in the old packages' skeletons.
  TRIAL_DATA_ID=$id cargo build --locked --offline --manifest-path spikes/gpui-trial/app/Cargo.toml > "$work/new-build.log" 2>&1 || { tail -5 "$work/new-build.log"; not_measured "the new program did not build"; }
  program="$target/debug/paddock-trial"
  [ -x "$program" ] || not_measured "the new program's file was not found"
  set -- "$out/old-refuse"/*.deb; old_deb=$1
  bash "$u/new-deb.sh" "$program" "$old_deb" "$out/new/paddock-shell-demo_0.2.0_amd64.deb"
  DEPENDS="libc6, libxkbcommon-x11-0, libvulkan1" bash "$u/new-deb.sh" "$program" "$old_deb" "$out/new-depends.deb"
  DEPENDS="libc6" RECOMMENDS="libxkbcommon-x11-0, libvulkan1" bash "$u/new-deb.sh" "$program" "$old_deb" "$out/new-recommends.deb"
  mkdir -p "$out/appimage-work"
  tools="$target/.tauri"; set -- "$tools"/linuxdeploy-*x86_64.AppImage; say "bundler tools folder: $tools (linuxdeploy: $(basename "$1"))"
  TOOLS="$tools" bash "$u/new-appimage.sh" "$program" "$out/appimage-work" > "$work/new-appimage.log" 2>&1 || { tail -8 "$work/new-appimage.log"; say "NOT MEASURED: the new AppImage was not built"; }
  for f in "$out/appimage-work"/*.AppImage; do [ -f "$f" ] && cp "$f" "$out/new/Paddock Shell Demo_0.2.0_amd64.AppImage"; done
  for f in "$out/new"/*; do bash "$u/sign.sh" "$f" "$out/key/k" > /dev/null || not_measured "signing $f failed"; done
  echo "Paddock trial 0.2.0 (throwaway proof)" > "$out/new/NOTES.md"
  bash "$u/make-latest.sh" "$out/new" 0.2.0 8099 || not_measured "latest.json was not written"
  mkdir -p "$out/srv/files"; cp "$out/new"/*.deb "$out/new"/*.sig "$out/srv/files/"; cp "$out/new"/*.AppImage "$out/srv/files/" 2> /dev/null || true
  cp "$out/new/latest.json" "$out/srv/latest.json"
  # Every artifact a mode needs must be in the feed; when one is missing the build says so and ends red at once, and a mode that needs it is
  # NOT MEASURED in the run, never run without it (the first runs asked for an AppImage that was never built and read "no update" as a refusal).
  missing=""
  for key in linux-x86_64-deb linux-x86_64-appimage; do grep -q "\"$key\"" "$out/srv/latest.json" || missing="$missing $key"; done
  for f in "$out/srv/files/"*; do case "$f" in *.sig) ;; *) [ -s "$f.sig" ] || missing="$missing sig-of-$(basename "$f")" ;; esac; done
  say "feed platforms: $(grep -o '"linux-x86_64[a-z-]*"' "$out/srv/latest.json" | tr -d '"' | tr '\n' ' ')"
  [ -z "$missing" ] || { say "NOT MEASURED: the feed lacks:$missing"; build_missing=1; }
  # The same feed with a wrong signature on the deb (the AppImage's valid signature, which does not belong to the deb): must be refused.
  mkdir -p "$out/srv-bad"; cp -r "$out/srv/files" "$out/srv-bad/files"
  node -e 'const fs=require("fs"),f=JSON.parse(fs.readFileSync(process.argv[1],"utf8"));const p=f.platforms;const other=Object.values(p).find(e=>!e.url.endsWith(".deb"));if(!other){process.exit(3)}for(const e of Object.values(p))if(e.url.endsWith(".deb"))e.signature=other.signature;fs.writeFileSync(process.argv[2],JSON.stringify(f))' \
    "$out/new/latest.json" "$out/srv-bad/latest.json" || say "NOT MEASURED: no second signature to plant a wrong one with"
  say "new side: $(ls "$out/new" | tr '\n' ' ')"
  [ -z "${build_missing:-}" ] || exit 6
  ;;
run)
  for mode in "deb refuse" "deb pass" "deb badsig" "appimage pass"; do
    set -- $mode
    export work out kind="$1"
    case "$mode" in "deb refuse") from=old-refuse ;; "deb pass"|"deb badsig") from=old-pass ;; *) from=old-refuse ;; esac
    feed=srv; [ "$2" = badsig ] && feed=srv-bad
    [ -f "$out/$feed/latest.json" ] || { say "NOT MEASURED: $mode (no feed)"; continue; }
    need=linux-x86_64-deb; [ "$1" = appimage ] && need=linux-x86_64-appimage
    [ "$2" = refuse ] && need="$need linux-x86_64-appimage"  # without installer_kind the plugin reaches for the AppImage entry
    ok=1; for k in $need; do grep -q "\"$k\"" "$out/$feed/latest.json" || { ok=0; say "NOT MEASURED: $mode (the feed has no $k: that package was not built)"; }; done
    [ "$ok" = 1 ] || continue
    rm -rf "$work/old"; mkdir -p "$work/old"; cp "$out/$from"/*."$([ "$1" = deb ] && echo deb || echo AppImage)" "$work/old/"
    rm -rf "$work/srv"; cp -r "$out/$feed" "$work/srv"
    say "== $mode"
    bash "$u/run-linux.sh" "$1" "$2" || say "FAIL: $mode"
    if [ "$1" = deb ]; then dpkg -r paddock-shell-demo > /dev/null 2>&1 || true; fi
  done
  ;;
esac
