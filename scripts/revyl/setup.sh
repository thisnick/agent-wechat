#!/usr/bin/env bash
# Prepare a Revyl Mac to build and run agent-wechat. Runs on the Mac.
# Reads pinned versions from the repository and skips what is already there.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
STATE_DIR="$HOME/.local/share/agent-wechat-revyl"
BIN_DIR="$HOME/.local/bin"
INSTALL_RUST=1
INSTALL_NODE=1

for arg in "$@"; do
  case "$arg" in
    --rust-only) INSTALL_NODE=0 ;;
    --node-only) INSTALL_RUST=0 ;;
    *) echo "Unknown option: $arg" >&2; exit 2 ;;
  esac
done

RUST_TOOLCHAIN="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$REPO_ROOT/rust-toolchain.toml" | head -n 1)"
NODE_VERSION="$(tr -d '[:space:]' < "$REPO_ROOT/.node-version")"
PNPM_VERSION="$(sed -n 's/.*"packageManager"[[:space:]]*:[[:space:]]*"pnpm@\([^"]*\)".*/\1/p' "$REPO_ROOT/package.json" | head -n 1)"
if [ -z "$RUST_TOOLCHAIN" ] || [ -z "$NODE_VERSION" ] || [ -z "$PNPM_VERSION" ]; then
  echo "Failed to parse versions from rust-toolchain.toml / .node-version / package.json" >&2
  exit 1
fi

NODE_DIR="$HOME/.local/share/node-v${NODE_VERSION}-darwin-arm64"
mkdir -p "$STATE_DIR" "$BIN_DIR"
cat > "$STATE_DIR/env.sh" <<EOF
export CARGO_HOME="$HOME/.cargo" RUSTUP_HOME="$HOME/.rustup"
export PATH="$NODE_DIR/bin:$BIN_DIR:\$HOME/.cargo/bin:/opt/homebrew/bin:\$PATH"
EOF
# shellcheck disable=SC1091
. "$STATE_DIR/env.sh"
cd "$REPO_ROOT"

# Download to a temporary folder and check the publisher's SHA-256.
fetch() { # url sha256 output
  curl -fsSL --proto '=https' --retry 3 -o "$3" "$1"
  echo "$2  $3" | shasum -a 256 -c - >/dev/null
}
TMP="$(mktemp -d)"
trap 'rm -rf "$TMP"' EXIT

if [ "$INSTALL_RUST" -eq 1 ]; then
  if [ ! -x "$CARGO_HOME/bin/rustup" ]; then
    echo "[revyl-setup] Installing rustup..."
    url=https://static.rust-lang.org/rustup/dist/aarch64-apple-darwin/rustup-init
    sum="$(curl -fsSL --proto '=https' "$url.sha256" | awk '{print $1}')"
    fetch "$url" "$sum" "$TMP/rustup-init"
    chmod +x "$TMP/rustup-init"
    "$TMP/rustup-init" -y -q --no-modify-path --profile minimal --default-toolchain none
  fi
  if ! cargo "+$RUST_TOOLCHAIN" clippy --version >/dev/null 2>&1 || ! cargo "+$RUST_TOOLCHAIN" fmt --version >/dev/null 2>&1; then
    echo "[revyl-setup] Installing Rust $RUST_TOOLCHAIN..."
    rustup -q toolchain install "$RUST_TOOLCHAIN" --profile minimal --component rustfmt --component clippy
  fi
fi

if [ "$INSTALL_NODE" -eq 1 ]; then
  if [ ! -x "$NODE_DIR/bin/node" ]; then
    echo "[revyl-setup] Installing Node v${NODE_VERSION}..."
    name="node-v${NODE_VERSION}-darwin-arm64.tar.gz"
    base="https://nodejs.org/dist/v${NODE_VERSION}"
    sum="$(curl -fsSL --proto '=https' "$base/SHASUMS256.txt" | awk -v n="$name" '$2 == n {print $1}')"
    fetch "$base/$name" "$sum" "$TMP/$name"
    tar -xzf "$TMP/$name" -C "$HOME/.local/share"
  fi
  if [ "$(cd / && pnpm --version 2>/dev/null || true)" != "$PNPM_VERSION" ]; then
    echo "[revyl-setup] Installing pnpm@${PNPM_VERSION}..."
    npm install --no-audit --no-fund --silent --prefix "$HOME/.local/share/pnpm-cli" "pnpm@${PNPM_VERSION}"
    ln -sf "$HOME/.local/share/pnpm-cli/node_modules/.bin/pnpm" "$BIN_DIR/pnpm"
  fi
  lock="$(shasum -a 256 pnpm-lock.yaml | awk '{print $1}')"
  if [ ! -d node_modules ] || [ "$lock" != "$(cat "$STATE_DIR/pnpm-lock.sha256" 2>/dev/null || true)" ]; then
    echo "[revyl-setup] Running pnpm install --frozen-lockfile..."
    pnpm install --frozen-lockfile --reporter=append-only
    printf '%s\n' "$lock" > "$STATE_DIR/pnpm-lock.sha256"
  fi
fi
