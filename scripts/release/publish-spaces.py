#!/usr/bin/env python3
# /// script
# requires-python = ">=3.11"
# dependencies = ["boto3==1.44.20"]
# ///
"""Stage verified kiosk releases, then optionally promote stable discovery.

Production writes run in the workflow's single queued publisher. Spaces does
not document conditional PutObject writes; do not run concurrent manual writers.
"""

import argparse
import hashlib
import json
import os
import sys
import tempfile
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path[:0] = [str(ROOT / "deploy"), str(ROOT / "scripts/release")]
import release
import updater

STORAGE = json.loads((ROOT / "deploy/release-storage.json").read_text())


def plan(bundle, key, *, tag=None, latest=False):
    manifest = release.verify_bundle(bundle, key, tag=tag)
    if latest:
        updater.version_tuple(manifest["version"])
    if (
        STORAGE["prefix"] != "updater/sourccey-kiosk/"
        or STORAGE["base_url"] != updater.DEFAULT_RELEASE_BASE
        or STORAGE["repository"] != updater.REPOSITORY
    ):
        raise ValueError(
            "Kiosk publishing is restricted to the configured kiosk prefix."
        )
    tag = "v" + manifest["version"]
    return manifest, {
        "tag": tag,
        "release_url": STORAGE["base_url"] + tag + "/",
        "bucket": STORAGE["bucket"],
        "objects": [
            STORAGE["prefix"] + tag + "/" + name
            for name in release.asset_names(manifest)
        ],
        "metadata_objects": [STORAGE["prefix"] + "layout.json"],
        "discovery_objects": [
            STORAGE["prefix"] + name for name in ("latest.sig", "latest.json")
        ]
        if latest
        else [],
        "promote_stable": latest,
    }


def object_bytes(client, target, limit):
    try:
        response = client.get_object(Bucket=STORAGE["bucket"], Key=target)
    except client.exceptions.NoSuchKey:
        return None
    stream = response["Body"]
    try:
        data = stream.read(limit + 1)
        if len(data) > limit:
            raise ValueError("Stored release object exceeds its expected size.")
        return data
    finally:
        stream.close()


def object_hash(client, target, limit):
    try:
        response = client.get_object(Bucket=STORAGE["bucket"], Key=target)
    except client.exceptions.NoSuchKey:
        return None
    digest, size = hashlib.sha256(), 0
    stream = response["Body"]
    try:
        while chunk := stream.read(1024 * 1024):
            size += len(chunk)
            if size > limit:
                raise ValueError("Stored release object exceeds its expected size.")
            digest.update(chunk)
        return digest.hexdigest(), size
    finally:
        stream.close()


def put(client, target, body, name, *, immutable):
    content_type = (
        "application/json"
        if name.endswith(".json")
        else (
            "text/plain"
            if name in ("update-public.pem", "SHA256SUMS")
            else "application/octet-stream"
        )
    )
    client.put_object(
        Bucket=STORAGE["bucket"],
        Key=target,
        Body=body,
        ACL="public-read",
        ContentType=content_type,
        CacheControl=(
            "public, max-age=31536000, immutable"
            if immutable
            else "no-cache, max-age=0, must-revalidate"
        ),
    )


def current_release(client, key):
    prefix = STORAGE["prefix"]
    data = object_bytes(client, prefix + "latest.json", 65536)
    if data is None:
        return None
    version = updater.discovery_version(data)
    signature = object_bytes(client, prefix + "v" + version + "/update.sig", 64)
    if signature is None:
        raise ValueError("Current discovery manifest has no immutable signature.")
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        (folder / "update.json").write_bytes(data)
        (folder / "update.sig").write_bytes(signature)
        return updater.read_manifest(folder, key)


