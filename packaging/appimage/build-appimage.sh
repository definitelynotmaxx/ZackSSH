#!/usr/bin/env bash
#
# Build the ZackSSH AppImage from the release binaries.
#
# Layout produced in the AppDir (linuxdeploy fills the root files):
#   AppDir/usr/bin/zackssh                        the GUI binary
#   AppDir/usr/bin/zack                          the CLI (when built)
#   AppDir/usr/share/applications/zackssh.desktop
#   AppDir/usr/share/metainfo/com.zackssh.ZackSSH.metainfo.xml
#   AppDir/usr/share/icons/hicolor/...           the generated icon set
#   AppDir/zackssh.desktop, AppDir/zackssh.png, AppDir/AppRun
#
# linuxdeploy is used to bundle the shared libraries and to create the AppDir
# root files. Our own packaging/appimage/AppRun is installed via --custom-apprun.
# The icons come from scripts/generate-icons.sh, so the master SVG stays the
# single source of truth.
#
# Requires: the release binaries and network access to fetch linuxdeploy the
# first time. Set APPIMAGE_EXTRACT_AND_RUN=1 automatically (no FUSE in CI).
set -euo pipefail

root=$(cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$root"

version=$(sed -n 's/^version = "\(.*\)"/\1/p' zack-app/Cargo.toml | head -n1)
arch=x86_64

if [ ! -x target/release/zack-app ]; then
  echo "build-appimage.sh: target/release/zack-app is missing; run 'cargo build --workspace --release' first" >&2
  exit 1
fi

out="$root/target/appimage"
appdir="$out/ZackSSH.AppDir"
tools="$out/tools"
mkdir -p "$out" "$tools"

fetch() { # $1 = url, $2 = destination
  if [ ! -x "$2" ]; then
    echo "build-appimage.sh: downloading $(basename "$2")"
    curl -fsSL -o "$2" "$1"
    chmod +x "$2"
  fi
}
fetch "https://github.com/linuxdeploy/linuxdeploy/releases/download/continuous/linuxdeploy-x86_64.AppImage" "$tools/linuxdeploy"
fetch "https://github.com/linuxdeploy/linuxdeploy-plugin-appimage/releases/download/continuous/linuxdeploy-plugin-appimage-x86_64.AppImage" "$tools/linuxdeploy-plugin-appimage"
fetch "https://github.com/AppImage/appimagetool/releases/download/continuous/appimagetool-x86_64.AppImage" "$tools/appimagetool"
export PATH="$tools:$PATH"
export APPIMAGE_EXTRACT_AND_RUN=1
export ARCH="$arch"

rm -rf "$appdir"
rm -f "$out"/*.AppImage
mkdir -p "$appdir/usr/bin" "$appdir/usr/share/applications" "$appdir/usr/share/metainfo"

install -Dm755 target/release/zack-app "$appdir/usr/bin/zackssh"
if [ -x target/release/zack ]; then
  install -Dm755 target/release/zack "$appdir/usr/bin/zack"
fi
install -Dm644 packaging/linux/zackssh.desktop      "$appdir/usr/share/applications/zackssh.desktop"
install -Dm644 packaging/linux/com.zackssh.ZackSSH.metainfo.xml "$appdir/usr/share/metainfo/com.zackssh.ZackSSH.metainfo.xml"

# Icon set inside the AppDir; also the source icon for linuxdeploy.
scripts/generate-icons.sh --prefix "$appdir/usr"

# linuxdeploy fills the AppDir root (AppRun, zackssh.desktop, zackssh.png) and
# bundles the shared libraries the GUI needs.
(
  cd "$out"
  linuxdeploy \
    --appdir "$appdir" \
    --desktop-file "$appdir/usr/share/applications/zackssh.desktop" \
    --icon-file "$appdir/usr/share/icons/hicolor/512x512/apps/zackssh.png" \
    --custom-apprun "$root/packaging/appimage/AppRun" \
    --output appimage
)

produced=$(ls -t "$out"/*.AppImage 2>/dev/null | head -n1 || true)
if [ -z "$produced" ]; then
  echo "build-appimage.sh: linuxdeploy produced no AppImage" >&2
  exit 1
fi
final="$out/ZackSSH-${version}-${arch}.AppImage"
mv "$produced" "$final"
echo "build-appimage.sh: wrote $final"
