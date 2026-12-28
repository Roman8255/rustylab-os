#!/bin/sh
# Runs on the Pi, started by scripts/pi-router.sh, which puts SSID, KEY, LAN_IP and COUNTRY in front.
# eth0 becomes the internet side, the built-in Wi-Fi the home network.
set -eu
: "${SSID:?}" "${KEY:?}" "${LAN_IP:?}" "${COUNTRY:?}"
CONF="${CONF:-/etc/config}"
DIR="${DIR:-/etc/rustylab-router}"
UNDO="${UNDO:-/etc/init.d/rustylab-router-undo}"
stop() { echo "Nothing changed: $1" >&2; exit 1; }

# everything that could leave the Pi unreachable is checked before the first change
[ -e /sys/class/net/eth0 ] || [ -n "${TEST:-}" ] || stop "there is no eth0."
[ -x /usr/sbin/hostapd ] || [ -x /usr/sbin/wpad ] || [ -n "${TEST:-}" ] || stop "hostapd (package wpad) is not installed."
[ -s "$CONF/wireless" ] || wifi config >/dev/null 2>&1 || true
radio="$(uci -q show wireless | sed -n 's/^wireless\.\([^.=]*\)=wifi-device$/\1/p' | head -n 1)"
[ -n "$radio" ] || stop "OpenWrt found no Wi-Fi card."
uci -q get firewall.@zone[0] >/dev/null || stop "there is no firewall configuration."

# a second run before confirming must not overwrite the copy of the working settings
mkdir -p "$DIR"
if [ ! -f "$DIR/pending" ]; then
  rm -rf "$DIR/backup"; mkdir -p "$DIR/backup"
  for f in network wireless firewall dhcp; do cp "$CONF/$f" "$DIR/backup/$f"; done
fi

cat >"$UNDO" <<UNDO_END
#!/bin/sh /etc/rc.common
# Puts the old network settings back unless scripts/pi-router.sh confirm removes $DIR/pending.
START=99
start() {
	[ -f $DIR/pending ] || return 0
	( sleep \${UNDO_AFTER:-600}
	  [ -f $DIR/pending ] || exit 0
	  cp $DIR/backup/* $CONF/ && rm -f $DIR/pending && { $UNDO disable; sync; reboot; } ) >/dev/null 2>&1 </dev/null &
}
UNDO_END
chmod 755 "$UNDO"
"$UNDO" enable
touch "$DIR/pending"

# home network: the Wi-Fi only, so the cable port is free for the internet side
i=0
while uci -q get "network.@device[$i]" >/dev/null; do
  if [ "$(uci -q get "network.@device[$i].name")" = br-lan ]; then
    uci -q delete "network.@device[$i].ports" || true
    uci set "network.@device[$i].bridge_empty=1"
  fi
  i=$((i + 1))
done
uci set network.lan=interface
uci set network.lan.proto=static
uci set network.lan.device=br-lan
for o in ipaddr netmask gateway dns; do uci -q delete "network.lan.$o" || true; done
uci set network.lan.ipaddr="$LAN_IP"
uci set network.lan.netmask=255.255.255.0
if ! uci -q show network | grep -q "\.name='br-lan'"; then
  d="$(uci add network device)"; uci set "network.$d.name=br-lan"
  uci set "network.$d.type=bridge"; uci set "network.$d.bridge_empty=1"
fi

uci set network.wan=interface
uci set network.wan.device=eth0
uci set network.wan.proto=dhcp
uci set network.wan6=interface
uci set network.wan6.device=eth0
uci set network.wan6.proto=dhcpv6

uci set dhcp.lan=dhcp
uci set dhcp.lan.interface=lan
uci -q delete dhcp.lan.ignore || true
uci -q get dhcp.lan.start >/dev/null || { uci set dhcp.lan.start=100; uci set dhcp.lan.limit=150; uci set dhcp.lan.leasetime=12h; }

# the firewall zone "wan" must exist, hold the new interface and hide the home network behind it
i=0; wan=""; lan=""
while uci -q get "firewall.@zone[$i]" >/dev/null; do
  case "$(uci -q get "firewall.@zone[$i].name")" in wan) wan="firewall.@zone[$i]" ;; lan) lan=1 ;; esac
  i=$((i + 1))
done
[ -n "$lan" ] || { z="$(uci add firewall zone)"; uci set "firewall.$z.name=lan"; uci add_list "firewall.$z.network=lan"
  for o in input output forward; do uci set "firewall.$z.$o=ACCEPT"; done; }
[ -n "$wan" ] || { z="$(uci add firewall zone)"; wan="firewall.$z"; uci set "$wan.name=wan"; uci set "$wan.input=REJECT"
  uci set "$wan.output=ACCEPT"; uci set "$wan.forward=DROP"; }
for n in wan wan6; do
  uci -q get "$wan.network" | tr ' ' '\n' | grep -qx "$n" || uci add_list "$wan.network=$n"
done
uci set "$wan.masq=1"
uci set "$wan.mtu_fix=1"
uci -q show firewall | grep -q "\.dest='wan'" || {
  f="$(uci add firewall forwarding)"; uci set "firewall.$f.src=lan"; uci set "firewall.$f.dest=wan"; }

# one access point on the built-in card, WPA2 (the Pi's card is not reliable with WPA3)
uci set "wireless.$radio.disabled=0"
uci set "wireless.$radio.country=$COUNTRY"
ap="default_$radio"
uci set "wireless.$ap=wifi-iface"
uci set "wireless.$ap.device=$radio"
uci set "wireless.$ap.mode=ap"
uci set "wireless.$ap.network=lan"
uci set "wireless.$ap.ssid=$SSID"
uci set "wireless.$ap.encryption=psk2"
uci set "wireless.$ap.key=$KEY"
uci set "wireless.$ap.disabled=0"

for f in network wireless firewall dhcp; do uci commit "$f"; done
sync
echo "Settings written. Restarting the Pi."
# after the ssh session has ended
[ -n "${TEST:-}" ] || start-stop-daemon -S -b -x /bin/sh -- -c 'sleep 3; reboot'
