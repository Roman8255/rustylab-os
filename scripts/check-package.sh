#!/bin/sh
# Checks the OpenWrt packages in a folder: kind of files, owner, modes, no password inside, and that
# the four files of the browser console belong together. WEB=no: the folder has no console packages.
#   scripts/check-package.sh [folder]        (default dist)
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
DIR="$(cd "${1:-dist}" && pwd)"
docker run --rm --network none -e "WEB=${WEB:-}" -v "$DIR:/pkg:ro" -v "$ROOT/docker/check-package.sh:/check.sh:ro" alpine:3.23 sh /check.sh
