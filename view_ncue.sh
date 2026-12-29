#!/usr/bin/env bash
# ncue (Node + CUE) — ultra-light real-time top + gpustat + SSH multi-node dashboard
#   ./view_ncue.sh                 Open standalone native GUI window (default)
#   ./view_ncue.sh web             Serve web dashboard & open in browser (--port N, --no-open)
#   ./view_ncue.sh tui             Live terminal top + gpustat + SSH view
#   ./view_ncue.sh once            One-shot terminal snapshot
#   ./view_ncue.sh json            One-shot JSON snapshot
#   ./view_ncue.sh --probe-ssh     Also probe configured ~/.ssh/config nodes at startup
#   ./view_ncue.sh help            Show all CLI flags
set -euo pipefail
cd "$(dirname "$(readlink -f "${BASH_SOURCE[0]}")")"

# Recover GUI display variables when invoked from a daemon/session terminal
if [ -z "${DISPLAY:-}${WAYLAND_DISPLAY:-}${SSH_CONNECTION:-}${SSH_TTY:-}" ]; then
    while IFS='=' read -r name value; do
        export "$name=$value"
    done < <(systemctl --user show-environment 2>/dev/null | grep -E '^(DISPLAY|WAYLAND_DISPLAY|XAUTHORITY)=' || true)
fi

# Rebuild TS frontend if bun is available and source is newer than dist
if command -v bun >/dev/null 2>&1; then
    NEED_WEB=0
    if [ ! -f web/dist/app.js.gz ]; then
        NEED_WEB=1
    elif find web/src web/index.html web/styles.css -newer web/dist/app.js.gz 2>/dev/null | grep -q .; then
        NEED_WEB=1
    fi
    if [ "$NEED_WEB" = "1" ]; then
        bun run build >/dev/null
    fi
fi

# Resolve cargo/rustup when $HOME is sandboxed
if ! command -v cargo >/dev/null 2>&1 || ! rustc --version >/dev/null 2>&1; then
    REAL_HOME="$(getent passwd "$(id -u)" | cut -d: -f6 || echo "$HOME")"
    export RUSTUP_HOME="${RUSTUP_HOME:-$REAL_HOME/.rustup}"
    export CARGO_HOME="${CARGO_HOME:-$REAL_HOME/.cargo}"
    export PATH="$CARGO_HOME/bin:$PATH"
fi

BIN="target/release/ncue"
NEED_BIN=0
if [ ! -x "$BIN" ]; then
    NEED_BIN=1
elif find src Cargo.toml build.rs web/dist -newer "$BIN" 2>/dev/null | grep -q .; then
    NEED_BIN=1
fi

if [ "$NEED_BIN" = "1" ]; then
    cargo build --release --quiet
fi

exec "$BIN" "$@"
