#!/bin/sh
# Life of the packages on a real OpenWrt system: install, password, use, upgrade, backup, removal; the
# agent alone as on a small router, and with the browser console (rustylab-web).
# Runs inside an OpenWrt container that has its own init running; scripts/e2e-package.sh starts it.
#   package-test.sh <OpenWrt architecture>
# /pkg holds two versions (r1, r2 with another program and console) and the service file of the
# first installer.
set -u

ARCH="$1"
NAME=rustylab-agent
INIT=/etc/init.d/rustylab-agent
PW='e2e "only" $pass'
LOG=/tmp/package-test.log

fail() {
  echo "FAIL: $1" >&2
  [ ! -s "$LOG" ] || { echo "--- last command:"; cat "$LOG"; } >&2
  { echo "--- system log:"; logread | grep -i rustylab | tail -n 15; } >&2
  exit 1
}
ok() { echo "ok: $1"; }
quiet() { "$@" > "$LOG" 2>&1; }

if command -v apk >/dev/null; then
  KIND=apk
  # the package lists are not needed; without them the test does not touch the internet
  rm -f /etc/apk/repositories.d/*
  add() { quiet apk add --allow-untrusted --no-network "$@"; }
  again() { quiet apk fix --allow-untrusted --no-network --reinstall "$NAME" || quiet apk add --allow-untrusted --no-network "$1"; }
  uninstall() { quiet apk del --no-network "$@"; }
else
  KIND=ipk
  add() { quiet opkg install "$@"; }
  again() { quiet opkg install --force-reinstall "$1"; }
  uninstall() { quiet opkg remove "$@"; }
fi
WEBDIR=/usr/share/rustylab/web
# both packages go in one command
remove() { if [ -e $WEBDIR/version ]; then uninstall rustylab-web "$NAME"; else uninstall "$NAME"; fi; }
web() { case "$KIND" in apk) echo "/pkg/rustylab-web_"*"-$1_noarch.apk" ;; *) echo "/pkg/rustylab-web_"*"-$1_all.ipk" ;; esac; }
page() { uclient-fetch -q -T 5 -O - --user=admin --password="$PW" "http://192.168.1.1:4180/"; }
console() { page | grep -q '/console/boot.js?v='; }
light() { page | grep -q 'id="overview"'; }
pkg() { set -- "/pkg/${NAME}"_*"-$1_$ARCH.$KIND"; echo "$1"; }

pid() { pgrep -f '^/usr/bin/rustylab-os --serve'; }
listening() { netstat -ltn | awk '{print $4}' | grep "$1"; }
code() { # code <url> [password]
  if [ "$#" -gt 1 ]; then out="$(uclient-fetch -T 5 -O /dev/null --user=admin --password="$2" "$1" 2>&1)" && echo 200 && return
  else out="$(uclient-fetch -T 5 -O /dev/null "$1" 2>&1)" && echo 200 && return; fi
  case "$out" in *401*) echo 401 ;; *) echo "none ($out)" ;; esac
}
# until_true <what> <command...> : up to 15 seconds
until_true() {
  what="$1"; shift; i=0
  while [ "$i" -lt 75 ]; do "$@" >/dev/null 2>&1 && return 0; sleep 0.2 2>/dev/null || sleep 1; i=$((i + 1)); done
  fail "$what"
}
no_agent() { ! pid; }
new_pid() { p="$(pid)" && [ -n "$p" ] && [ "$p" != "$1" ]; }
answers() { [ "$(code "http://$1/" "$PW")" = 200 ]; }
mode() { ls -ld "$1" | cut -c1-10; }
arg() { tr '\0' '\n' < "/proc/$(pid)/cmdline" | grep -A1 -x -e "$1" | tail -n 1; }
rpc() { ubus call rustylab "$@"; }

# ---- installation without a password ----
add "$(pkg r1)" || fail "install"
grep -q 'no password yet' "$LOG" || logread | grep -q 'no password yet' || fail "the installation does not say how to set a password"
sleep 1
no_agent && ! listening ':4180$' || fail "something listens without a password"
[ "$(mode /etc/rustylab)" = drwx------ ] || fail "mode of /etc/rustylab"
[ "$(mode /etc/config/rustylab)" = -rw------- ] || fail "mode of the settings"
[ ! -e /etc/uci-defaults/90-rustylab ] || fail "the first-run script is still there"
[ -z "$(find /usr/bin/rustylab-os $INIT /etc/config/rustylab /usr/libexec/rpcd/rustylab /www/luci-static/resources/view/rustylab \( -perm -002 -o ! -user root -o ! -group root \))" ] || fail "owner or mode of the files"
$INIT enabled || fail "the service is not enabled"
printf '\n' > /tmp/empty
for f in /tmp/empty /no/such/file; do
  ! quiet /usr/bin/rustylab-os --serve --listen 192.168.1.1:4180 --password-file "$f" || fail "listened with the password file $f"
done
ok "installs without a password and then does not listen"

# ---- password over the interface of LuCI ----
until_true "rpcd does not know the rustylab object" rpc status
rpc status | jsonfilter -e '@.password' | grep -qx false || fail "status before"
for bad in '' '   '; do
  rpc set_password "{\"password\":\"$bad\"}" | grep -q false || fail "an empty password was taken"
done
rpc set_password '{"password":"two\nlines"}' | grep -q false || fail "a password of two lines was taken"
[ ! -e /etc/rustylab/password ] || fail "a refused password was written"
rpc set_password '{"password":"e2e \"only\" $pass"}' | grep -q true || fail "set_password"
until_true "does not start with a password" answers 192.168.1.1:4180
[ "$(rpc status | jsonfilter -e '@.running' -e '@.password' -e '@.address' -e '@.port' | tr '\n' ' ')" = "1 1 192.168.1.1 4180 " ] ||
  [ "$(rpc status | jsonfilter -e '@.running' -e '@.password' -e '@.address' -e '@.port' | tr '\n' ' ')" = "true true 192.168.1.1 4180 " ] || fail "status: $(rpc status)"
[ "$(code http://192.168.1.1:4180/)" = 401 ] || fail "no 401 without a password"
[ "$(code http://192.168.1.1:4180/api/status wrong)" = 401 ] || fail "no 401 with a wrong password"
[ "$(listening ':4180$')" = 192.168.1.1:4180 ] || fail "listens on: $(listening ':4180$')"
[ "$(mode /etc/rustylab/password)" = -rw------- ] || fail "mode of the password file"
# the text to look for comes from a file, or the search would find itself in the process list
printf '%s\n' 'only" $pass' > /tmp/secret
! { ps w; cat /proc/[0-9]*/environ 2>/dev/null; ubus call service list; uci show; rpc status; logread; } | grep -qF -f /tmp/secret || fail "the password is visible"
ok "200 with the password, 401 without; only on the LAN address; the password is not visible"

