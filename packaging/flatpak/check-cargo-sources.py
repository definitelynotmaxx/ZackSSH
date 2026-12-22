#!/usr/bin/env python3
"""Check that cargo-sources.json matches Cargo.lock.

The Flatpak build runs `cargo --offline`, so cargo-sources.json must vendor
exactly the crates.io dependencies listed in Cargo.lock. This runs in CI on
every push/PR so a forgotten regeneration fails fast instead of only at
release time. It is intentionally network-free and uses only the standard
library.

Exit status is non-zero when the vendored set and the lockfile disagree.
"""

from __future__ import annotations

import json
import sys
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
LOCK = ROOT / "Cargo.lock"
SOURCES = ROOT / "packaging" / "flatpak" / "cargo-sources.json"
VENDOR_PREFIX = "cargo/vendor/"


def crates_io_dests() -> set[str]:
    """Return the `cargo/vendor/<name>-<version>` dirs Cargo.lock expects."""
    with LOCK.open("rb") as fh:
        lock = tomllib.load(fh)

    expected: set[str] = set()
    git: list[str] = []
    for pkg in lock.get("package", []):
        source = pkg.get("source", "")
        # Workspace members and path dependencies carry no `source`.
        if not source:
            continue
        if "crates.io" in source or "registry+" in source:
            expected.add(f"{VENDOR_PREFIX}{pkg['name']}-{pkg['version']}")
        else:
            git.append(f"{pkg['name']} {pkg['version']} ({source})")

    if git:
        # The generator emits git checkouts under flatpak-cargo/git, which this
        # check does not model. Fail loudly so the check is updated if the
        # project ever depends on a git crate.
        print(
            "check-cargo-sources: git dependencies are not covered by this check:",
            file=sys.stderr,
        )
        for entry in git:
            print(f"  {entry}", file=sys.stderr)
        sys.exit(2)

    return expected


def vendored_dests() -> set[str]:
    with SOURCES.open("rb") as fh:
        entries = json.load(fh)
    return {
        entry["dest"]
        for entry in entries
        if entry.get("type") == "archive"
        and str(entry.get("dest", "")).startswith(VENDOR_PREFIX)
    }


def main() -> int:
    for path in (LOCK, SOURCES):
        if not path.is_file():
            print(f"check-cargo-sources: missing {path}", file=sys.stderr)
            return 1

    expected = crates_io_dests()
    vendored = vendored_dests()

    missing = sorted(expected - vendored)
    stale = sorted(vendored - expected)

    if not missing and not stale:
        print(f"check-cargo-sources: OK ({len(expected)} crates vendored)")
        return 0

    if missing:
        print(
            "check-cargo-sources: crates in Cargo.lock but not vendored "
            "(run packaging/flatpak/update-cargo-sources.sh):",
            file=sys.stderr,
        )
        for dest in missing:
            print(f"  + {dest}", file=sys.stderr)
    if stale:
        print(
            "check-cargo-sources: vendored crates no longer in Cargo.lock "
            "(run packaging/flatpak/update-cargo-sources.sh):",
            file=sys.stderr,
        )
        for dest in stale:
            print(f"  - {dest}", file=sys.stderr)
    return 1


if __name__ == "__main__":
    raise SystemExit(main())
