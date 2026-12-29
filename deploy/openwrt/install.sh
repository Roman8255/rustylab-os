#!/bin/sh
# Installs or upgrades the router agent on an OpenWrt router over SSH. Settings and password stay.
#   deploy/openwrt/install.sh root@192.168.1.1 dist                       the fitting package from a folder
#   deploy/openwrt/install.sh root@192.168.1.1 dist/rustylab-agent_….ipk  this package
#   deploy/openwrt/install.sh root@192.168.1.1 dist/rustylab-os           only the static program (no package)
# The browser console goes with it: the package rustylab-web of the same version from the same folder,
# or for the program alone the folder "web" beside it. RUSTYLAB_WEB=no keeps a small router with the
# agent alone and removes a console that is there.
# A password as third argument, or in RUSTYLAB_PASSWORD, is set as the password of the console.
set -eu
HOST="${1:?router, e.g. root@192.168.1.1}"
FILE="${2:?package, folder with packages, or the built rustylab-os file}"
PASS="${3:-${RUSTYLAB_PASSWORD:-}}"
HERE="$(cd "$(dirname "$0")" && pwd)"
WEB="${RUSTYLAB_WEB:-yes}"
case "$WEB" in yes|no) ;; *) echo "RUSTYLAB_WEB is yes or no." >&2; exit 1 ;; esac
case "$PASS" in
  *'
'*) echo "The password must be one line." >&2; exit 1 ;;
esac

# One SSH connection for all steps, so that it asks for the router's password only once.
TMP="$(mktemp -d /tmp/rustylab.XXXXXX)"
on_router() { ssh -o ControlMaster=auto -o "ControlPath=$TMP/ssh" -o ControlPersist=60 "$HOST" "$1"; }
cleanup() {
  [ ! -S "$TMP/ssh" ] || ssh -o "ControlPath=$TMP/ssh" -O exit "$HOST" 2>/dev/null || true
  rm -rf "$TMP"
}
trap cleanup EXIT
trap 'exit 1' INT TERM

# shellcheck disable=SC2016 # runs on the router
INFO="$(on_router '. /etc/openwrt_release
  if command -v apk >/dev/null; then m=apk; else m=ipk; fi
  if [ -s /lib/apk/packages/rustylab-agent.list ] || [ -s /usr/lib/opkg/info/rustylab-agent.list ]; then p=yes; else p=no; fi
  if [ -s /lib/apk/packages/rustylab-web.list ] || [ -s /usr/lib/opkg/info/rustylab-web.list ]; then w=yes; else w=no; fi
  v="$([ $m = apk ] || opkg list-installed rustylab-agent | cut -d" " -f3)"
  echo "$DISTRIB_ARCH $m $p $w $(uname -m) $v"' </dev/null)"
read -r ARCH KIND PACKAGED WEBPKG MACHINE INSTALLED <<EOF
$INFO
EOF
[ -n "${MACHINE:-}" ] || { echo "$HOST does not look like an OpenWrt router." >&2; exit 1; }

if [ -d "$FILE" ]; then
  DIR="$FILE"
  # the newest one, should there be several versions
  FILE="$(find "$DIR" -maxdepth 1 -name "rustylab-agent_*_$ARCH.$KIND" | sort -V | tail -n 1)"
  [ -n "$FILE" ] || FILE="$DIR/rustylab-os"
fi
[ -f "$FILE" ] || {
  echo "Nothing for this router ($ARCH, .$KIND) in ${DIR:-$FILE}. Build it first: scripts/build-package.sh" >&2
  echo "Supported are x86_64, aarch64_generic and aarch64_cortex-a53, -a72 and -a76." >&2
  exit 1
}

