#!/usr/bin/env python3
"""Validate a tag and prepare a signed, versioned ARM64 release bundle."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import shutil
import subprocess
import sys
import tarfile
import tomllib
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
import updater  # noqa: E402


def verify_payload(package: Path, root: Path = ROOT) -> None:
    config = json.loads((root / "src-tauri/tauri.conf.json").read_text())
    expected = config["bundle"]["linux"]["deb"]["files"]
    data = subprocess.run(
        ["dpkg-deb", "--fsys-tarfile", str(package)],
        check=True,
        capture_output=True,
        timeout=30,
    ).stdout
    with tarfile.open(fileobj=io.BytesIO(data)) as archive:
        members = {member.name.removeprefix("./"): member for member in archive}
        if "usr/bin/sourccey-kiosk" not in members:
            raise ValueError("Package is missing the kiosk executable.")
        for destination, source in expected.items():
            member = members.get(destination.lstrip("/"))
            original = root / "src-tauri" / source
            if (
                not member
                or not member.isfile()
                or member.uid != 0
                or member.gid != 0
                or member.mode & 0o022
            ):
                raise ValueError(f"Missing or unsafe packaged file: {destination}")
            if archive.extractfile(member).read() != original.read_bytes():
                raise ValueError(
                    f"Packaged file does not match this checkout: {destination}"
                )
            if bool(member.mode & 0o111) != bool(original.stat().st_mode & 0o111):
                raise ValueError(f"Incorrect executable permissions: {destination}")


def validate(tag: str, root: Path = ROOT) -> str:
    if not tag.startswith("v"):
        raise ValueError("Release tags must start with v.")
    version = tag[1:]
    updater.version_tuple(version, stable=False)
    versions = [
        json.loads((root / "package.json").read_text())["version"],
        json.loads((root / "src-tauri/tauri.conf.json").read_text())["version"],
        tomllib.loads((root / "src-tauri/Cargo.toml").read_text())["package"][
            "version"
        ],
    ]
    lock = tomllib.loads((root / "src-tauri/Cargo.lock").read_text())
    versions.extend(
        package["version"]
        for package in lock["package"]
        if package["name"] == updater.PACKAGE
    )
    if len(versions) != 4 or any(item != version for item in versions):
        raise ValueError(
            "Tag, package.json, Tauri config, Cargo.toml, and Cargo.lock must have the same version."
        )
    return version


def bundle(
    tag: str, package: Path, output: Path, private_key: Path, public_key: Path
) -> Path:
    version = validate(tag)
    if output.exists() and any(output.iterdir()):
        raise ValueError("Release output directory must be empty.")
    output.mkdir(parents=True, exist_ok=True)
    name = f"sourccey-kiosk_{version}_arm64.deb"
    destination = output / name
    shutil.copyfile(package, destination)
    deb_version = updater.run(
        ["dpkg-deb", "--field", str(destination), "Version"]
    ).stdout.strip()
    manifest = {
        "schema": 1,
        "repository": updater.REPOSITORY,
        "version": version,
        "platform": "linux-arm64",
        "package": {
            "file": name,
            "url": f"https://github.com/{updater.REPOSITORY}/releases/download/{tag}/{name}",
            "deb_version": deb_version,
            "size": destination.stat().st_size,
            "sha256": hashlib.sha256(destination.read_bytes()).hexdigest(),
        },
    }
    (output / "update.json").write_text(
        json.dumps(manifest, indent=2, sort_keys=True) + "\n"
    )
    updater.run(
        [
            "openssl",
            "pkeyutl",
            "-sign",
            "-inkey",
            str(private_key),
            "-rawin",
            "-in",
            str(output / "update.json"),
            "-out",
            str(output / "update.sig"),
        ]
    )
    verified = updater.read_manifest(output, public_key, stable=False)
    updater.verify_package(output, verified)
    verify_payload(destination)
    shutil.copyfile(public_key, output / "update-public.pem")
    return output


def keygen(directory: Path) -> None:
    directory.mkdir(mode=0o700, parents=True, exist_ok=True)
    private = directory / "update-private.pem"
    public = directory / "update-public.pem"
    if private.exists() or public.exists():
        raise ValueError("Refusing to replace an existing signing key.")
    old = os.umask(0o077)
    try:
        updater.run(
            ["openssl", "genpkey", "-algorithm", "ED25519", "-out", str(private)]
        )
        updater.run(
            ["openssl", "pkey", "-in", str(private), "-pubout", "-out", str(public)]
        )
    finally:
        os.umask(old)
    print(f"Created {public}. Keep {private} private and backed up.")
    print(
        "Set GitHub Actions secret KIOSK_UPDATE_PRIVATE_KEY to the private PEM contents."
    )
    print("Set Actions variable KIOSK_UPDATE_PUBLIC_KEY to the public PEM contents.")
    print(
        "Provision robots with that same trusted public key; never trust a key fetched with an update."
    )


def main() -> None:
    parser = argparse.ArgumentParser(description=__doc__)
    sub = parser.add_subparsers(dest="operation", required=True)
    check = sub.add_parser("validate")
    check.add_argument("tag")
    keys = sub.add_parser("keygen")
    keys.add_argument("--directory", type=Path, default=ROOT / ".local/release-signing")
    prepare = sub.add_parser("bundle")
    prepare.add_argument("--tag", required=True)
    prepare.add_argument("--package", type=Path, required=True)
    prepare.add_argument("--output", type=Path, required=True)
    prepare.add_argument("--private-key", type=Path, required=True)
    prepare.add_argument("--public-key", type=Path, required=True)
    args = parser.parse_args()
    if args.operation == "validate":
        print(validate(args.tag))
    elif args.operation == "keygen":
        keygen(args.directory)
    else:
        print(
            bundle(
                args.tag, args.package, args.output, args.private_key, args.public_key
            )
        )


if __name__ == "__main__":
    main()
