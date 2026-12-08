#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["boto3==1.44.20"]
# ///
"""Publish verified kiosk artifacts inside their dedicated Spaces prefix."""

import argparse
import json
import os
import sys
import tempfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "deploy"))
import updater

STORAGE = json.loads((ROOT / "deploy/release-storage.json").read_text())


def publish(client, bundle, key, latest=False):
    manifest = updater.read_manifest(bundle, key, stable=latest)
    updater.verify_package(bundle, manifest)
    bucket = STORAGE["bucket"]
    prefix = STORAGE["prefix"]
    if prefix != "updater/sourccey-kiosk/":
        raise ValueError("Kiosk publishing is restricted to updater/sourccey-kiosk/.")
    tag = "v" + manifest["version"]
    names = ["update.json", "update.sig", manifest["package"]["file"]]
    # Existing version objects are immutable. Check all of them before writing.
    missing = []
    for name in names:
        target = prefix + tag + "/" + name
        body = (bundle / name).read_bytes()
        try:
            old = client.get_object(Bucket=bucket, Key=target)["Body"].read()
        except client.exceptions.NoSuchKey:
            missing.append((target, body, name))
            continue
        if old != body:
            raise ValueError(
                "Published tag contains different bytes. Choose a new tag."
            )
    for target, body, name in missing:
        client.put_object(
            Bucket=bucket,
            Key=target,
            Body=body,
            ACL="public-read",
            ContentType="application/json"
            if name.endswith(".json")
            else "application/octet-stream",
            CacheControl="public, max-age=31536000, immutable",
            IfNoneMatch="*",
        )
    # Read every stored file back before switching the discovery manifest.
    for name in names:
        if (
            client.get_object(Bucket=bucket, Key=prefix + tag + "/" + name)[
                "Body"
            ].read()
            != (bundle / name).read_bytes()
        ):
            raise ValueError("Uploaded release verification failed.")
    if latest:
        try:
            current_manifest = client.get_object(
                Bucket=bucket, Key=prefix + "latest.json"
            )["Body"].read()
        except client.exceptions.NoSuchKey:
            current_manifest = None
        if current_manifest is not None:
            current_signature = client.get_object(
                Bucket=bucket, Key=prefix + "latest.sig"
            )["Body"].read()
            with tempfile.TemporaryDirectory() as temp:
                folder = Path(temp)
                (folder / "update.json").write_bytes(current_manifest)
                (folder / "update.sig").write_bytes(current_signature)
                current = updater.read_manifest(folder, key)
            if updater.version_tuple(current["version"]) >= updater.version_tuple(
                manifest["version"]
            ):
                return updater.DEFAULT_RELEASE_BASE + tag + "/"
        for name, source in [
            ("latest.sig", "update.sig"),
            ("latest.json", "update.json"),
        ]:
            client.put_object(
                Bucket=bucket,
                Key=prefix + name,
                Body=(bundle / source).read_bytes(),
                ACL="public-read",
                ContentType="application/json"
                if name.endswith(".json")
                else "application/octet-stream",
                CacheControl="no-cache, max-age=0, must-revalidate",
            )
    return updater.DEFAULT_RELEASE_BASE + tag + "/"


def main():
    import boto3

    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--public-key", type=Path, required=True)
    parser.add_argument("--latest", action="store_true")
    args = parser.parse_args()
    client = boto3.client(
        "s3",
        endpoint_url="https://nyc3.digitaloceanspaces.com",
        region_name="nyc3",
        aws_access_key_id=os.environ["SPACES_ACCESS_KEY_ID"],
        aws_secret_access_key=os.environ["SPACES_SECRET_ACCESS_KEY"],
    )
    print(publish(client, args.bundle, args.public_key, args.latest))


if __name__ == "__main__":
    main()
