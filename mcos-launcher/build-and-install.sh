#!/usr/bin/env bash
# ==============================================================================
# build-and-install.sh - Build release binary and install to /usr/local/bin
# ==============================================================================

set -euo pipefail

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
cd "${SCRIPT_DIR}"

if ! command -v cargo &>/dev/null; then
    echo "[ERROR] 'cargo' not found in PATH." >&2
    echo "Install Rust toolchain with: curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh" >&2
    exit 1
fi

echo "[mcos-launcher] Building release binary..."
cargo build --release

BIN_PATH="${SCRIPT_DIR}/target/release/mcos-launcher"
if [[ ! -f "${BIN_PATH}" ]]; then
    echo "[ERROR] Expected binary not found at ${BIN_PATH}" >&2
    exit 1
fi

echo "[mcos-launcher] Installing to /usr/local/bin/mcos-launcher..."
sudo install -m 0755 "${BIN_PATH}" /usr/local/bin/mcos-launcher

ls -lh /usr/local/bin/mcos-launcher
echo "[mcos-launcher] Done! Installed to /usr/local/bin/mcos-launcher."
