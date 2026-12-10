#!/usr/bin/env bash
# Prepare a Boat Ubuntu 24.04 sandbox to build and test agent-wechat.
# Reads pinned versions directly from the repository so no Boat-side env config is needed.
# Idempotent: subsequent runs skip already-installed tools and unchanged dependencies.
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "$0")/../.." && pwd)"
STATE_DIR="$HOME/.local/share/agent-wechat-boat"
PNPM_CLI_DIR="$HOME/.local/share/pnpm-cli"
ENV_FILE="$STATE_DIR/env.sh"
LOCK_HASH_FILE="$STATE_DIR/pnpm-lock.sha256"

# Keep in sync with .github/workflows/native-client.yml.
NEXTEST_VERSION="0.9.152"
NEXTEST_SHA256_X86_64="d039b43c3e0958441b6ad0a39c8884d018b3d2e8fb9928f209074b1100b5e17a"
NEXTEST_SHA256_AARCH64="ca1f81a5b86533eb45ab97e0064aa88e925e53aab9a698ca6331a7cad1f85f07"

INSTALL_RUST=1
INSTALL_NODE=1
SKIP_PNPM_INSTALL=0
WITH_DOCS_FONTS=0

for arg in "$@"; do
  case "$arg" in
    --rust-only) INSTALL_NODE=0 ;;
    --node-only) INSTALL_RUST=0 ;;
    --skip-pnpm-install) SKIP_PNPM_INSTALL=1 ;;
    --with-docs-fonts) WITH_DOCS_FONTS=1 ;;
    -h|--help)
      cat <<'EOF'
Usage: bash scripts/boat/setup.sh [options]

Options:
  --rust-only          Skip Node/pnpm setup and pnpm install
  --node-only          Skip Rust toolchain setup
  --skip-pnpm-install  Ensure pnpm is installed, but skip `pnpm install`
  --with-docs-fonts    Also install fonts-noto-cjk (needed only for docs builds)
EOF
      exit 0
      ;;
    *)
      echo "Unknown option: $arg" >&2
      exit 2
      ;;
  esac
done

mkdir -p "$STATE_DIR" "$HOME/.local/bin"

if [ -z "${CARGO_HOME:-}" ] && [ -x /usr/local/cargo/bin/rustup ]; then
  export CARGO_HOME=/usr/local/cargo
fi
if [ -z "${RUSTUP_HOME:-}" ] && [ -d /usr/local/rustup ]; then
  export RUSTUP_HOME=/usr/local/rustup
fi

# nvm.sh and nvm subcommands are not `set -eu` safe; load them with -eu temporarily off,
# then prepend ~/.local/bin AFTER nvm so our pinned pnpm binary is never shadowed.
if [ -s "$HOME/.nvm/nvm.sh" ]; then
  export NVM_DIR="$HOME/.nvm"
  set +eu
  # shellcheck disable=SC1091
  . "$NVM_DIR/nvm.sh" >/dev/null 2>&1 || true
  set -eu
fi
export PATH="$HOME/.local/bin:/usr/local/cargo/bin:$PATH"

