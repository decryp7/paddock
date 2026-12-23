#!/usr/bin/env bash
# sign.sh <file> <private key file>: the .sig next to a package, in Tauri's format, with the throwaway key (empty password).
set -euo pipefail
file=$1 key=$2
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
( cd "$root/apps/shell-demo" && env -u TAURI_SIGNING_PRIVATE_KEY TAURI_SIGNING_PRIVATE_KEY_PASSWORD="" npx --no-install tauri signer sign --app-version "${APP_VERSION:-0.2.0}" --private-key-path "$key" "$file" )
