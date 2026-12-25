#!/bin/sh
# Antivirus check with ClamAV. Fails when something is found or the scanner cannot run.
#   scripts/virus-scan.sh             the source tree
#   scripts/virus-scan.sh dist ...    these files or folders
# Needs clamscan and its signatures (macOS: brew install clamav && freshclam).
. "$(dirname "$0")/common.sh"
need clamscan "Install ClamAV (brew install clamav / apt install clamav) and run freshclam."
[ "$#" -gt 0 ] || set -- .

# The scanner has to recognise the harmless EICAR test text, or a clean result means nothing.
# The text is put together here so that no file in the repository contains it.
probe="$RUN_DIR/eicar-probe.txt"
printf '%s%s' 'X5O!P%@AP[4\PZX54(P^)7CC)7}$EICAR' '-STANDARD-ANTIVIRUS-TEST-FILE!$H+H*' > "$probe"
code=0
clamscan --no-summary "$probe" >/dev/null 2>&1 || code=$?
rm -f "$probe"
[ "$code" -eq 1 ] || { echo "ClamAV did not detect the test file (exit $code). Are the signatures there? Run freshclam." >&2; exit 1; }

clamscan --recursive --infected --max-filesize=500M --max-scansize=500M \
  --exclude-dir='/(\.git|target|target-agent|\.run)$' "$@"
