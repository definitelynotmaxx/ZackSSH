#!/usr/bin/env sh
#
# Validate the Linux desktop entry and AppStream metadata.
#
# Runs desktop-file-validate on every .desktop file and appstreamcli validate
# on every AppStream component. Missing validators are reported but do not
# fail the run, so the script is useful on a minimal dev machine and in CI
# (where the tools are installed).
set -eu

root=$(CDPATH= cd -- "$(dirname -- "$0")/.." && pwd)
status=0

if command -v desktop-file-validate >/dev/null 2>&1; then
  for f in \
    "$root/packaging/linux/zackssh.desktop" \
    "$root/packaging/flatpak/com.zackssh.ZackSSH.desktop"
  do
    echo "== desktop-file-validate $(basename "$f")"
    desktop-file-validate "$f" || status=1
  done
else
  echo "warning: desktop-file-validate not installed; skipping .desktop checks" >&2
fi

if command -v appstreamcli >/dev/null 2>&1; then
  for f in \
    "$root/packaging/linux/com.zackssh.ZackSSH.metainfo.xml" \
    "$root/packaging/flatpak/com.zackssh.ZackSSH.metainfo.xml"
  do
    echo "== appstreamcli validate $(basename "$f")"
    appstreamcli validate --no-net "$f" || status=1
  done
else
  echo "warning: appstreamcli not installed; skipping AppStream checks" >&2
fi

if [ "$status" -eq 0 ]; then
  echo "validate-linux.sh: OK"
fi
exit "$status"
