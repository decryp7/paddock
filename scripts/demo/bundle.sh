#!/usr/bin/env bash
# Builds a Paddock demo app's installers with `tauri build` and copies them to apps/<app>/dist (plan S18, X50 W8).
#   scripts/demo/bundle.sh <app> <bundles>     e.g. shell-demo app,dmg | workbench-demo nsis | shell-demo deb,appimage
# The UI is built by tauri.conf.json's beforeBuildCommand (ui/, `npm run <app>:build`). The demos have no updater key
# yet: their builds say "Updates are not available in this build" and no updater artifacts are made. A local build is for
# trying the app only; releases come from an `<app>-v*` tag in CI (rule 9).
set -euo pipefail
cd "$(dirname "$0")/../.."
app="${1:?app, e.g. shell-demo}"
bundles="${2:?bundles, e.g. app,dmg}"
node scripts/demo-release.mjs "$app" version >/dev/null  # an unknown app stops here

dir="${CARGO_TARGET_DIR:-apps/$app/src-tauri/target}"
if command -v cygpath >/dev/null; then dir="$(cygpath -u "$dir")"; fi
# A build folder kept between runs must not hand an older version's installer to this one.
rm -rf "$dir/release/bundle"

# One npm workspace for the repo (ADR 0014 §1). In CI (GITHUB_ACTIONS=true) only what the build reads is installed, from the same lockfile and
# its integrity hashes (`npm ci`): the UI workspace (Angular, which `tauri.conf.json`'s beforeBuildCommand runs) and the app's own, which holds
# the Tauri CLI. The other apps' and the checks' packages are about half of the install and nothing here reads them. A tag run's npm cache is a
# new folder (bundle-app, "Fresh npm cache (tag)"), so it downloads and checks every package. Elsewhere the whole workspace is installed: a
# subset leaves node_modules/.package-lock.json, which docs/prerequisites.toml reads as "ready".
# Every npm line is stamped with the seconds since the install began and shown as it happens (a cancelled install leaves its trace), the http
# lines sit in a collapsed group, and one line says what the install did and when its downloads ended (the time is the Windows question of
# run 11242: 480 s). npm prints a `cache` line for every package, downloaded ones included, so the cached count is those minus the downloads.
if [ ! -d node_modules ]; then
  npm_args=(--no-audit --no-fund --prefer-offline --loglevel http)
  npm_what="the whole workspace"
  if [ "${GITHUB_ACTIONS:-}" = true ]; then
    npm_args=(--workspace ui --workspace "apps/$app" "${npm_args[@]}")
    npm_what="ui and apps/$app"
  fi
  npm_log="$(mktemp)"
  npm_start=$SECONDS
  stamp() {
    local l
    while IFS= read -r l || [ -n "$l" ]; do printf '[%4ds] %s\n' "$((SECONDS - npm_start))" "$l"; done
  }
  echo "::group::npm ci ($npm_what)"
  npm_rc=0
  npm ci "${npm_args[@]}" 2>&1 | stamp | tee "$npm_log" || npm_rc=${PIPESTATUS[0]}
  echo "::endgroup::"
  stamped='^\[ *[0-9]+s\] '
  fetch_lines="$(grep -E "${stamped}npm http fetch GET 200 .*\.tgz " "$npm_log" || true)"
  npm_fetched=0
  [ -z "$fetch_lines" ] || npm_fetched="$(printf '%s\n' "$fetch_lines" | wc -l | tr -d ' ')"
  npm_seen="$(grep -cE "${stamped}npm http cache " "$npm_log" || true)"
  npm_cached=$((npm_seen > npm_fetched ? npm_seen - npm_fetched : 0))
  npm_retries="$(grep -cE ' attempt [0-9]+ failed ' "$npm_log" || true)"
  downloads_end="no download"
  if [ "$npm_fetched" -gt 0 ]; then
    downloads_end="downloads ended at $(printf '%s\n' "$fetch_lines" | tail -n 1 | sed -E 's/^\[ *([0-9]+)s\].*/\1/') s"
  fi
  echo "bundle.sh: npm ci for $npm_what ended with exit $npm_rc in $((SECONDS - npm_start)) s ($downloads_end): $npm_cached from the cache, $npm_fetched fetched, $npm_retries retries"
  rm -f "$npm_log"
  [ "$npm_rc" -eq 0 ] || exit "$npm_rc"
fi
(cd apps/$app && npx tauri build --bundles "$bundles")

# ADR 0032: no binary the Windows installer carries imports the VC++ runtime (the list comes from the Tauri configuration).
case ",$bundles," in
  *,nsis,* | *,msi,*)
    bin_dir="$dir/release"
    if command -v cygpath >/dev/null; then bin_dir="$(cygpath -m "$bin_dir")"; fi  # Node reads C:/..., not /c/...
    node conformance/release/windows-crt-imports.mjs --src-tauri "apps/$app/src-tauri" --bin-dir "$bin_dir"
    ;;
esac

# Tauri seals the .app ad-hoc (signingIdentity "-"), but not the DMG around it: seal that too, so the DMG verifies with
# `codesign --verify --deep --strict` like the app (rule 23).
if [ "$(uname)" = "Darwin" ]; then
  identifier="$(node -p "require('./apps/$app/src-tauri/tauri.conf.json').identifier")"
  find "$dir/release/bundle" -type f -name '*.dmg' -exec codesign --force --sign - --identifier "$identifier.dmg" {} \;
fi

rm -rf apps/$app/dist
mkdir -p apps/$app/dist
find "$dir/release/bundle" -type f \( -name '*-setup.exe' -o -name '*.dmg' -o -name '*.deb' -o -name '*.AppImage' \) \
  -exec cp {} apps/$app/dist/ \;
ls -la apps/$app/dist
version="$(node scripts/demo-release.mjs "$app" version)"
if [ -z "$(ls apps/$app/dist)" ]; then
  echo "::error::no installers were built for $bundles"
  exit 1
fi
stale="$(ls apps/$app/dist | grep -v "_${version}_" || true)"
if [ -n "$stale" ]; then
  echo "::error::installers that do not carry version $version: $stale"
  exit 1
fi
