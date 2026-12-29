#!/bin/sh
# Shared helpers. Every script in this folder starts with:  . "$(dirname "$0")/common.sh"
set -eu

ROOT="$(cd "$(dirname "$0")/.." && pwd)"
cd "$ROOT"

RUN_DIR="$ROOT/.run"            # pid files and logs of background programs
AGENT_DIR="$ROOT/target-agent"  # the small router build lives apart from the window build
mkdir -p "$RUN_DIR"

APP_BIN="$ROOT/target/release/rustylab-os"
AGENT_BIN="$AGENT_DIR/agent/rustylab-os"

# rustup puts cargo here, and not every shell has it in PATH
if ! command -v cargo >/dev/null 2>&1 && [ -x "${CARGO_HOME:-$HOME/.cargo}/bin/cargo" ]; then
  PATH="${CARGO_HOME:-$HOME/.cargo}/bin:$PATH"
  export PATH
fi

need() {
  command -v "$1" >/dev/null 2>&1 || { echo "Missing tool: $1. $2" >&2; exit 1; }
}

need_cargo() { need cargo "Install Rust from https://rustup.rs"; }

# is_ours <pidfile> : true when the pid file points to a running rustylab-os process
is_ours() {
  [ -f "$1" ] || return 1
  pid="$(cat "$1")"
  [ -n "$pid" ] && kill -0 "$pid" 2>/dev/null && ps -p "$pid" -o comm= 2>/dev/null | grep -q rustylab
}

# stop_pidfile <pidfile> <name>
stop_pidfile() {
  if is_ours "$1"; then
    pid="$(cat "$1")"
    kill "$pid" 2>/dev/null || true
    i=0
    while kill -0 "$pid" 2>/dev/null && [ "$i" -lt 50 ]; do sleep 0.1; i=$((i + 1)); done
    kill -0 "$pid" 2>/dev/null && kill -9 "$pid" 2>/dev/null || true
    echo "Stopped $2 (pid $pid)."
  else
    echo "$2 is not running."
  fi
  rm -f "$1"
}

build_agent() {
  need_cargo
  cargo build --profile agent --no-default-features --target-dir "$AGENT_DIR"
}
