#!/bin/sh
# End-to-end test of packet capture with a real tcpdump in a Linux container
# (Docker Desktop must be running). No ports are published and nothing is privileged.
. "$(dirname "$0")/common.sh"
need docker "Install Docker Desktop and start it."
exec docker compose --profile e2e run --rm --build capture-e2e
