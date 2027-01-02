#!/usr/bin/env bash
# Publishes the paddock-dev binary for a runner kind's input hash to the Gitea generic package `paddock-dev` (ADR 0022 section 3.3,
# R0b): <packages>/paddock-dev/<hash>/paddock-dev-<target>[.exe] and the same name plus `.sha256`. Run by dev-tool.yml for every
# runner kind CI uses; the hash comes from the same wrapper every job runs (`./dev --wrapper-hash`), so a consumer with the same
# compiler finds the file. `--plan` and `--build` run on that runner without the write token, `--upload` in one job that has it and
# compiles nothing (below, "main store"). Nothing is built when the store already holds the runner's checksum file (uploaded last, so
# its presence means the binary is complete). The build is in a fresh target folder without a compiler wrapper (RUSTC_WRAPPER unset).
#
# Environment: PUBLISH_TOKEN (`--upload`: a Gitea token with write:package; the workflow passes the secret DEV_TOOL_PUBLISH_TOKEN),
# PADDOCK_DEV_TOKEN (`--plan`: the read token), PADDOCK_DEV_PACKAGES (default below), GITHUB_OUTPUT and GITHUB_STEP_SUMMARY (optional).
# A token reaches curl through its stdin config, never a command line, and is never printed.
set -euo pipefail
# No shell trace from here on (a runner may start the script with bash -x): the write token is expanded in this script.
set +x
# Every transfer goes on as long as bytes move and is given up after 5 minutes without one (paddock_proc::STALL). A big file on a slow line
# is no fault.
silent=(--speed-limit 1 --speed-time 300)

base=${PADDOCK_DEV_PACKAGES:-https://dev.decryptology.net/api/packages/paddock-build-inputs/generic}
root=$(git rev-parse --show-toplevel)
cd "$root"

err() { echo "::error::dev-tool: $*" >&2; exit 1; }
phase_t0=$(date +%s)
phase() { local now; now=$(date +%s); echo "dev-tool: $1 ($((now - phase_t0)) s since the last phase)"; phase_t0=$now; }
summary() { [ -z "${GITHUB_STEP_SUMMARY:-}" ] || echo "$*" >>"$GITHUB_STEP_SUMMARY"; }

# ---- main store: `dev-tool.yml` on main, in three modes ------------------------------------------------
# --plan          build job, before anything is compiled: names this runner's file and asks the store whether it is complete. Writes
#                 `hash`, `name` and `needed` to GITHUB_OUTPUT. Reads with PADDOCK_DEV_TOKEN.
# --build <dir>   build job: compiles the tool for DEV_TOOL_HASH, checks it, puts it alone into <dir>; writes `sha256`.
# --upload <dir>  the job with the write token (PUBLISH_TOKEN). <dir>/dev-tool-<os>/ holds each build job's file; TOOL_LINUX,
#                 TOOL_WINDOWS and TOOL_MACOS hold `<hash> <name> <sha256>` from those jobs, or nothing. What it uploads was made by jobs
#                 that ran foreign code (build scripts), so it is data: compared with its line, never started.
# The write token replaces the tool every CI job runs, so the modes that compile refuse to run with it.
mode=${1:-}
case "$mode" in
  --plan | --build) [ -z "${PUBLISH_TOKEN:-}" ] || err "the write token reached $mode, which runs or prepares foreign code. Next step: give PUBLISH_TOKEN to the --upload step only." ;;
  --upload) [ -n "${PUBLISH_TOKEN:-}" ] || err "no write token. Create the Gitea secret DEV_TOOL_PUBLISH_TOKEN (a token with write:package, ADR 0022 section 3.3)." ;;
  *) err "unknown mode '$mode'. Next step: use --plan, --build <dir> or --upload <dir>." ;;
esac
step_output() { [ -z "${GITHUB_OUTPUT:-}" ] || echo "$1=$2" >>"$GITHUB_OUTPUT"; }
sha_of() { if command -v sha256sum >/dev/null 2>&1; then sha256sum "$1" | awk '{print $1}'; else shasum -a 256 "$1" | awk '{print $1}'; fi; }
# curl_auth <token> <curl args...>: the token through curl's stdin config, never a command line, with tracing off while it is written.
curl_auth() { { set +x; } 2>/dev/null; local token=$1; shift; printf 'header = "Authorization: token %s"\n' "$token" | curl -sS -K - --connect-timeout 10 "${silent[@]}" "$@"; }

