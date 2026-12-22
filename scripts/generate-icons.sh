#!/usr/bin/env sh
#
# Generate the Linux icon set from the single master SVG.
#
# assets/icon/zackssh.svg is the source of truth; this script rasterises it
# into the standard FreeDesktop hicolor sizes and lays out a `share/icons/
# hicolor` tree that the .deb, AppImage and Flatpak builds all consume.
#
# Usage:
#   scripts/generate-icons.sh [--prefix DIR] [--app-id ID]
#
#   --prefix DIR   Directory that will receive a `share/icons/hicolor` tree.
#                  Default: packaging/build/root
#   --app-id ID    Also install the icons under this application id (used by
#                  the Flatpak build, e.g. com.zackssh.ZackSSH). Flatpak
#                  requires the icon name to equal the app id.
#
# Rendering uses the first of resvg, inkscape or rsvg-convert found on PATH.
#
# Output (relative to --prefix):
#   share/icons/hicolor/<size>x<size>/apps/zackssh.png   (16..512)
#   share/icons/hicolor/scalable/apps/zackssh.svg
#   share/icons/hicolor/symbolic/apps/zackssh-symbolic.svg
#   ... and the same names again under <app-id> when --app-id is given.
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
src="$root/assets/icon/zackssh.svg"
symbolic="$root/assets/icon/zackssh-symbolic.svg"
prefix="$root/packaging/build/root"
app_id=""
sizes="16 24 32 48 64 128 256 512"

usage() {
  sed -n '2,24p' "$0" | sed 's/^# \{0,1\}//'
}

while [ $# -gt 0 ]; do
  case "$1" in
    --prefix) prefix=${2:?--prefix needs a value}; shift 2 ;;
    --prefix=*) prefix=${1#*=}; shift ;;
    --app-id) app_id=${2:?--app-id needs a value}; shift 2 ;;
    --app-id=*) app_id=${1#*=}; shift ;;
    -h|--help) usage; exit 0 ;;
    *) echo "generate-icons.sh: unknown option: $1" >&2; exit 2 ;;
  esac
done

if [ ! -f "$src" ]; then
  echo "generate-icons.sh: master icon not found: $src" >&2
  exit 1
fi

if command -v resvg >/dev/null 2>&1; then
  renderer=resvg
elif command -v inkscape >/dev/null 2>&1; then
  renderer=inkscape
elif command -v rsvg-convert >/dev/null 2>&1; then
  renderer=rsvg-convert
else
  echo "generate-icons.sh: need one of resvg, inkscape or rsvg-convert on PATH" >&2
  exit 1
fi

# render SVG -> PNG at a square size.
# $1 = source svg, $2 = size in px, $3 = output png
render() {
  case "$renderer" in
    resvg)        resvg --width "$2" --height "$2" "$1" "$3" ;;
    inkscape)     inkscape "$1" --export-type=png --export-filename="$3" \
                    --export-width="$2" --export-height="$2" ;;
    rsvg-convert) rsvg-convert --width "$2" --height "$2" --output "$3" "$1" ;;
  esac
}

hicolor="$prefix/share/icons/hicolor"
rm -rf "$hicolor"
mkdir -p "$hicolor/scalable/apps" "$hicolor/symbolic/apps"

for size in $sizes; do
  dir="$hicolor/${size}x${size}/apps"
  mkdir -p "$dir"
  render "$src" "$size" "$dir/zackssh.png"
  if [ -n "$app_id" ]; then
    render "$src" "$size" "$dir/$app_id.png"
  fi
done

cp "$src" "$hicolor/scalable/apps/zackssh.svg"
cp "$symbolic" "$hicolor/symbolic/apps/zackssh-symbolic.svg"

if [ -n "$app_id" ]; then
  cp "$src" "$hicolor/scalable/apps/$app_id.svg"
  cp "$symbolic" "$hicolor/symbolic/apps/$app_id-symbolic.svg"
fi

echo "generate-icons.sh: wrote $hicolor (renderer: $renderer)"
