#!/bin/sh
# Starts the window app (builds it first if needed). Extra options are passed on:
#   scripts/run.sh
#   scripts/run.sh --openwrt-url http://192.168.1.1 --openwrt-user root --openwrt-pass '...'
. "$(dirname "$0")/common.sh"
need_cargo
exec cargo run --release -- "$@"