# ---- the browser console ----
light || fail "without the console package the page at / is not the light one"
[ "$(code http://192.168.1.1:4180/console/app.wasm "$PW")" != 200 ] || fail "a console without its package"
p="$(pid)"
add "$(web r1)" || fail "install of the console"
console || fail "the console is not served: $(page | head -n 5)"
for f in boot.js app.js app.wasm; do
  [ "$(code "http://192.168.1.1:4180/console/$f?v=1" "$PW")" = 200 ] || fail "$f is not served"
  [ "$(code "http://192.168.1.1:4180/console/$f?v=1")" = 401 ] || fail "$f without a password"
done
[ "$(code http://192.168.1.1:4180/)" = 401 ] || fail "the console page without a password"
[ "$(pid)" = "$p" ] || fail "the console needed a restart of the agent"
[ -z "$(find $WEBDIR -type f \( -perm -022 -o ! -user root \))" ] || fail "owner or mode of the console"
! uninstall "$NAME" || [ -x /usr/bin/rustylab-os ] || fail "the agent was removed from under its console"
[ -x /usr/bin/rustylab-os ] && console || fail "removing the agent alone broke the console"
if [ "$KIND" = apk ]; then add "$(pkg r1)" "$(web r1)" || fail "install both again"; fi
uninstall rustylab-web || fail "removal of the console"
light && [ ! -e $WEBDIR/index.html ] && [ ! -e $WEBDIR/app.wasm.gz ] || fail "the console is still there"
add "$(web r1)" && console || fail "the console does not come back"
ok "the console package: served with a password, removed cleanly, the light page without it"

# ---- rights in LuCI ----
sid="$(ubus call session create '{"timeout":60}' | jsonfilter -e '@.ubus_rpc_session')"
allowed() { ubus call session access "{\"ubus_rpc_session\":\"$sid\",\"scope\":\"ubus\",\"object\":\"rustylab\",\"function\":\"$1\"}" | jsonfilter -e '@.access' | grep -qE '^(1|true)$'; }
! allowed status && ! allowed set_password || fail "a session without rights may use the rustylab object"
for f in /usr/share/rpcd/acl.d/luci-app-rustylab.json /usr/share/rpcd/acl.d/rustylab.json /usr/share/luci/menu.d/luci-app-rustylab.json; do
  jsonfilter -i "$f" -e '@' >/dev/null || fail "$f is not valid JSON"
done
! grep -q /etc/rustylab /usr/share/rpcd/acl.d/luci-app-rustylab.json || fail "LuCI may read the password file"
ok "LuCI rights"

# ---- reload, settings, networks ----
p="$(pid)"
$INIT reload; sleep 1
[ "$(pid)" = "$p" ] || fail "a reload restarted an unchanged agent"
reload_config # the first call only notes the present state
uci set rustylab.agent.port=4181; uci commit rustylab; reload_config
until_true "a new port is not used" answers 192.168.1.1:4181
! listening ':4180$' || fail "still listens on the old port"
p="$(pid)"
uci set rustylab.agent.enabled=0; uci commit rustylab; reload_config
until_true "enabled=0 does not stop it" no_agent
uci set rustylab.agent.enabled=1; uci commit rustylab; reload_config
until_true "enabled=1 does not start it" answers 192.168.1.1:4181
ok "follows its settings; a reload without a change keeps it running"

# the internet side: an empty bridge, because that needs no second network card
uci batch <<EOF
set network.rlwan=device
set network.rlwan.name=rlwan
set network.rlwan.type=bridge
set network.rlwan.bridge_empty=1
set network.wan=interface
set network.wan.device=rlwan
set network.wan.proto=static
set network.wan.ipaddr=192.0.2.2
set network.wan.netmask=255.255.255.0
set network.wan.gateway=192.0.2.1
commit network
EOF
/etc/init.d/network reload
wan_is() { [ "$(arg --wan)" = "$1" ]; }
until_true "the internet device is not found" wan_is rlwan
[ "$(arg --lan)" = br-lan ] || fail "home device: $(arg --lan)"
[ -z "$(listening ':4181$' | grep -v '^192.168.1.1:')" ] || fail "listens on the internet side"
p="$(pid)"
ifdown wan; sleep 4
[ "$(pid)" = "$p" ] || fail "a dropped internet line restarted the agent"
ifup wan; sleep 4
[ "$(pid)" = "$p" ] || fail "the internet line coming back restarted the agent"
ok "finds the internet device; a dropped line does not restart the agent"

uci -q delete network.lan.ipaddr; uci set network.lan.ipaddr=192.168.77.1; uci set network.lan.netmask=255.255.255.0; uci commit network
/etc/init.d/network reload
until_true "does not follow a new LAN address" answers 192.168.77.1:4181
ok "follows a new LAN address"

# ---- easy setup moves the router: kept, or taken back ----
basic="$(ucode -e 'print(b64enc(ARGV[0]))' "admin:$PW" 2>/dev/null)"
[ -n "$basic" ] || basic="$(ucode -D "t=admin:$PW" -e 'print(b64enc(t))')"
# api <address> <method> <path> [json] : the body of the answer
api() {
  body="${4:-}"
  { printf '%s %s HTTP/1.1\r\nHost: x\r\nAuthorization: Basic %s\r\nContent-Type: application/json\r\nContent-Length: %s\r\nConnection: close\r\n\r\n%s' \
      "$2" "$3" "$basic" "${#body}" "$body"; sleep 3; } | nc "$1" 4181 | sed '1,/^.$/d'
}
# move <from> <to>
move() {
  token="$(api "$1" POST /api/confirm '{"op":"config.apply","target":"setup"}' | jsonfilter -e '@.token')"
  [ -n "$token" ] || fail "no confirmation token"
  sleep 1
  # not waited for: the answer may never arrive, the address it was asked at goes away
  api "$1" POST /api/setup "{\"mode\":\"router\",\"lan\":{\"ip\":\"$2\"},\"token\":\"$token\"}" > /tmp/moved 2>&1 &
  until_true "no console at the new address $2" answers "$2:4181"
  [ "$(api "$2" GET /api/safety | jsonfilter -e '@.pending')" = true ] || fail "nothing waits to be kept at $2"
}
keep() {
  id="$(api "$1" GET /api/safety | jsonfilter -e '@.id')"
  api "$1" POST /api/safety/keep "{\"id\":\"$id\"}" > "$LOG"
  grep -q '"ok":true' "$LOG" || fail "keep at $1"
}
# the addresses dnsmasq gives out have to be those of the network the router is in now
pool_in() { cat /var/etc/dnsmasq.conf.* | grep -q "^dhcp-range=.*$1\.100,$1\.249"; }

until_true "dnsmasq has no range before the change" pool_in 192.168.77
move 192.168.77.1 192.168.78.1
until_true "dnsmasq keeps the old range after a new address" pool_in 192.168.78
sleep 190
until_true "not kept, but the old address does not come back" answers 192.168.77.1:4181
[ "$(uci get network.lan.ipaddr)" = 192.168.77.1 ] || fail "not kept, but the settings stayed: $(uci get network.lan.ipaddr)"
until_true "dnsmasq keeps the new range after going back" pool_in 192.168.77
ok "easy setup: an address that is not kept is taken back, with console and DHCP"

move 192.168.77.1 192.168.78.1
keep 192.168.78.1
[ "$(api 192.168.78.1 GET /api/safety | jsonfilter -e '@.pending')" = false ] || fail "still pending after keep"
until_true "dnsmasq keeps the old range" pool_in 192.168.78
move 192.168.78.1 192.168.77.1
keep 192.168.77.1
[ "$(uci get network.lan.ipaddr)" = 192.168.77.1 ] || fail "the kept address is not in the settings"
ok "easy setup: a kept address stays"

# ---- upgrade, reinstall, backup ----
uci set firewall.rustylab_pause_024CAB00000A=rule; uci commit firewall
p="$(pid)"
# the agent alone must never serve the console of another version
if [ "$KIND" = apk ]; then
  ! add "$(pkg r2)" || fail "apk upgraded the agent away from its console"
  [ "$(cat $WEBDIR/version)" != "" ] && [ "$(pid)" = "$p" ] || fail "the refused upgrade changed something"
else
  add "$(pkg r2)" || fail "upgrade of the agent alone"
  grep -q 'console of another version' "$LOG" || fail "the upgrade does not say that the console is off"
  [ ! -e $WEBDIR/index.html ] || fail "the old console would be served by the new agent"
fi
add "$(pkg r2)" "$(web r2)" || fail "upgrade"
! grep -q rustylab_pause "$LOG" || fail "the upgrade talks about removal"
until_true "the upgrade does not start the new program" new_pid "$p"
until_true "no answer after the upgrade" answers 192.168.77.1:4181
[ "$(readlink "/proc/$(pid)/exe")" = /usr/bin/rustylab-os ] || fail "the old program is still running"
second() { case "$(cat $WEBDIR/version)" in *-r2) ;; *) return 1 ;; esac
  grep -q 'v=e2e2' $WEBDIR/index.html && grep -q 'second version' $WEBDIR/boot.js; }
