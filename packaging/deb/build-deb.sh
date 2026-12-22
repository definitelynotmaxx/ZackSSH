#!/usr/bin/env bash
#
# Build a Debian package for the ZackSSH desktop app with dpkg-deb.
#
# The package installs:
#   /usr/bin/zackssh                            the GUI binary
#   /usr/bin/zack                               the CLI (when built)
#   /usr/share/applications/zackssh.desktop
#   /usr/share/metainfo/com.zackssh.ZackSSH.metainfo.xml
#   /usr/share/icons/hicolor/...                the generated icon set
#
# The hicolor tree is produced by scripts/generate-icons.sh from the master
# SVG, so there is a single source of truth for the artwork.
#
# Requirements: the release binaries (cargo build --workspace --release) and
# the packaging tools (dpkg-deb and, ideally, dpkg-shlibdeps from dpkg-dev).
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$root"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' zack-app/Cargo.toml | head -n1)
if [ -z "$version" ]; then
  echo "build-deb.sh: cannot read the zack-app version" >&2
  exit 1
fi

arch=$(dpkg --print-architecture 2>/dev/null || echo amd64)
pkg=zackssh
stage="$root/target/deb/$pkg"
outdir="$root/target/deb"
deb="$outdir/${pkg}_${version}-1_${arch}.deb"

if [ ! -x target/release/zack-app ]; then
  echo "build-deb.sh: target/release/zack-app is missing; run 'cargo build --workspace --release' first" >&2
  exit 1
fi

rm -rf "$stage"
mkdir -p "$stage/DEBIAN" \
         "$stage/usr/bin" \
         "$stage/usr/share/applications" \
         "$stage/usr/share/metainfo" \
         "$stage/usr/share/doc/$pkg"

install -Dm755 target/release/zack-app "$stage/usr/bin/zackssh"
if [ -x target/release/zack ]; then
  install -Dm755 target/release/zack "$stage/usr/bin/zack"
fi
install -Dm644 packaging/linux/zackssh.desktop      "$stage/usr/share/applications/zackssh.desktop"
install -Dm644 packaging/linux/com.zackssh.ZackSSH.metainfo.xml "$stage/usr/share/metainfo/com.zackssh.ZackSSH.metainfo.xml"
install -Dm644 README.md                            "$stage/usr/share/doc/$pkg/README.md"

# Icon set -> /usr/share/icons/hicolor (single source of truth: the master SVG).
scripts/generate-icons.sh --prefix "$stage/usr"

# Resolve the runtime library dependencies from the ELF binary.
depends=""
if command -v dpkg-shlibdeps >/dev/null 2>&1; then
  shlib_tmp=$(mktemp -d)
  mkdir -p "$shlib_tmp/debian"
  cat > "$shlib_tmp/debian/control" <<'CTRL'
Source: zackssh
Section: net
Priority: optional
Maintainer: definitelynotmaxx <definitelynotmaxx@users.noreply.github.com>
Standards-Version: 4.6.2

Package: zackssh
Architecture: any
Description: placeholder for dpkg-shlibdeps
CTRL
  depends=$(cd "$shlib_tmp" && dpkg-shlibdeps -O -e "$stage/usr/bin/zackssh" 2>/dev/null | sed -n 's/^shlibs:Depends=//p' || true)
  rm -rf "$shlib_tmp"
fi
if [ -z "$depends" ]; then
  echo "build-deb.sh: warning: dpkg-shlibdeps unavailable; using a static dependency list" >&2
  depends="libc6, libgcc-s1, libgl1, libxkbcommon0, libwayland-client0, libx11-6, libxcb1, libxrandr2, libxi6, libxcursor1"
fi

installed_size=$(du -k -s "$stage" | cut -f1)

sed -e "s/@VERSION@/${version}-1/g" \
    -e "s/@ARCH@/${arch}/g" \
    -e "s|@DEPENDS@|${depends}|g" \
    -e "s/@INSTALLED_SIZE@/${installed_size}/g" \
    packaging/deb/control > "$stage/DEBIAN/control"

install -Dm755 packaging/deb/postinst "$stage/DEBIAN/postinst"
install -Dm755 packaging/deb/postrm   "$stage/DEBIAN/postrm"

mkdir -p "$outdir"
dpkg-deb --build --root-owner-group "$stage" "$deb"
echo "build-deb.sh: wrote $deb"