def publish(client, bundle, key, latest=False, *, tag=None):
    manifest, result = plan(bundle, key, tag=tag, latest=latest)
    prefix, tag = STORAGE["prefix"], result["tag"]
    # Single publisher. Parallelize only distinct immutable objects within
    # one version, with a barrier before any writes and before update.json.
    folder = prefix + tag + "/"
    expected = {}
    for name in release.asset_names(manifest):
        path = bundle / name
        with path.open("rb") as stream:
            digest = hashlib.file_digest(stream, "sha256").hexdigest()
        expected[name] = (digest, path.stat().st_size)

    def inspect(name):
        try:
            old = object_hash(client, folder + name, expected[name][1])
        except ValueError as exc:
            raise ValueError(
                "Published tag contains different bytes. Choose a new tag."
            ) from exc
        if old is not None and old != expected[name]:
            raise ValueError(
                "Published tag contains different bytes. Choose a new tag."
            )
        return old is None

    def stage(name):
        if missing[name]:
            with (bundle / name).open("rb") as body:
                put(client, folder + name, body, name, immutable=True)
        if object_hash(client, folder + name, expected[name][1]) != expected[name]:
            raise ValueError("Uploaded release verification failed.")

    with ThreadPoolExecutor(max_workers=5) as pool:
        missing = dict(zip(expected, pool.map(inspect, expected), strict=True))
        list(pool.map(stage, (name for name in expected if name != "update.json")))
    stage("update.json")
    # Only the authenticated publisher can distinguish a missing manifest
    # from a denied request. Retire the empty signal BEFORE first promotion.
    # Once stable has existed, a missing manifest must remain an error.
    previous_layout = object_bytes(client, prefix + "layout.json", 16384)
    initialized = (
        latest
        or json.loads(previous_layout or b"{}").get("stable_initialized") is True
        or object_bytes(client, prefix + "latest.json", 65536) is not None
    )
    metadata = dict(STORAGE, stable_initialized=initialized)
    layout = (json.dumps(metadata, indent=2, sort_keys=True) + "\n").encode()
    if previous_layout != layout:
        put(client, prefix + "layout.json", layout, "layout.json", immutable=False)
        if object_bytes(client, prefix + "layout.json", 16384) != layout:
            raise ValueError("Storage layout verification failed.")
    result.update(latest_status="not_requested", is_latest=False)
    if latest:
        current = current_release(client, key)
        if current is not None and updater.version_tuple(
            current["version"]
        ) > updater.version_tuple(manifest["version"]):
            result["latest_status"] = "newer_exists"
            return result
        if (
            current is not None
            and current != manifest
            and current["version"] == manifest["version"]
        ):
            raise ValueError(
                "Current discovery manifest differs from this immutable tag."
            )
        # latest.json is the final commit point. Consumers authenticate it with
        # the signature inside its immutable version folder, not this mutable pair.
        for name, source in [
            ("latest.sig", "update.sig"),
            ("latest.json", "update.json"),
        ]:
            body = (bundle / source).read_bytes()
            if object_bytes(client, prefix + name, 65536) != body:
                put(client, prefix + name, body, name, immutable=False)
                if object_bytes(client, prefix + name, 65536) != body:
                    raise ValueError("Discovery promotion verification failed.")
        if current_release(client, key) != manifest:
            raise ValueError("Discovery signature verification failed after promotion.")
        result.update(
            latest_status="current"
            if current and current["version"] == manifest["version"]
            else "promoted",
            is_latest=True,
        )
    return result


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--public-key", type=Path, required=True)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--latest", action="store_true")
    parser.add_argument(
        "--dry-run",
        action="store_true",
        help="Verify and print the write plan; no credentials or network used",
    )
    parser.add_argument("--result-json", type=Path)
    args = parser.parse_args()
    if args.dry_run:
        _, result = plan(args.bundle, args.public_key, tag=args.tag, latest=args.latest)
    else:
        import boto3

        client = boto3.client(
            "s3",
            endpoint_url=f"https://{STORAGE['region']}.digitaloceanspaces.com",
            region_name=STORAGE["region"],
            aws_access_key_id=os.environ["SPACES_ACCESS_KEY_ID"],
            aws_secret_access_key=os.environ["SPACES_SECRET_ACCESS_KEY"],
        )
        result = publish(
            client, args.bundle, args.public_key, args.latest, tag=args.tag
        )
    if args.result_json:
        args.result_json.write_text(json.dumps(result, indent=2) + "\n")
    print(json.dumps(result, indent=2))


if __name__ == "__main__":
    main()