if [ "$mode" = --plan ]; then
  out=$(./dev --wrapper-hash)
  hash=$(printf '%s\n' "$out" | sed -n 1p)
  [ "$(printf '%s\n' "$out" | sed -n 2p)" = clean ] || err "the tool's inputs have uncommitted changes in this checkout, so HEAD's hash does not describe them."
  vv=$(rustc -vV)
  host=$(printf '%s\n' "$vv" | sed -n 's/^host: //p')
  exe=
  case "$(uname -s)" in MINGW* | MSYS* | CYGWIN*) exe=.exe ;; esac
  name="paddock-dev-$host$exe"
  step_output hash "$hash"
  step_output name "$name"
  phase "hash $hash, target $host, $(printf '%s\n' "$vv" | sed -n 's/^release: //p')"
  code=$(curl_auth "${PADDOCK_DEV_TOKEN:-}" -o /dev/null -w '%{http_code}' "$base/paddock-dev/$hash/$name.sha256") || code=000
  case "$code" in
    200)
      step_output needed false
      echo "::notice::dev-tool: $name is already published for $hash; nothing to do."
      summary "- $name for \`$hash\`: already published, skipped."
      ;;
    404) step_output needed true ;;
    *) err "could not check $base/paddock-dev/$hash/$name.sha256 (HTTP $code). A 401 or 403 means the read token lacks access; check BUILD_INPUTS_TOKEN." ;;
  esac
  exit 0
fi

if [ "$mode" = --build ]; then
  dir=${2:?--build needs a folder}
  hash=${DEV_TOOL_HASH:?--build needs DEV_TOOL_HASH}
  name=${DEV_TOOL_NAME:?--build needs DEV_TOOL_NAME}
  [ "$(./dev --wrapper-hash | sed -n 1p)" = "$hash" ] || err "this checkout and compiler no longer have the hash $hash that --plan named. Next step: read which step between them changed the tool's inputs or the toolchain."
  work=$(mktemp -d)
  trap 'rm -rf "$work"' EXIT
  (
    unset RUSTC_WRAPPER
    cd tools/paddock-dev
    CARGO_TARGET_DIR="$work/target" PADDOCK_DEV_HASH="$hash" cargo build --release --locked
  ) || err "cargo build --release --locked failed in tools/paddock-dev (hash $hash, $name). The log above has the compiler output."
  phase "built"
  exe=
  case "$name" in *.exe) exe=.exe ;; esac
  bin="$work/target/release/paddock-dev$exe"
  serr=$(mktemp); selfhash=$("$bin" self hash 2>"$serr" || true); grep -q "^embedded $hash\$" <<<"$selfhash" || err "the built tool does not report 'embedded $hash' ($(tail -n 3 "$serr" | tr '\n' ' ')); the build ignored PADDOCK_DEV_HASH."
  "$bin" --version >/dev/null || err "the built tool does not run."
  rm -rf "${dir:?}"
  mkdir -p "$dir"
  cp "$bin" "$dir/$name"
  sum=$(sha_of "$dir/$name")
  step_output sha256 "$sum"
  phase "verified ($(wc -c <"$dir/$name" | tr -d ' ') bytes, sha256 $sum)"
  exit 0
fi

assets=${2:?--upload needs a folder}
work=$(mktemp -d)
trap 'rm -rf "$work"' EXIT
# One bad file or one failed upload does not hold back the others: `fail` reports it, and the step ends red.
failed=0 handed=0
fail() { echo "::error::dev-tool: $*" >&2; failed=$((failed + 1)); }

