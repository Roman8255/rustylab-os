#!/bin/sh
# Contents of the OpenWrt packages in /pkg, read with tar and apk-tools 3. See scripts/check-package.sh.
set -eu

fail() { echo "FAIL: $1" >&2; exit 1; }

cat > /tmp/want <<'EOF'
-rw------- /etc/config/rustylab
-rw-r--r-- /etc/uci-defaults/90-rustylab
-rw-r--r-- /lib/upgrade/keep.d/rustylab
-rw-r--r-- /usr/share/luci/menu.d/luci-app-rustylab.json
-rw-r--r-- /usr/share/rpcd/acl.d/luci-app-rustylab.json
-rw-r--r-- /usr/share/rpcd/acl.d/rustylab.json
-rw-r--r-- /www/luci-static/resources/view/rustylab/settings.js
-rwxr-xr-x /etc/init.d/rustylab-agent
-rwxr-xr-x /usr/bin/rustylab-os
-rwxr-xr-x /usr/libexec/rpcd/rustylab
EOF
n=0
for f in /pkg/rustylab-agent_*.ipk /pkg/rustylab-agent_*.apk; do
  [ -f "$f" ] || fail "no packages"
  name="${f##*/}"
  arch="${name%.*}"; arch="${arch#rustylab-agent_*_}"
  rm -rf /tmp/x && mkdir -p /tmp/x/root && cd /tmp/x
  case "$f" in
    *.ipk)
      [ "$(tar -tzf "$f" | tr '\n' ' ')" = "./debian-binary ./data.tar.gz ./control.tar.gz " ] || fail "$name: parts"
      tar -xzf "$f"
      [ "$(cat debian-binary)" = 2.0 ] || fail "$name: debian-binary"
      { tar -tvzf data.tar.gz; tar -tvzf control.tar.gz; tar -tvzf "$f"; } | awk '$2 != "0/0" && $2 != "root/root"' | grep . && fail "$name: owner"
      tar -xzf data.tar.gz -C root
      tar -xzf control.tar.gz
      grep -qx "Architecture: $arch" control || fail "$name: architecture"
      [ "$(cat conffiles)" = /etc/config/rustylab ] || fail "$name: conffiles"
      for s in preinst postinst postinst-pkg prerm prerm-pkg; do [ -x "$s" ] || fail "$name: $s"; done
      ;;
    *.apk)
      apk adbdump --allow-untrusted "$f" > dump
      grep -qx "  arch: $arch" dump || fail "$name: architecture"
      grep -E '^ +(user|group): ' dump | grep -v ': root$' && fail "$name: owner"
      for s in pre-install post-install post-upgrade pre-deinstall; do grep -q "^  $s: |" dump || fail "$name: $s"; done
      apk extract --allow-untrusted --destination root "$f" >/dev/null
      [ "$(cat root/lib/apk/packages/rustylab-agent.conffiles)" = /etc/config/rustylab ] || fail "$name: conffiles"
      rm -r root/lib/apk
      ;;
  esac
  (cd root && find . -type f -exec ls -l {} +) | awk '{sub(/^\./, "", $NF); print $1, $NF}' | sort > have
  diff /tmp/want have || fail "$name: files or modes"
  n=$((n + 1))
done
echo "$n packages have the right files, owners and modes"

[ "${WEB:-}" != no ] || exit 0
cat > /tmp/want <<'EOF'
-rw-r--r-- /usr/share/rustylab/web/app.js.gz
-rw-r--r-- /usr/share/rustylab/web/app.wasm.gz
-rw-r--r-- /usr/share/rustylab/web/boot.js
-rw-r--r-- /usr/share/rustylab/web/index.html
-rw-r--r-- /usr/share/rustylab/web/version
EOF
# every version of the agent has its console, in both formats
for f in /pkg/rustylab-agent_*; do
  v="${f##*/rustylab-agent_}"; v="${v%%_*}"
  case "$f" in *.ipk) web="rustylab-web_${v}_all.ipk" ;; *) web="rustylab-web_${v}_noarch.apk" ;; esac
  [ -f "/pkg/$web" ] || fail "no $web"
done
n=0
for f in /pkg/rustylab-web_*.ipk /pkg/rustylab-web_*.apk; do
  name="${f##*/}"
  v="${name#rustylab-web_}"; v="${v%_*}"
  rm -rf /tmp/x && mkdir -p /tmp/x/root && cd /tmp/x
  case "$f" in
    *.ipk)
      [ "$(tar -tzf "$f" | tr '\n' ' ')" = "./debian-binary ./data.tar.gz ./control.tar.gz " ] || fail "$name: parts"
      tar -xzf "$f"
      { tar -tvzf data.tar.gz; tar -tvzf control.tar.gz; tar -tvzf "$f"; } | awk '$2 != "0/0" && $2 != "root/root"' | grep . && fail "$name: owner"
      tar -xzf data.tar.gz -C root
      tar -xzf control.tar.gz
      grep -qx "Architecture: all" control || fail "$name: architecture"
      grep -qx "Depends: rustylab-agent (= $v)" control || fail "$name: depends"
      [ "$(echo p*)" = 'p*' ] || fail "$name: a console package has no scripts"
      ;;
    *.apk)
      apk adbdump --allow-untrusted "$f" > dump
      grep -qx "  arch: noarch" dump || fail "$name: architecture"
      grep -qE "^ +- rustylab-agent=$v\$" dump || fail "$name: depends"
      grep -E '^ +(user|group): ' dump | grep -v ': root$' && fail "$name: owner"
      grep -q '^scripts:' dump && fail "$name: a console package has no scripts"
      apk extract --allow-untrusted --destination root "$f" >/dev/null
      [ -s root/lib/apk/packages/rustylab-web.list ] || fail "$name: list"
      rm -r root/lib/apk
      ;;
  esac
  (cd root && find . -type f -exec ls -l {} +) | awk '{sub(/^\./, "", $NF); print $1, $NF}' | sort > have
  diff /tmp/want have || fail "$name: files or modes"
  cd root/usr/share/rustylab/web
  [ "$(cat version)" = "$v" ] || fail "$name: version file"
  gzip -dc app.wasm.gz > /tmp/x/wasm || fail "$name: app.wasm.gz"
  gzip -dc app.js.gz > /tmp/x/js || fail "$name: app.js.gz"
  # the address the page asks for is made from the content (git's hash), see scripts/build-web.sh
  cat /tmp/x/wasm /tmp/x/js boot.js > /tmp/x/all
  made="$({ printf 'blob %s\0' "$(wc -c < /tmp/x/all | tr -d ' ')"; cat /tmp/x/all; } | sha1sum | cut -c1-16)"
  grep -q "boot.js?v=$made\"" index.html || fail "$name: the files do not belong together"
  n=$((n + 1))
done
echo "$n console packages are complete and depend on their agent"