case "$FILE" in
  *.ipk|*.apk)
    case "$FILE" in
      *_"$ARCH.$KIND") ;;
      *) echo "This router needs a package that ends in _$ARCH.$KIND" >&2; exit 1 ;;
    esac
    if [ "$KIND" = apk ]; then add="apk add --allow-untrusted"; del="apk del"; all=noarch; else add="opkg install"; del="opkg remove"; all=all; fi
    # the console of the same version as the agent, never just the newest one
    version="$(basename "$FILE")"
    version="${version#rustylab-agent_}"
    version="${version%_"$ARCH.$KIND"}"
    # opkg leaves a package of the installed version as it is, also when it was built anew
    if [ "$KIND" = ipk ] && [ "$INSTALLED" = "$version" ]; then add="$add --force-reinstall"; fi
    web="$(dirname "$FILE")/rustylab-web_${version}_$all.$KIND"
    if [ "$WEB" = no ]; then
      web=
    elif [ ! -f "$web" ]; then
      [ "$WEBPKG" = no ] || {
        echo "The browser console is installed on this router, but there is no $web" >&2
        echo "Build it (scripts/package-openwrt.sh), or remove the console with RUSTYLAB_WEB=no." >&2
        exit 1
      }
      echo "No $(basename "$web"): installing the agent without the browser console."
      web=
    fi
    if [ "$WEB" = no ] && [ "$WEBPKG" = yes ]; then
      echo "Removing the browser console"
      on_router "$del rustylab-web" </dev/null
    fi
    second=
    if [ -n "$web" ]; then
      second="/tmp/rustylab-web.$KIND"
      on_router "cat > $second" < "$web"
    fi
    echo "Installing $(basename "$FILE")${web:+ and $(basename "$web")}"
    # in one command: the package manager must not see one version without the other
    on_router "f=/tmp/rustylab-agent.$KIND; cat > \$f && $add \$f $second; r=\$?; rm -f \$f $second; exit \$r" < "$FILE"
    ;;
  *)
    [ "$PACKAGED" = no ] || { echo "The package is installed on this router. Upgrade it with a package: scripts/package-openwrt.sh" >&2; exit 1; }
    # byte 18 of the program says for which processor it is
    case "$(od -An -tu1 -j18 -N1 "$FILE" | tr -d ' ')" in
      62) for_machine=x86_64 ;;
      183) for_machine=aarch64 ;;
      *) for_machine=unknown ;;
    esac
    [ "$for_machine" = "$MACHINE" ] || { echo "$FILE is for $for_machine, the router is $MACHINE" >&2; exit 1; }
    echo "Copying $(basename "$FILE") without a package"
    stage="$TMP/root"
    mkdir -p "$stage/usr/bin" "$stage/usr/share/rpcd/acl.d"
    cp -R "$HERE/files/." "$stage/"
    cp "$HERE/rustylab-acl.json" "$stage/usr/share/rpcd/acl.d/rustylab.json"
    cp "$FILE" "$stage/usr/bin/rustylab-os"
    find "$stage" -type d -exec chmod 755 {} +
    find "$stage" -type f -exec chmod 644 {} +
    chmod 600 "$stage/etc/config/rustylab"
    chmod 755 "$stage/usr/bin/rustylab-os" "$stage/etc/init.d/rustylab-agent" "$stage/usr/libexec/rpcd/rustylab"
    webdir="$(dirname "$FILE")/web"
    if [ "$WEB" = yes ]; then
      for f in index.html boot.js app.js.gz app.wasm.gz; do [ -f "$webdir/$f" ] || WEB=no; done
      [ "$WEB" = yes ] || echo "No browser console in $webdir (scripts/build-web.sh $webdir makes it): installing the agent without it."
    fi
    if [ "$WEB" = yes ]; then
      echo "With the browser console from $webdir"
      mkdir -p "$stage/usr/share/rustylab/web"
      for f in index.html boot.js app.js.gz app.wasm.gz; do
        cp "$webdir/$f" "$stage/usr/share/rustylab/web/$f"
        chmod 644 "$stage/usr/share/rustylab/web/$f"
      done
    fi
    # Everything is copied beside first and then moved: a running program cannot be written over,
    # and a broken connection leaves the old files whole.
    # shellcheck disable=SC2016 # runs on the router
    COPYFILE_DISABLE=1 tar --format ustar -C "$stage" -cf - . | on_router '
      set -e
      new=/etc/.rustylab-new
      # an old console does not fit the new program, and its room is needed
      rm -rf "$new" /usr/share/rustylab/web
      mkdir -m 700 "$new"
      tar -xf - -C "$new"
      chown -R 0:0 "$new"
      [ ! -f /etc/config/rustylab ] || rm "$new/etc/config/rustylab"
      cd "$new"
      page=./usr/share/rustylab/web/index.html
      find . -type f ! -path "$page" | while read -r f; do
        mkdir -p "/$(dirname "$f")"
        mv -f "$f" "/$f"
      done
      [ ! -f "$page" ] || mv -f "$page" "/$page"
      cd /
      rm -rf "$new" /tmp/luci-indexcache /tmp/luci-indexcache.* /tmp/luci-modulecache
      sh /etc/uci-defaults/90-rustylab && rm -f /etc/uci-defaults/90-rustylab
      [ ! -x /etc/init.d/rpcd ] || /etc/init.d/rpcd reload || true
      /etc/init.d/rustylab-agent enable
      /etc/init.d/rustylab-agent start'
    ;;
esac

if [ -n "$PASS" ]; then
  printf '%s\n' "$PASS" | on_router '/etc/init.d/rustylab-agent set_password'
fi
# shellcheck disable=SC2016 # runs on the router
on_router '
  . /lib/functions/network.sh
  if [ ! -s /etc/rustylab/password ]; then
    echo "Installed. Set a password for the console: ssh to the router, then /etc/init.d/rustylab-agent set_password"
  elif network_get_ipaddr a "$(uci -q get rustylab.agent.interface)"; then
    echo "Open http://$a:$(uci -q get rustylab.agent.port)/ (user: anything, password: the one you chose)"
  fi
  command -v tcpdump >/dev/null || echo "Packet capture (Traffic page) also needs the package tcpdump on the router."' </dev/null
