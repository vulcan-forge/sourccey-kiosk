#!/usr/bin/env python3
"""Validate a tag and prepare a signed, versioned ARM64 release bundle."""

from __future__ import annotations

import argparse
import hashlib
import io
import json
import os
import re
import shutil
import subprocess
import sys
import tarfile
import tempfile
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


def asset_names(manifest):
    return [
        manifest["package"]["file"],
        "update-public.pem",
        "SHA256SUMS",
        "update.sig",
        "update.json",
    ]


def checksums(folder, manifest):
    names = [
        manifest["package"]["file"],
        "update-public.pem",
        "update.sig",
        "update.json",
    ]
    lines = []
    for name in sorted(names):
        with (folder / name).open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        lines.append(f"{digest}  {name}\n")
    return "".join(lines)


def public_key_der(path):
    return subprocess.run(
        ["openssl", "pkey", "-pubin", "-in", str(path), "-outform", "DER"],
        check=True,
        capture_output=True,
        timeout=10,
    ).stdout


def copy_release_package(package, destination, version):
    """Keep app SemVer while making Debian prereleases precede stable builds."""
    shutil.copyfile(package, destination)
    actual = updater.run(
        ["dpkg-deb", "--field", str(destination), "Version"]
    ).stdout.strip()
    expected = version.replace("-", "~", 1)
    if actual not in (version, expected):
        raise ValueError("Debian package version differs from the release tag.")
    if actual != expected:
        with tempfile.TemporaryDirectory() as temp:
            folder = Path(temp) / "package"
            updater.run(["dpkg-deb", "--raw-extract", str(destination), str(folder)])
            control = folder / "DEBIAN/control"
            updated, count = re.subn(
                r"(?m)^Version: [^\n]+$",
                "Version: " + expected,
                control.read_text(),
                count=1,
            )
            if count != 1:
                raise ValueError("Debian package has no version field.")
            control.write_text(updated)
            normalized = Path(temp) / "normalized.deb"
            updater.run(
                [
                    "dpkg-deb",
                    "--build",
                    "--root-owner-group",
                    str(folder),
                    str(normalized),
                ]
            )
            shutil.copyfile(normalized, destination)
    return expected


def verify_bundle(folder, key, *, tag=None):
    entries = list(folder.iterdir())
    if any(path.is_symlink() or not path.is_file() for path in entries):
        raise ValueError("Release assets must be regular files.")
    manifest = updater.read_manifest(folder, key, stable=False)
    updater.verify_package(folder, manifest)
    if tag is not None and tag != "v" + manifest["version"]:
        raise ValueError("Signed version differs from the publishing tag.")
    expected = set(asset_names(manifest))
    if {path.name for path in folder.iterdir()} != expected:
        raise ValueError(
            "Release directory must contain exactly the five public assets."
        )
    public_file = folder / "update-public.pem"
    canonical_public = subprocess.run(
        ["openssl", "pkey", "-pubin", "-in", str(public_file), "-pubout"],
        check=True,
        capture_output=True,
        timeout=10,
    ).stdout
    if (
        public_file.read_bytes().replace(b"\r\n", b"\n").strip()
        != canonical_public.strip()
    ):
        raise ValueError(
            "Bundled key must contain only the public PEM, without extra material."
        )
    if public_key_der(folder / "update-public.pem") != public_key_der(key):
        raise ValueError("Bundled public key does not match the trusted release key.")
    if (folder / "SHA256SUMS").read_text() != checksums(folder, manifest):
        raise ValueError("Release checksums differ from the verified assets.")
    return manifest


def bundle(
    tag: str,
    package: Path,
    output: Path,
    private_key: Path,
    public_key: Path,
    *,
    source_commit: str | None = None,
) -> Path:
    version = validate(tag)
    if output.exists() and any(output.iterdir()):
        raise ValueError("Release output directory must be empty.")
    output.mkdir(parents=True, exist_ok=True)
    name = f"sourccey-kiosk_{version}_arm64.deb"
    destination = output / name
    deb_version = copy_release_package(package, destination, version)
    source_commit = (
        source_commit
        or subprocess.check_output(
            ["git", "rev-parse", "HEAD"], cwd=ROOT, text=True
        ).strip()
    )
    if not re.fullmatch(r"[a-f0-9]{40}", source_commit):
        raise ValueError("Invalid source commit.")
    runtime = json.loads((ROOT / "deploy/robot/runtime.json").read_text())
    host_version = tomllib.loads((ROOT / "robot/Cargo.toml").read_text())["package"]["version"]
    if runtime != {"implementation": "native", "version": host_version, "protocol_version": 3}:
        raise ValueError("Native runtime metadata does not match the host crate.")
    manifest = {
        "schema": 1,
        "source": {"commit": source_commit, "runtime": runtime},
        "repository": updater.REPOSITORY,
        "version": version,
        "platform": "linux-arm64",
        "package": {
            "file": name,
            "url": f"{updater.DEFAULT_RELEASE_BASE}{tag}/{name}",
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
    (output / "SHA256SUMS").write_text(checksums(output, verified))
    verify_bundle(output, public_key, tag=tag)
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
    prepare.add_argument("--source-commit")
    verify = sub.add_parser("verify")
    verify.add_argument("--bundle", type=Path, required=True)
    verify.add_argument("--public-key", type=Path, required=True)
    verify.add_argument("--tag")
    args = parser.parse_args()
    if args.operation == "validate":
        print(validate(args.tag))
    elif args.operation == "keygen":
        keygen(args.directory)
    elif args.operation == "verify":
        print(
            json.dumps(
                verify_bundle(args.bundle, args.public_key, tag=args.tag), indent=2
            )
        )
    else:
        print(
            bundle(
                args.tag,
                args.package,
                args.output,
                args.private_key,
                args.public_key,
                source_commit=args.source_commit,
            )
        )


if __name__ == "__main__":
    main()
