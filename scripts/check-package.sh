#!/bin/sh
# Checks the OpenWrt packages in a folder: kind of files, owner, modes, no password inside.
#   scripts/check-package.sh [folder]        (default dist)
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
DIR="$(cd "${1:-dist}" && pwd)"
docker run --rm --network none -v "$DIR:/pkg:ro" -v "$ROOT/docker/check-package.sh:/check.sh:ro" alpine:3.23 sh /check.sh
