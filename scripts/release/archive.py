#!/usr/bin/env python3
"""Retain signed builds in versioned folders on a release server."""

import argparse
import os
import shutil
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
import updater


def archive(bundle, folder, key, latest=False):
    manifest = updater.read_manifest(bundle, key, stable=latest)
    updater.verify_package(bundle, manifest)
    tag = "v" + manifest["version"]
    files = ["update.json", "update.sig", manifest["package"]["file"]]
    # Preserve complete modern bundles while retaining legacy archive support.
    for name in ("update-public.pem", "SHA256SUMS"):
        if (bundle / name).is_file():
            files.append(name)
    folder.mkdir(parents=True, exist_ok=True)
    target = folder / tag
    if target.exists():
        if any(
            not (target / name).is_file()
            or (target / name).read_bytes() != (bundle / name).read_bytes()
            for name in files
        ):
            raise ValueError(
                "An archived version already exists with different content. Publish a new tag."
            )
    else:
        with tempfile.TemporaryDirectory(dir=folder) as temp:
            staged = Path(temp) / tag
            staged.mkdir(mode=0o755)
            for name in files:
                shutil.copyfile(bundle / name, staged / name)
                (staged / name).chmod(0o644)
            verified = updater.read_manifest(staged, key, stable=latest)
            updater.verify_package(staged, verified)
            staged.rename(target)
    if latest:
        link = folder / "latest"
        if link.exists() and not link.is_symlink():
            raise ValueError(
                "latest must be a symlink managed by this archive command."
            )
        with tempfile.TemporaryDirectory(dir=folder) as temp:
            pending = Path(temp) / "latest"
            pending.symlink_to(tag, target_is_directory=True)
            os.replace(pending, link)
            for name, target_name in (
                ("latest.json", "update.json"),
                ("latest.sig", "update.sig"),
            ):
                alias = folder / name
                if alias.exists() and not alias.is_symlink():
                    raise ValueError(
                        "Latest manifest aliases must be managed symlinks."
                    )
                pointer = Path(temp) / name
                pointer.symlink_to("latest/" + target_name)
                os.replace(pointer, alias)
    return target


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--folder", type=Path, required=True)
    parser.add_argument("--public-key", type=Path, required=True)
    parser.add_argument(
        "--latest",
        action="store_true",
        help="Point latest at this stable build, retaining older versions",
    )
    args = parser.parse_args()
    print(archive(args.bundle, args.folder, args.public_key, args.latest))


if __name__ == "__main__":
    main()
