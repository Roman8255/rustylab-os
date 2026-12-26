#!/bin/sh
# Translates the texts that are missing in lang/*.txt with Claude.
#   scripts/translate.sh --check   only list what is missing (no key needed)
#   scripts/translate.sh           translate and add the lines (needs ANTHROPIC_API_KEY or `ant auth login`)
. "$(dirname "$0")/common.sh"
need python3 "Install Python 3.10 or newer."
if [ $# -eq 0 ] && ! python3 scripts/translate.py --check >/dev/null; then
  VENV="$RUN_DIR/translate-venv"
  [ -x "$VENV/bin/python" ] || python3 -m venv "$VENV"
  "$VENV/bin/python" -m pip install --quiet --disable-pip-version-check anthropic==2.25.0
  exec "$VENV/bin/python" scripts/translate.py
fi
exec python3 scripts/translate.py "$@"
