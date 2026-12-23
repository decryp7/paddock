#!/usr/bin/env bash
# new-appimage.sh <trial program> <out folder>: "Paddock Shell Demo_0.2.0_amd64.AppImage" from the pinned linuxdeploy (the tools folder that
# conformance/ci/tauri-tools.mjs `install --bundles appimage` fills), without FUSE. Written 23 December, NOT RUN.
set -euo pipefail
program=$1 out=$2 tools=${TOOLS:?the .tauri tools folder}
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
set -- "$tools"/linuxdeploy-*x86_64.AppImage; linuxdeploy=$1  # the pinned file is named with its commit
[ -x "$linuxdeploy" ] || { echo "no linuxdeploy in $tools"; exit 1; }
dir="$out/AppDir"
rm -rf "$dir"; mkdir -p "$dir/usr/bin"
install -m 0755 "$program" "$dir/usr/bin/paddock-shell-demo"
cat > "$out/paddock-shell-demo.desktop" <<'D'
[Desktop Entry]
Type=Application
Name=Paddock Shell Demo
Exec=paddock-shell-demo
Icon=paddock-shell-demo
Categories=Development;
D
cp "$here/../../../apps/shell-demo/src-tauri/icons/128x128.png" "$out/paddock-shell-demo.png"
( cd "$out" && APPIMAGE_EXTRACT_AND_RUN=1 LINUXDEPLOY_OUTPUT_VERSION=0.2.0 \
  PATH="$tools:$PATH" "$linuxdeploy" --appdir AppDir --executable AppDir/usr/bin/paddock-shell-demo \
  --desktop-file paddock-shell-demo.desktop --icon-file paddock-shell-demo.png --output appimage )