# upload <hash> <name> <sha256> <file>. `-T` (not `--data-binary`, which labels the body as a form and makes Gitea answer 500 "isn't
# multipart/form-data", run 7769). Binary first, checksum last: a consumer (and --plan) treats the checksum as "complete". A 409 means
# the file exists (another run won, or an earlier run stopped half way): it counts only when the stored file is the one handed over, so a
# checksum is never paired with a binary it does not describe.
upload() {
  local hash=$1 name=$2 sum=$3 file=$4 f code scode
  cp "$file" "$work/$name"
  printf '%s  %s\n' "$sum" "$name" >"$work/$name.sha256"
  for f in "$name" "$name.sha256"; do
    code=$(curl_auth "$PUBLISH_TOKEN" -o "$work/put.out" -w '%{http_code}' -T "$work/$f" "$base/paddock-dev/$hash/$f") || code=000
    case "$code" in
      201 | 200) ;;
      409)
        scode=$(curl_auth "$PUBLISH_TOKEN" -o "$work/stored" -w '%{http_code}' "$base/paddock-dev/$hash/$f") || scode=000
        [ "$scode" = 200 ] || { fail "$f already exists under $hash but reading it back failed (HTTP $scode), so it cannot be checked."; return; }
        [ "$(sha_of "$work/stored")" = "$(sha_of "$work/$f")" ] || { fail "$f already exists under $hash and differs from the one this run built (another toolchain or a half-finished run): not publishing a checksum for it. Delete the version $hash from the package paddock-dev, then run again."; return; }
        echo "::notice::dev-tool: $f already exists under $hash and is identical (another run published it first)."
        ;;
      *) fail "upload of $f failed (HTTP $code: $(head -c 200 "$work/put.out" | tr '\n' ' ')). 401 or 403: the token lacks write:package; 404: the package owner in PADDOCK_DEV_PACKAGES is wrong; 5xx: the server's own text is in the parentheses."; return ;;
    esac
  done
  phase "uploaded $name"
  echo "::notice::dev-tool: published $name for $hash."
  summary "- $name for \`$hash\`: built and published (sha256 \`$sum\`)."
}

# The file name of each system is fixed here: a build job's output chooses neither a name nor a path. A new runner target changes this
# table and the `--entry` lines of dev-tool.yml together (tests/it/dev_tool_workflow.rs compares them).
for target in linux:paddock-dev-x86_64-unknown-linux-gnu windows:paddock-dev-x86_64-pc-windows-msvc.exe macos:paddock-dev-aarch64-apple-darwin; do
  os=${target%%:*} name=${target#*:}
  case "$os" in linux) line=${TOOL_LINUX:-} ;; windows) line=${TOOL_WINDOWS:-} ;; macos) line=${TOOL_MACOS:-} ;; esac
  if [ -z "$line" ]; then
    echo "dev-tool: $os: nothing to upload (already published, left out, or its build job did not finish)."
    continue
  fi
  handed=$((handed + 1))
  if ! [[ "$line" =~ ^([0-9a-f]{40})\ ([^\ ]+)\ ([0-9a-f]{64})$ ]] || [ "${BASH_REMATCH[2]}" != "$name" ]; then
    fail "$os: the build job's output is not \`<hash> $name <sha256>\`, so this file is not uploaded. Next step: read the outputs of that build job."
    continue
  fi
  hash=${BASH_REMATCH[1]} sum=${BASH_REMATCH[3]} file="$assets/dev-tool-$os/$name"
  if [ ! -f "$file" ] || [ -L "$file" ]; then
    fail "$os: $name did not arrive (or is a link), so it is not uploaded. Next step: read the step that received the artifacts."
  elif [ "$(sha_of "$file")" != "$sum" ]; then
    fail "$os: $name is not the file its build job named (sha256 $sum), so it is not uploaded. Next step: compare the build job's log with the artifact; run the workflow again."
  else
    phase "checked $name"
    upload "$hash" "$name" "$sum" "$file"
  fi
done
[ "$handed" -gt 0 ] || err "no build job handed over a tool, so this job had nothing to do. Next step: read the job's \`if:\` in dev-tool.yml, which should have skipped it."
[ "$failed" = 0 ] || err "$failed of $handed file(s) not published; the errors above name them. CI jobs build the tool themselves for those systems."
