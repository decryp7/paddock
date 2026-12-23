#!/usr/bin/env bash
# new-mac.sh <trial release program> <out folder>: version 0.2.0 of the trial program as the demo it replaces: "Paddock Shell Demo.app",
# the demo's identifier and program file name, packed as "Paddock Shell Demo.app.tar.gz" (Tauri's updater package for macOS) and signed
# with the throwaway key in $KEY (empty password). Same shape as T/release.sh (ad-hoc signature). Written 23 December, NOT RUN.
set -euo pipefail
program=$1 out=$2
here=$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)
app="$out/Paddock Shell Demo.app" c="$out/Paddock Shell Demo.app/Contents"
rm -rf "$app"; mkdir -p "$c/MacOS" "$c/Resources"
cp "$program" "$c/MacOS/paddock-shell-demo"
cp "$here/../../../apps/shell-demo/src-tauri/icons/icon.icns" "$here/../app/assets/"OFL-*.txt "$c/Resources/"
cat > "$c/Info.plist" <<'P'
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0"><dict>
<key>CFBundleIdentifier</key><string>net.decryptology.paddock-shell-demo</string>
<key>CFBundleName</key><string>Paddock Shell Demo</string>
<key>CFBundleExecutable</key><string>paddock-shell-demo</string>
<key>CFBundleIconFile</key><string>icon</string>
<key>CFBundlePackageType</key><string>APPL</string>
<key>CFBundleShortVersionString</key><string>0.2.0</string>
<key>CFBundleVersion</key><string>0.2.0</string>
<key>LSMinimumSystemVersion</key><string>12.0</string>
<key>NSHighResolutionCapable</key><true/>
</dict></plist>
P
codesign --force --sign - "$app"
( cd "$out" && tar -czf "Paddock Shell Demo.app.tar.gz" "Paddock Shell Demo.app" )
"$here/sign.sh" "$out/Paddock Shell Demo.app.tar.gz" "${KEY:?the throwaway private key file}"
