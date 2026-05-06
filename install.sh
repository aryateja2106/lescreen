#!/usr/bin/env bash
# install.sh — bootstrap a lesd agent on a target machine.
#
# Usage:
#   curl -fsSL <HUB>/install.sh | bash -s -- --hub <HUB> --token <PAIR_TOKEN> [--label <NAME>]
#
# What it does (v0):
#   1. Verifies that `cargo` is on PATH (Rust toolchain is required for v0;
#      pre-built binaries arrive in v1).
#   2. `cargo install --git https://github.com/aryateja2106/lescreen --branch feat/lesd-v0 lesd`
#   3. Runs `lesd join <hub> --token <token> [--label <label>]` in the foreground.
#
# Exit codes:
#   0  joined and heartbeating
#   1  bad arguments
#   2  cargo missing
#   3  cargo install failed

set -euo pipefail

HUB=""
TOKEN=""
LABEL=""
BRANCH="feat/lesd-v0"
GIT_URL="https://github.com/aryateja2106/lescreen"

while [ $# -gt 0 ]; do
    case "$1" in
        --hub) HUB="$2"; shift 2 ;;
        --token) TOKEN="$2"; shift 2 ;;
        --label) LABEL="$2"; shift 2 ;;
        --branch) BRANCH="$2"; shift 2 ;;
        --git-url) GIT_URL="$2"; shift 2 ;;
        -h|--help)
            sed -n '1,30p' "$0"; exit 0 ;;
        *)
            echo "install.sh: unknown argument: $1" >&2; exit 1 ;;
    esac
done

if [ -z "$HUB" ] || [ -z "$TOKEN" ]; then
    echo "install.sh: --hub and --token are required" >&2
    exit 1
fi

if ! command -v cargo >/dev/null 2>&1; then
    cat >&2 <<MSG
install.sh: cargo not found on PATH.

lesd v0 installs from source via cargo. Install Rust first:

    curl --proto '=https' --tlsv1.2 -sSf https://sh.rustup.rs | sh -s -- -y
    source "\$HOME/.cargo/env"

Then re-run this command.
MSG
    exit 2
fi

echo "==> installing lesd from $GIT_URL ($BRANCH) — this takes a few minutes the first time"
if ! cargo install --git "$GIT_URL" --branch "$BRANCH" lesd; then
    echo "install.sh: cargo install failed" >&2
    exit 3
fi

LESD_BIN="${CARGO_HOME:-$HOME/.cargo}/bin/lesd"
if [ ! -x "$LESD_BIN" ]; then
    LESD_BIN="$(command -v lesd || true)"
fi
if [ -z "$LESD_BIN" ] || [ ! -x "$LESD_BIN" ]; then
    echo "install.sh: lesd binary not found after install" >&2
    exit 3
fi

echo "==> joining hub $HUB"
if [ -n "$LABEL" ]; then
    exec "$LESD_BIN" join "$HUB" --token "$TOKEN" --label "$LABEL"
else
    exec "$LESD_BIN" join "$HUB" --token "$TOKEN"
fi
