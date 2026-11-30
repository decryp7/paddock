#!/usr/bin/env bash
# Checks a developer machine for the tools in docs/dev-setup.md. With --install (macOS), installs the missing tools
# first. Never edits the shell profile; prints the lines to add instead. The machine's configuration (site settings, S3 keys, worktree
# root, git hooks) is `./dev setup`, not this script: docs/dev-setup.md, "A new or moved PC".
set -euo pipefail

install=false
[ "${1:-}" = "--install" ] && install=true

missing=()
check() { # label, command that succeeds when present
  if eval "$2" >/dev/null 2>&1; then printf '  ok       %s\n' "$1"; else printf '  missing  %s\n' "$1"; missing+=("$1"); fi
}

report() {
  missing=()
  echo "Tools:"
  check "rustc" "rustc --version"
  check "rustfmt" "cargo fmt --version"
  check "clippy" "cargo clippy --version"
  check "windows-msvc target" "rustup target list --installed | grep -q x86_64-pc-windows-msvc"
  check "node" "node --version"
  check "npm" "npm --version"
  check "sccache" "sccache --version"
  check "cargo-nextest" "cargo nextest --version"
  check "cargo-deny" "cargo deny --version"
  check "cargo-llvm-cov" "cargo llvm-cov --version"
  check "cargo-hakari" "cargo hakari --version"
  check "cargo-machete" "cargo machete --version"
  check "docker" "docker version --format '{{.Server.Version}}'"
  if [ "$(uname)" = "Darwin" ]; then check "Xcode Command Line Tools" "xcode-select -p"; fi
  echo "Git hooks:"
  check "pre-push hook installed (./dev hooks install)" "cmp -s \"\$(git rev-parse --show-toplevel)/tools/githooks/pre-push\" \"\$(git rev-parse --path-format=absolute --git-path hooks)/pre-push\""
  echo "Environment:"
  if [ -n "${SCCACHE_DIR:-}" ]; then echo "  ok       SCCACHE_DIR=$SCCACHE_DIR"; else echo "  not set  SCCACHE_DIR (the cache then lands on the system disk)"; fi
  if [ "$(basename "${RUSTC_WRAPPER:-}")" = "sccache" ] && [ "$(basename "$(dirname "$RUSTC_WRAPPER")")" != "shim" ]; then echo "  wrong    RUSTC_WRAPPER=$RUSTC_WRAPPER (cc-rs wraps clang-cl in it and sccache cannot probe it: unset it; \`eval \"\$(./dev sccache env)\"\` sets the shim)"; fi
  if [ -n "${CARGO_BUILD_JOBS:-}" ]; then echo "  ok       CARGO_BUILD_JOBS=$CARGO_BUILD_JOBS"; else echo "  not set  CARGO_BUILD_JOBS"; fi
}

report

if $install && [ "${#missing[@]}" -gt 0 ]; then
  if [ "$(uname)" != "Darwin" ] || ! command -v brew >/dev/null; then
    echo "--install needs macOS with Homebrew; install the missing tools as in docs/dev-setup.md." >&2
    exit 1
  fi
  for m in "${missing[@]}"; do
    case "$m" in
      sccache | cargo-nextest) brew install "$m" ;;
      cargo-deny | cargo-llvm-cov | cargo-hakari | cargo-machete) cargo install --locked "$m" ;;
      "windows-msvc target") rustup target add x86_64-pc-windows-msvc ;;
      *) echo "  install by hand: $m (see docs/dev-setup.md)" ;;
    esac
  done
  report
fi

echo
echo "Machine configuration (site settings, S3 keys, worktree root, git hooks): ./dev setup --check, then ./dev setup (docs/dev-setup.md)."

if [ -z "${CARGO_BUILD_JOBS:-}" ]; then
  cat <<'EOF'

Add to your shell profile (~/.zshenv on macOS), between builds:
  export SCCACHE_DIR=<dev-targets>/sccache   # the folder next to the worktrees; docs/dev-setup.md, "Where things live"
  export SCCACHE_CACHE_SIZE=60G
  export CARGO_BUILD_JOBS=2
EOF
fi