# 1. Read pinned versions directly from repository manifests.
RUST_TOOLCHAIN="$(sed -n 's/^[[:space:]]*channel[[:space:]]*=[[:space:]]*"\([^"]*\)".*/\1/p' "$REPO_ROOT/rust-toolchain.toml" | head -n 1)"
NODE_VERSION="$(tr -d '[:space:]' < "$REPO_ROOT/.node-version")"
PNPM_VERSION="$(sed -n 's/.*"packageManager"[[:space:]]*:[[:space:]]*"pnpm@\([^"]*\)".*/\1/p' "$REPO_ROOT/package.json" | head -n 1)"

if [ -z "$RUST_TOOLCHAIN" ] || [ -z "$NODE_VERSION" ] || [ -z "$PNPM_VERSION" ]; then
  echo "Failed to parse versions from rust-toolchain.toml / .node-version / package.json" >&2
  exit 1
fi

# 2. Install missing OS build packages (Boat Ubuntu 24.04 already includes cmake, curl, ffmpeg, libpulse).
MISSING_APT=()
command -v cmake >/dev/null 2>&1 || MISSING_APT+=(cmake)
if [ "$INSTALL_RUST" -eq 1 ] && ! command -v curl >/dev/null 2>&1; then
  MISSING_APT+=(curl)
fi
if ! command -v ffmpeg >/dev/null 2>&1 || ! command -v ffprobe >/dev/null 2>&1; then
  MISSING_APT+=(ffmpeg)
fi
if [ "$WITH_DOCS_FONTS" -eq 1 ] && ! dpkg -s fonts-noto-cjk >/dev/null 2>&1; then
  MISSING_APT+=(fonts-noto-cjk)
fi

if [ "${#MISSING_APT[@]}" -gt 0 ]; then
  echo "[boat-setup] Installing apt packages: ${MISSING_APT[*]}"
  sudo apt-get update -qq
  sudo DEBIAN_FRONTEND=noninteractive apt-get install -y -qq --no-install-recommends "${MISSING_APT[@]}"
fi

# 3. Ensure pinned Rust toolchain + rustfmt + clippy + wasm32 target.
if [ "$INSTALL_RUST" -eq 1 ]; then
  NEED_RUST=0
  if ! rustup toolchain list 2>/dev/null | grep -q "^${RUST_TOOLCHAIN}-"; then
    NEED_RUST=1
  elif ! cargo +"$RUST_TOOLCHAIN" fmt --version >/dev/null 2>&1; then
    NEED_RUST=1
  elif ! cargo +"$RUST_TOOLCHAIN" clippy --version >/dev/null 2>&1; then
    NEED_RUST=1
  elif ! rustup target list --installed --toolchain "$RUST_TOOLCHAIN" 2>/dev/null | grep -qx "wasm32-unknown-unknown"; then
    NEED_RUST=1
  fi

  if [ "$NEED_RUST" -eq 1 ]; then
    echo "[boat-setup] Installing Rust $RUST_TOOLCHAIN (rustfmt, clippy, wasm32-unknown-unknown)..."
    rustup toolchain install "$RUST_TOOLCHAIN" \
      --profile minimal \
      --component rustfmt \
      --component clippy \
      --target wasm32-unknown-unknown
  fi

  # Install pinned, SHA-256 verified cargo-nextest into ~/.local/bin (persisted in Boat snapshots).
  CURRENT_NEXTEST="$("$HOME/.local/bin/cargo-nextest" nextest --version 2>/dev/null | head -n 1 | awk '{print $2}' || true)"
  if [ "$CURRENT_NEXTEST" != "$NEXTEST_VERSION" ]; then
    HOST_OS="$(uname -s)"
    HOST_ARCH="$(uname -m)"
    if [ "$HOST_OS" != "Linux" ]; then
      echo "[boat-setup] Unsupported OS for cargo-nextest binary install: $HOST_OS" >&2
      exit 1
    fi
    case "$HOST_ARCH" in
      x86_64|amd64)
        NEXTEST_ARCH="x86_64"
        NEXTEST_SHA256="$NEXTEST_SHA256_X86_64"
        ;;
      aarch64|arm64)
        NEXTEST_ARCH="aarch64"
        NEXTEST_SHA256="$NEXTEST_SHA256_AARCH64"
        ;;
      *)
        echo "[boat-setup] Unsupported architecture for cargo-nextest: $HOST_ARCH" >&2
        exit 1
        ;;
    esac
    echo "[boat-setup] Installing cargo-nextest $NEXTEST_VERSION ($NEXTEST_ARCH) into $HOME/.local/bin..."
    (
      NEXTEST_TMP="$(mktemp -d)"
      trap 'rm -rf "$NEXTEST_TMP"' EXIT
      NEXTEST_ARCHIVE="$NEXTEST_TMP/cargo-nextest.tar.gz"
      curl --fail --location --silent --show-error --retry 3 --connect-timeout 20 --max-time 120 \
        "https://github.com/nextest-rs/nextest/releases/download/cargo-nextest-${NEXTEST_VERSION}/cargo-nextest-${NEXTEST_VERSION}-${NEXTEST_ARCH}-unknown-linux-gnu.tar.gz" \
        --output "$NEXTEST_ARCHIVE"
      printf '%s  %s\n' "$NEXTEST_SHA256" "$NEXTEST_ARCHIVE" | sha256sum --check >/dev/null
      tar --extract --gzip --file "$NEXTEST_ARCHIVE" --directory "$NEXTEST_TMP" cargo-nextest
      chmod 755 "$NEXTEST_TMP/cargo-nextest"
      mv -f "$NEXTEST_TMP/cargo-nextest" "$HOME/.local/bin/cargo-nextest"
    )
    hash -r
  fi
fi

# 4. Ensure pinned Node and pnpm (installed under ~/.local/share so Boat snapshots keep them).
if [ "$INSTALL_NODE" -eq 1 ]; then
  CURRENT_NODE="$(node -v 2>/dev/null || true)"
  if [ "$CURRENT_NODE" != "v${NODE_VERSION}" ]; then
    if command -v nvm >/dev/null 2>&1; then
      echo "[boat-setup] Installing Node v${NODE_VERSION} via nvm..."
      set +eu
      nvm install "$NODE_VERSION" >/dev/null
      nvm alias default "$NODE_VERSION" >/dev/null
      nvm use "$NODE_VERSION" >/dev/null
      set -eu
      export PATH="$HOME/.local/bin:/usr/local/cargo/bin:$PATH"
    else
      echo "[boat-setup] Warning: node is ${CURRENT_NODE:-missing}, expected v${NODE_VERSION} (nvm unavailable)" >&2
    fi
  fi

  # Run outside REPO_ROOT so pnpm 10's packageManager auto-download (into unpersisted ~/.cache)
  # does not mask installing the pinned pnpm binary under ~/.local/share.
  CURRENT_PNPM="$(cd / && pnpm --version 2>/dev/null || true)"
  if [ "$CURRENT_PNPM" != "$PNPM_VERSION" ]; then
    echo "[boat-setup] Installing pnpm@${PNPM_VERSION} into $PNPM_CLI_DIR..."
    mkdir -p "$PNPM_CLI_DIR"
    npm install --no-audit --no-fund --silent --prefix "$PNPM_CLI_DIR" "pnpm@${PNPM_VERSION}"
    ln -sf "$PNPM_CLI_DIR/node_modules/.bin/pnpm" "$HOME/.local/bin/pnpm"
    hash -r
  fi
fi

# 5. Persist build environment defaults for every subsequent `boat exec`.
cat > "$ENV_FILE" <<'EOF'
if [ -z "${CARGO_HOME:-}" ] && [ -x /usr/local/cargo/bin/rustup ]; then
  export CARGO_HOME=/usr/local/cargo
fi
if [ -z "${RUSTUP_HOME:-}" ] && [ -d /usr/local/rustup ]; then
  export RUSTUP_HOME=/usr/local/rustup
fi
if [ -s "$HOME/.nvm/nvm.sh" ]; then
  export NVM_DIR="$HOME/.nvm"
  _aw_prev_opts="$-"
  set +eu
  # shellcheck disable=SC1091
  . "$NVM_DIR/nvm.sh" >/dev/null 2>&1 || true
  case "$_aw_prev_opts" in *e*) set -e ;; esac
  case "$_aw_prev_opts" in *u*) set -u ;; esac
  unset _aw_prev_opts
