#!/bin/sh
# Turns a Raspberry Pi with OpenWrt into a router: the cable becomes the internet side (address from the
# existing router) and the built-in Wi-Fi a new network. Run it with the computer on a cable to the Pi.
# The old settings come back by themselves unless you confirm over the new Wi-Fi within 10 minutes.
#   SSID=name scripts/pi-router.sh setup   [root@current-address]
#             scripts/pi-router.sh confirm [root@192.168.1.1]
# LAN_IP=192.168.1.1 COUNTRY=SK change the new network; the Wi-Fi password is asked for.
. "$(dirname "$0")/common.sh"
LAN_IP="${LAN_IP:-192.168.1.1}"
COUNTRY="${COUNTRY:-SK}"
WHAT="${1:-}"
case "$LAN_IP" in *[!0-9.]* | "") echo "LAN_IP must be an IPv4 address" >&2; exit 1 ;; esac
case "$COUNTRY" in [A-Z][A-Z]) ;; *) echo "COUNTRY must be two capital letters" >&2; exit 1 ;; esac

# 'text' for the router's shell, whatever is in it
quote() { printf "'%s'" "$(printf '%s' "$1" | sed "s/'/'\\\\''/g")"; }

case "$WHAT" in
  setup)
    HOST="${2:-root@192.168.2.1}"
    SSID="${SSID:?name of the new Wi-Fi, e.g. SSID=home-pi scripts/pi-router.sh setup}"
    if [ -z "${WIFI_PASSWORD:-}" ]; then
      printf 'Password for the new Wi-Fi "%s" (8-63 characters): ' "$SSID" >&2
      stty -echo 2>/dev/null || true
      IFS= read -r WIFI_PASSWORD
      stty echo 2>/dev/null || true
      echo >&2
    fi
    n=${#WIFI_PASSWORD}
    [ "$n" -ge 8 ] && [ "$n" -le 63 ] || { echo "The Wi-Fi password needs 8 to 63 characters." >&2; exit 1; }
    # settings travel in the script on standard input, so no password shows up in a process list
    {
      printf 'SSID=%s\nKEY=%s\nLAN_IP=%s\nCOUNTRY=%s\n' \
        "$(quote "$SSID")" "$(quote "$WIFI_PASSWORD")" "$LAN_IP" "$COUNTRY"
      cat "$ROOT/deploy/openwrt/pi-router.sh"
    } | ssh "$HOST" sh -s
    cat <<NEXT

The Pi is restarting. Now:
  1. Unplug the cable from this computer.
  2. Join the Wi-Fi "$SSID".
  3. Within 10 minutes:  scripts/pi-router.sh confirm root@$LAN_IP
  4. Then plug the cable from your old router into the Pi.
Without step 3 the Pi goes back to its old settings by itself.
NEXT
    ;;
  confirm)
    HOST="${2:-root@$LAN_IP}"
    ssh "$HOST" 'f=/etc/rustylab-router
      [ -f $f/pending ] || { echo "Nothing to confirm (already confirmed, or the old settings are back)."; exit 1; }
      rm -f $f/pending
      /etc/init.d/rustylab-router-undo disable; rm -f /etc/init.d/rustylab-router-undo
      echo "Confirmed. The new settings stay; a copy of the old ones is in $f/backup."'
    ;;
  *) sed -n '2,9s/^# \{0,1\}//p' "$0" >&2; exit 1 ;;
esac
