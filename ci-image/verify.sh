#!/usr/bin/env bash
# Checks that the Paddock CI image has everything a job needs, at the pinned versions, and writes the release manifest.
# Runs at the end of the image build (the build fails on any problem) and can be run in a container any time.
#
#   paddock-ci-verify [--manifest FILE]
#
# Expected values come from the environment the Dockerfile sets: EXPECT_NODE_MAJOR, EXPECT_SCCACHE, EXPECT_CHROME,
# EXPECT_RUST (the rustc version), EXPECT_PLAYWRIGHT, EXPECT_DUCKDB, EXPECT_SHELLCHECK, EXPECT_DRAWIO, EXPECT_NEXTEST, EXPECT_LLVM_COV,
# EXPECT_DENY, EXPECT_GPUI (an expectation is checked only where an image sets it). An expectation that is not set is not checked.
set -uo pipefail

manifest=/etc/paddock-ci-release
if [ "${1:-}" = "--manifest" ]; then manifest=${2:?--manifest needs a file}; fi

problems=()
lines=()
note() { lines+=("$1"); }
bad() { problems+=("$1"); }

# tool <label> <command> <args...>: the command exists and runs; its first output line goes into the manifest (and into $OUT).
# Cargo subcommands are checked the way they are used: by running `cargo <name> --version`.
OUT=
tool() {
  local label=$1; shift
  OUT=
  if ! command -v "$1" >/dev/null 2>&1; then bad "$label is missing"; return 1; fi
  local full
  if ! full=$("$@" 2>&1); then bad "$label is missing or broken ($*)"; return 1; fi
  OUT=${full%%$'\n'*}
  note "$label: ${OUT:-present}"
}

if tool rustc rustc --version && [ -n "${EXPECT_RUST:-}" ]; then
  case "$OUT" in "rustc ${EXPECT_RUST} "*) ;; *) bad "rustc is '$OUT', the image pins ${EXPECT_RUST} (the root rust-toolchain.toml)" ;; esac
fi
tool cargo cargo --version
tool rustfmt rustfmt --version
tool cargo-clippy cargo clippy --version
# garage's cargo tools: checked against a pin only where the image sets one (an image that sets one).
for t in nextest llvm-cov deny hakari machete; do
  if tool "cargo-$t" cargo "$t" --version; then
    case $t in nextest) want=${EXPECT_NEXTEST:-} ;; llvm-cov) want=${EXPECT_LLVM_COV:-} ;; deny) want=${EXPECT_DENY:-} ;; *) want= ;; esac
    if [ -n "$want" ]; then
      case "$OUT " in *" $want "*) ;; *) bad "cargo-$t is '$OUT', the image pins $want" ;; esac
    fi
  fi
done
command -v xvfb-run >/dev/null 2>&1 && note "xvfb-run: present" || bad "xvfb-run (xvfb) is missing"
pkg-config --exists webkit2gtk-4.1 2>/dev/null && note "webkit2gtk-4.1: $(pkg-config --modversion webkit2gtk-4.1)" || bad "webkit2gtk-4.1 (Tauri's Linux libraries) is missing"
pkg-config --exists gtk+-3.0 2>/dev/null || bad "gtk+-3.0 (Tauri's Linux libraries) is missing"

if tool sccache sccache --version && [ -n "${EXPECT_SCCACHE:-}" ]; then
  case "$OUT" in *" ${EXPECT_SCCACHE}") ;; *) bad "sccache is '$OUT', the image pins ${EXPECT_SCCACHE}" ;; esac
fi

