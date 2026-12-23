#!/usr/bin/env bash
# make-latest.sh <artifacts folder> <version> <port>: latest.json for the test server, through the shared writer. That writer
# refuses a base address without https (a second place that refuses http, with paddock-updater's manifest check), so it is given a
# https address, and the one prefix is turned into the plain address of the test server afterwards; no signature is touched.
set -euo pipefail
dir=$1 version=$2 port=$3
root=$(cd "$(dirname "${BASH_SOURCE[0]}")/../../.." && pwd)
node "$root/conformance/release/latest-json.mjs" --dir "$dir" --version "$version" --base-url "https://127.0.0.1:$port/files" \
  --notes "$dir/NOTES.md" --out "$dir/latest.json"
node -e 'const f=process.argv[1],fs=require("fs");fs.writeFileSync(f,fs.readFileSync(f,"utf8").split("https://127.0.0.1:").join("http://127.0.0.1:"))' "$dir/latest.json"