second || fail "the console is not the one of the new version: $(cat $WEBDIR/version)"
page_of() { uclient-fetch -q -T 5 -O - --user=admin --password="$PW" "http://192.168.77.1:4181/"; }
page_of | grep -q 'boot.js?v=e2e2' || fail "the new console is not served"
again "$(pkg r2)" || fail "reinstall"
until_true "no answer after a reinstall" answers 192.168.77.1:4181
[ "$(uci get rustylab.agent.port)" = 4181 ] && [ "$(mode /etc/rustylab/password)" = -rw------- ] || fail "settings lost"
ok "upgrade and reinstall keep settings and password"

quiet sysupgrade -b /tmp/backup.tar.gz || fail "sysupgrade -b"
for f in etc/config/rustylab etc/rustylab/password; do
  tar -tzf /tmp/backup.tar.gz | grep -qx "$f" || fail "$f is not in the backup"
done
ok "the backup for a firmware upgrade has both files"

# ---- removal, with a capture running ----
cat > /usr/bin/tcpdump <<'EOF'
#!/bin/sh
# stand-in: a header, then silence, like tcpdump on a quiet line
printf '\324\303\262\241\002\000\004\000\000\000\000\000\000\000\000\000\100\006\000\000\001\000\000\000'
read -r x <> /tmp/quiet
EOF
chmod +x /usr/bin/tcpdump; mkfifo /tmp/quiet
auth="$(ucode -e 'print(b64enc(ARGV[0]))' "admin:$PW" 2>/dev/null)"
[ -n "$auth" ] || auth="$(ucode -D "t=admin:$PW" -e 'print(b64enc(t))')"
printf 'POST /api/traffic HTTP/1.1\r\nHost: x\r\nAuthorization: Basic %s\r\nContent-Type: application/json\r\nContent-Length: 18\r\nConnection: close\r\n\r\n{"action":"start"}' "$auth" > /tmp/request
nc 192.168.77.1 4181 < /tmp/request > "$LOG"
until_true "the capture does not run" pgrep -x tcpdump
remove || fail "removal"
grep -q rustylab_pause_024CAB00000A "$LOG" || fail "the removal does not name the rule that stays"
uci -q get firewall.rustylab_pause_024CAB00000A >/dev/null || fail "the removal took a pause rule away"
until_true "a process is left" no_agent
until_true "tcpdump is left" sh -c '! pgrep -x tcpdump'
! listening ':4181$' || fail "still listens"
[ ! -e $WEBDIR/index.html ] && [ ! -e $WEBDIR/app.wasm.gz ] && [ ! -e $WEBDIR/version ] || fail "files of the console are left"
[ ! -e /usr/bin/rustylab-os ] && [ ! -e $INIT ] && [ ! -e /usr/share/luci/menu.d/luci-app-rustylab.json ] && [ -z "$(find /etc/rc.d -name '*rustylab*')" ] || fail "files are left"
[ -z "$(ubus call service list '{"name":"rustylab-agent"}' | jsonfilter -e '@["rustylab-agent"]')" ] || fail "the service is left"
ok "removal leaves no process, names the paused devices and keeps their rules"

