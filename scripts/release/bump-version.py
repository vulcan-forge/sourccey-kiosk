#!/usr/bin/env python3
"""Update the four release version declarations without resolving dependencies."""

import json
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
for filename in ("package.json", "src-tauri/tauri.conf.json"):
    path = ROOT / filename
    value = json.loads(path.read_text())
    value["version"] = version
    path.write_text(json.dumps(value, indent=2) + "\n")
path = ROOT / "src-tauri/Cargo.toml"
path.write_text(
    re.sub(
        r'(?m)^version = "[^"]+"', f'version = "{version}"', path.read_text(), count=1
    )
)
path = ROOT / "src-tauri/Cargo.lock"
path.write_text(
    re.sub(
        r'(name = "sourccey-kiosk"\nversion = ")[^"]+',
        lambda match: match[1] + version,
        path.read_text(),
        count=1,
    )
)
print(
    f"Release declarations set to {version}. Run bun install --lockfile-only and commit the lockfile change if needed."
)
