#!/usr/bin/env python3
"""Checks that the firmware is built from the components its lock file names.

firmware/dependencies.lock pins every component the IDF component manager
downloads (LVGL, TinyUSB, ...) by version and hash, and the manager records
the hash of each one it put in firmware/managed_components. The two must
agree, or the image holds other code than the lock says: the component
manager in espressif/idf:v5.5.2 once solved the dependencies again mid-build
and built LVGL 9.6 and a newer TinyUSB with a lock that named 9.5.0.

    check_idf_components.py           exit 1, naming each component that
                                      differs or is missing
    check_idf_components.py --prune   remove each one that differs, so the
                                      next build downloads the locked one
                                      (a cache kept from an earlier build)
"""
import pathlib
import re
import shutil
import sys

FIRMWARE = pathlib.Path(__file__).resolve().parents[2] / "firmware"


def locked_hashes(lock_text: str) -> dict[str, str]:
    """component name -> component_hash, for the components the registry serves."""
    hashes: dict[str, str] = {}
    name = None
    in_dependencies = False
    for line in lock_text.splitlines():
        if not line.startswith(" "):
            in_dependencies = line.rstrip() == "dependencies:"
            continue
        if not in_dependencies:
            continue
        entry = re.fullmatch(r"  (\S[^:]*):", line.rstrip())
        if entry:
            name = entry.group(1)
            continue
        found = re.fullmatch(r"    component_hash: ([0-9a-f]{64})", line.rstrip())
        if found and name:
            hashes[name] = found.group(1)
    return hashes


def differing(firmware: pathlib.Path) -> list[tuple[pathlib.Path, str]]:
    """Each managed component that is not the locked one, with why."""
    locked = locked_hashes((firmware / "dependencies.lock").read_text(encoding="utf-8"))
    if not locked:
        sys.exit("dependencies.lock names no component hash: has the build rewritten it?")
    wrong = []
    for name, want in sorted(locked.items()):
        directory = firmware / "managed_components" / name.replace("/", "__")
        recorded = directory / ".component_hash"
        if not recorded.is_file():
            wrong.append((directory, f"{name}: not downloaded"))
            continue
        have = recorded.read_text(encoding="utf-8").strip()
        if have != want:
            wrong.append((directory, f"{name}: has {have[:12]}, the lock names {want[:12]}"))
    return wrong


def main() -> int:
    prune = sys.argv[1:] == ["--prune"]
    if sys.argv[1:] and not prune:
        sys.exit(__doc__)
    wrong = differing(FIRMWARE)
    if prune:
        for directory, why in wrong:
            if directory.is_dir():
                print(f"removing {directory.name} ({why})")
                shutil.rmtree(directory)
        return 0
    for _, why in wrong:
        print(f"ERROR: {why}", file=sys.stderr)
    if wrong:
        print("The build did not use the components firmware/dependencies.lock pins.", file=sys.stderr)
        return 1
    print("managed components match dependencies.lock")
    return 0


if __name__ == "__main__":
    sys.exit(main())
