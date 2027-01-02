#!/usr/bin/env python3
"""Update the native release version declarations without resolving dependencies."""

import re
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
from updater import version_tuple

if len(sys.argv) != 2:
    raise SystemExit("Usage: python3 scripts/release/bump-version.py VERSION")
version = sys.argv[1]
version_tuple(version, stable=False)
path = ROOT / "kiosk/Cargo.toml"
path.write_text(
    re.sub(
        r'(?m)^version = "[^"]+"', f'version = "{version}"', path.read_text(), count=1
    )
)
path = ROOT / "kiosk/Cargo.lock"
path.write_text(
    re.sub(
        r'(name = "sourccey-gtk4"\nversion = ")[^"]+',
        lambda match: match[1] + version,
        path.read_text(),
        count=1,
    )
)
(ROOT / "deploy/firmware-version").write_text(version + "\n")
print(f"Release declarations set to {version}.")