if tool node node --version && [ -n "${EXPECT_NODE_MAJOR:-}" ]; then
  major=${OUT#v}; major=${major%%.*}
  if [ "$major" != "$EXPECT_NODE_MAJOR" ]; then bad "node is $OUT, .nvmrc wants major $EXPECT_NODE_MAJOR"; fi
fi
tool npm npm --version

# shellcheck prints its version on the second line ("version: 0.11.0").
if command -v shellcheck >/dev/null 2>&1; then
  scv=
  while IFS= read -r l; do case "$l" in "version: "*) scv=${l#version: }; break ;; esac; done < <(shellcheck --version 2>&1)
  note "shellcheck: ${scv:-unknown}"
  if [ -n "${EXPECT_SHELLCHECK:-}" ] && [ "$scv" != "$EXPECT_SHELLCHECK" ]; then bad "shellcheck is '${scv}', the image pins ${EXPECT_SHELLCHECK}"; fi
else
  bad "shellcheck is missing"
fi

pw=${PLAYWRIGHT_BROWSERS_PATH:-/ms-playwright}
for b in chromium webkit; do
  if ls -d "$pw/$b"-* >/dev/null 2>&1; then note "playwright $b: $(ls -d "$pw/$b"-* | sed -n 1p)"; else bad "Playwright $b is missing in $pw"; fi
done
[ -z "${EXPECT_PLAYWRIGHT:-}" ] || note "playwright pinned: $EXPECT_PLAYWRIGHT"

chrome=${CHROMIUM_TEST_PATH:-}
if [ -n "${EXPECT_CHROME:-}" ]; then
  if [ -z "$chrome" ] || [ ! -x "$chrome" ]; then
    bad "Chrome for Testing is missing (CHROMIUM_TEST_PATH='$chrome')"
  else
    cv=$("$chrome" --version 2>&1); cv=${cv%%$'\n'*}
    case "$cv" in *"$EXPECT_CHROME"*) note "chrome for testing: $cv" ;; *) bad "Chrome for Testing is '$cv', the image pins $EXPECT_CHROME" ;; esac
  fi
fi

# draw.io desktop (amd64 only): it is an Electron app, so even `--version` needs a display (xvfb-run).
if [ -n "${EXPECT_DRAWIO:-}" ]; then
  if dv=$(xvfb-run -a drawio --version --no-sandbox 2>&1 | grep -E '^[0-9]+\.[0-9]+\.[0-9]+$' | tail -1) && [ "$dv" = "$EXPECT_DRAWIO" ]; then note "draw.io: $dv"; else bad "draw.io is '${dv:-missing}', the image pins ${EXPECT_DRAWIO}"; fi
fi

# What the programs made with GPUI link and load, and the software driver they draw with.
if [ -n "${EXPECT_GPUI:-}" ]; then
  for p in xkbcommon xkbcommon-x11 xcb; do
    if v=$(pkg-config --modversion "$p" 2>/dev/null); then note "$p: $v"; else bad "$p (to link GPUI) is missing"; fi
  done
  libraries=$(ldconfig -p)
  for l in libvulkan.so.1 libEGL.so.1 libGL.so.1 libwayland-client.so.0 libfontconfig.so.1; do
    case "$libraries" in *"$l "*) note "$l: present" ;; *) bad "$l (GPUI loads it) is missing" ;; esac
  done
  if ls /usr/share/vulkan/icd.d/lvp_icd*.json >/dev/null 2>&1; then note "Mesa's software Vulkan driver: present"; else bad "Mesa's software Vulkan driver is missing"; fi
  command -v dbus-daemon >/dev/null 2>&1 && note "dbus-daemon: present" || bad "dbus-daemon is missing"
  command -v lsof >/dev/null 2>&1 && note "lsof: present" || bad "lsof is missing"
fi

duck=${DUCKDB_LIB_DIR:-}
if [ -n "${EXPECT_DUCKDB:-}" ]; then
  if [ -n "$duck" ] && [ -e "$duck/libduckdb.so" ]; then note "libduckdb $EXPECT_DUCKDB: $duck"; else bad "libduckdb.so is missing in '$duck'"; fi
fi

if [ "${#problems[@]}" -gt 0 ]; then
  echo "paddock-ci-verify: the image is not ready:" >&2
  printf '  - %s\n' "${problems[@]}" >&2
  exit 1
fi

{
  echo "paddock-ci image built $(date -u +%Y-%m-%dT%H:%M:%SZ) from $(. /etc/os-release 2>/dev/null && echo "${PRETTY_NAME:-linux}")"
  printf '%s\n' "${lines[@]}"
} > "$manifest"
cat "$manifest"
