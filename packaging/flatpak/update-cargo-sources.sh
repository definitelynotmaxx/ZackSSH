#!/usr/bin/env sh
#
# Regenerate packaging/flatpak/cargo-sources.json from Cargo.lock.
#
# The Flatpak build runs `cargo --offline`, so every crates.io dependency has to
# be vendored ahead of time. This wraps the official flatpak-cargo-generator
# (https://github.com/flatpak/flatpak-builder-tools) and writes the result next
# to the manifest. Run it whenever Cargo.lock changes and commit the diff;
# `.github/workflows/linux.yml` fails when the two drift apart.
#
# It needs network access the first time (to fetch the generator and the crate
# archives) and one of:
#   * `uv`                       (the generator carries PEP 723 metadata)
#   * python3 + aiohttp, PyYAML, tomlkit
#
# Usage: packaging/flatpak/update-cargo-sources.sh
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/../.." && pwd)
cd "$root"

lock="$root/Cargo.lock"
out="$root/packaging/flatpak/cargo-sources.json"
gen_url="https://raw.githubusercontent.com/flatpak/flatpak-builder-tools/master/cargo/flatpak-cargo-generator.py"
cache="$root/.cache/flatpak"
gen="$cache/flatpak-cargo-generator.py"

if [ ! -f "$lock" ]; then
  echo "update-cargo-sources.sh: $lock not found" >&2
  exit 1
fi

mkdir -p "$cache"
if [ ! -f "$gen" ]; then
  echo "update-cargo-sources.sh: fetching flatpak-cargo-generator.py"
  if command -v curl >/dev/null 2>&1; then
    curl -fsSL -o "$gen" "$gen_url"
  elif command -v wget >/dev/null 2>&1; then
    wget -qO "$gen" "$gen_url"
  else
    echo "update-cargo-sources.sh: need curl or wget to fetch the generator" >&2
    exit 1
  fi
fi

if command -v uv >/dev/null 2>&1; then
  uv run --quiet \
    --with 'aiohttp>=3.9.5,<4.0.0' --with 'PyYAML>=6.0.2,<7.0.0' --with 'tomlkit>=0.13.3,<1.0' \
    "$gen" "$lock" -o "$out"
elif command -v python3 >/dev/null 2>&1; then
  python3 "$gen" "$lock" -o "$out"
else
  echo "update-cargo-sources.sh: need uv or python3 on PATH" >&2
  exit 1
fi

echo "update-cargo-sources.sh: wrote $out"