fi
export PATH="$HOME/.local/bin:/usr/local/cargo/bin:$PATH"
export CARGO_PROFILE_DEV_OPT_LEVEL="${CARGO_PROFILE_DEV_OPT_LEVEL:-1}"
export CARGO_PROFILE_DEV_DEBUG="${CARGO_PROFILE_DEV_DEBUG:-0}"
export CARGO_PROFILE_TEST_DEBUG="${CARGO_PROFILE_TEST_DEBUG:-0}"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-$(nproc 2>/dev/null || echo 4)}"
# Scope tmpfs test temp dir to test runs (via AW_TEST_TMPDIR) so SQLCipher/profile test
# fixtures avoid disk fsync overhead without redirecting large non-test temp files (e.g.
# tarballs or container layers) into /dev/shm. Recreated on every exec because Boat cold
# stops wipe tmpfs.
if [ -z "${AW_TEST_TMPDIR:-}" ] && [ -d /dev/shm ] && [ -w /dev/shm ]; then
  _aw_shm_avail_kb="$(df -Pk /dev/shm 2>/dev/null | awk 'NR==2 {print $4}' || true)"
  case "$_aw_shm_avail_kb" in
    ''|*[!0-9]*) _aw_shm_avail_kb=0 ;;
  esac
  if [ "$_aw_shm_avail_kb" -ge 524288 ] && mkdir -p /dev/shm/aw-tests 2>/dev/null && [ -w /dev/shm/aw-tests ]; then
    export AW_TEST_TMPDIR=/dev/shm/aw-tests
  fi
  unset _aw_shm_avail_kb
elif [ -n "${AW_TEST_TMPDIR:-}" ]; then
  mkdir -p "$AW_TEST_TMPDIR" 2>/dev/null || true
fi
EOF

# 6. Install JS dependencies only when missing or pnpm-lock.yaml changed.
if [ "$INSTALL_NODE" -eq 1 ] && [ "$SKIP_PNPM_INSTALL" -eq 0 ]; then
  LOCK_HASH="$(sha256sum "$REPO_ROOT/pnpm-lock.yaml" | awk '{print $1}')"
  PREV_HASH="$(cat "$LOCK_HASH_FILE" 2>/dev/null || true)"
  if [ ! -d "$REPO_ROOT/node_modules" ] || [ "$LOCK_HASH" != "$PREV_HASH" ]; then
    echo "[boat-setup] Running pnpm install --frozen-lockfile..."
    (cd "$REPO_ROOT" && pnpm install --frozen-lockfile)
    printf '%s\n' "$LOCK_HASH" > "$LOCK_HASH_FILE"
  fi
fi
