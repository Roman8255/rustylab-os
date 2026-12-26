#!/bin/sh
# Lets the window app run the internet speed test on an OpenWrt router: copies one permission
# file for rpcd. It allows only the commands of the test. Not needed after deploy-router.sh.
#   scripts/allow-speed-test.sh root@192.168.1.1
. "$(dirname "$0")/common.sh"
HOST="${1:?router, e.g. root@192.168.1.1}"
scp -O deploy/openwrt/rustylab-acl.json "$HOST:/usr/share/rpcd/acl.d/rustylab.json"
echo "Done. The speed test in the window app can now run on the router."