# ---- after a firmware upgrade: settings are there, the package is not ----
[ -f /etc/config/rustylab ] && [ -f /etc/rustylab/password ] || fail "the changed settings are gone after the removal"
add "$(pkg r2)" || fail "install over kept settings"
until_true "does not take up the kept settings" answers 192.168.77.1:4181
ok "a new installation takes up kept settings"

# ---- the first installer: files copied by hand, settings in a shell file ----
remove || fail "second removal"
rm -rf /etc/rustylab /etc/config/rustylab*
mkdir -p /etc/rustylab
cp /pkg/old.init $INIT; cp /pkg/old-program /usr/bin/rustylab-os; chmod 755 $INIT /usr/bin/rustylab-os
printf '%s\n' "RUSTYLAB_PASSWORD='$PW'" 'RUSTYLAB_LISTEN="0.0.0.0:4190"' 'export RUSTYLAB_WAN=rlwan' 'RUSTYLAB_LAN=br-lan' > /etc/rustylab/agent.env
$INIT enable; $INIT start
until_true "the old agent does not run" answers 192.168.77.1:4190
p="$(pid)"
# console files copied by hand, of no known version
mkdir -p $WEBDIR && echo old > $WEBDIR/index.html
printf '%s\n' 'RUSTYLAB_NOTE=$(touch /tmp/was-run)' >> /etc/rustylab/agent.env
add "$(pkg r1)" || fail "install over the first installer"
[ ! -e $WEBDIR/index.html ] || fail "a console copied by hand stays in front of the new agent"
until_true "the old agent is not replaced" new_pid "$p"
until_true "old settings are not used" answers 192.168.77.1:4190
[ "$(listening ':4190$')" = 192.168.77.1:4190 ] || fail "still listens on all addresses"
[ "$(uci get rustylab.agent.interface) $(uci get rustylab.agent.wan)" = "lan rlwan" ] || fail "old networks: $(uci show rustylab)"
grep -q -- --password-file $INIT || fail "the old service file is still there"
[ ! -e /tmp/was-run ] || fail "agent.env was run"
[ "$(cat /etc/rustylab/agent.env)" = 'RUSTYLAB_NOTE=$(touch /tmp/was-run)' ] && [ "$(mode /etc/rustylab/agent.env)" = -rw------- ] || fail "agent.env afterwards"
ok "takes over the first installer and its settings without running them"

# ---- leave a system as after the first installer, for the test of install.sh ----
remove || fail "third removal"
rm -rf /etc/rustylab /etc/config/rustylab*
mkdir -p /etc/rustylab
cp /pkg/old.init $INIT; cp /pkg/old-program /usr/bin/rustylab-os; chmod 755 $INIT /usr/bin/rustylab-os
printf '%s\n' "RUSTYLAB_PASSWORD='$PW'" 'RUSTYLAB_LISTEN=0.0.0.0:4190' > /etc/rustylab/agent.env
$INIT enable; $INIT start
until_true "the old agent does not run" answers 192.168.77.1:4190
