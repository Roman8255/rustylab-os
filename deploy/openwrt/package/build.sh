#!/bin/sh
# Builds the OpenWrt packages of the router agent without the OpenWrt SDK. Runs as root inside
# docker/package.Dockerfile (needs GNU tar and apk-tools 3); start it with scripts/package-openwrt.sh.
#   build.sh <static program> <version> <output folder> <OpenWrt architecture>...
# Both formats are laid out like the official packages: an .ipk is a gzip tar of debian-binary,
# data.tar.gz and control.tar.gz; an .apk carries its lists in /lib/apk/packages.
set -eu
umask 022

BIN="$1"
VERSION="$2"
OUT="$3"
shift 3
HERE="$(cd "$(dirname "$0")/.." && pwd)"
NAME=rustylab-agent
SUMMARY="RustyLab OS router agent: web console for this router"
URL=https://github.com/Roman8255/rustylab-os
CONFFILE=/etc/config/rustylab
SOURCE_DATE_EPOCH="${SOURCE_DATE_EPOCH:-0}"
export SOURCE_DATE_EPOCH

WORK="$(mktemp -d)"
trap 'rm -rf "$WORK"' EXIT
mkdir -p "$OUT"

# ---- the files as they will be on the router ----
ROOT="$WORK/root"
put() { install -D -m "$1" "$2" "$ROOT$3"; }
put 755 "$BIN" /usr/bin/rustylab-os
(cd "$HERE/files" && find . -type f) | sed 's/^\.//' | sort > "$WORK/files"
while read -r f; do
  case "$f" in
    /etc/init.d/*|/usr/libexec/*) mode=755 ;;
    /etc/config/*) mode=600 ;;
    *) mode=644 ;;
  esac
  put "$mode" "$HERE/files$f" "$f"
done < "$WORK/files"
put 644 "$HERE/rustylab-acl.json" /usr/share/rpcd/acl.d/rustylab.json
size="$(find "$ROOT" -type f -exec cat {} + | wc -c | tr -d ' ')"
(cd "$ROOT" && find . -type f) | sed 's/^\.//' | sort > "$WORK/list"

pack() { # pack <folder> <file> [names, in this order]
  from="$1"; file="$2"; shift 2
  [ "$#" -gt 0 ] || set -- .
  tar --format=gnu --numeric-owner --owner=0 --group=0 --sort=name --mtime="@$SOURCE_DATE_EPOCH" -C "$from" -cf - "$@" | gzip -9n > "$file"
}

wrapper() { # the start of the scripts, as the OpenWrt build puts into every package
  cat <<EOF
#!/bin/sh
[ "\${IPKG_NO_SCRIPT}" = "1" ] && exit 0
[ -s \${IPKG_INSTROOT}/lib/functions.sh ] || exit 0
. \${IPKG_INSTROOT}/lib/functions.sh
EOF
}

# ---- .ipk ----
ipk() {
  arch="$1"
  dir="$WORK/ipk-$arch"
  mkdir -p "$dir/control" "$dir/out"
  cat > "$dir/control/control" <<EOF
Package: $NAME
Version: $VERSION
Architecture: $arch
Maintainer: RustyLab OS <$URL>
License: MIT
Section: admin
URL: $URL
Installed-Size: $size
Description:  $SUMMARY
EOF
  echo "$CONFFILE" > "$dir/control/conffiles"
  { wrapper; echo 'default_postinst $0 $@'; } > "$dir/control/postinst"
  { wrapper; echo 'default_prerm $0 $@'; } > "$dir/control/prerm"
  for s in preinst postinst-pkg prerm-pkg; do cp "$HERE/package/$s" "$dir/control/$s"; done
  chmod 755 "$dir/control"/p*
  echo 2.0 > "$dir/out/debian-binary"
  pack "$ROOT" "$dir/out/data.tar.gz"
  pack "$dir/control" "$dir/out/control.tar.gz"
  pack "$dir/out" "$OUT/${NAME}_${VERSION}_$arch.ipk" ./debian-binary ./data.tar.gz ./control.tar.gz
}

# ---- .apk ----
apk_scripts() {
  s="$WORK/scripts"
  mkdir -p "$s"
  names='export root="${IPKG_INSTROOT}"
export pkgname="'"$NAME"'"'
  cp "$HERE/package/preinst" "$s/pre-install"
  { wrapper; echo "$names"; echo default_postinst; cat "$HERE/package/postinst-pkg"; } > "$s/post-install"
  { echo '#!/bin/sh'; echo 'export PKG_UPGRADE=1'; sed 1d "$s/post-install"; } > "$s/post-upgrade"
  { wrapper; echo "$names"; cat "$HERE/package/prerm-pkg"; echo default_prerm; } > "$s/pre-deinstall"
  lists="$WORK/apkroot/lib/apk/packages"
  cp -R "$ROOT" "$WORK/apkroot"
  mkdir -p "$lists"
  cp "$WORK/list" "$lists/$NAME.list"
  echo "$CONFFILE" > "$lists/$NAME.conffiles"
  echo "$CONFFILE $(sha256sum "$ROOT$CONFFILE" | cut -d' ' -f1)" > "$lists/$NAME.conffiles_static"
  find "$WORK/apkroot" -exec touch -h -d "@$SOURCE_DATE_EPOCH" {} +
}

apk_file() {
  arch="$1"
  s="$WORK/scripts"
  apk mkpkg --files "$WORK/apkroot" --output "$OUT/${NAME}_${VERSION}_$arch.apk" \
    --info "name:$NAME" --info "version:$VERSION" --info "arch:$arch" --info "description:$SUMMARY" \
    --info license:MIT --info "url:$URL" --info "maintainer:RustyLab OS <$URL>" --info "origin:$NAME" \
    --script "pre-install:$s/pre-install" --script "post-install:$s/post-install" \
    --script "post-upgrade:$s/post-upgrade" --script "pre-deinstall:$s/pre-deinstall"
}

apk_scripts
for a in "$@"; do
  ipk "$a"
  apk_file "$a"
done
