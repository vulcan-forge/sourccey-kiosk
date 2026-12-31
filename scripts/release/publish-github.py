#!/usr/bin/env python3
"""Create or verify the public GitHub mirror without changing published bytes."""

import argparse
import hashlib
import json
import re
import subprocess
import tempfile
import time
from pathlib import Path

import release

REPO = release.updater.REPOSITORY


def run(args, **kwargs):
    return subprocess.run(args, capture_output=True, text=True, timeout=300, **kwargs)


def checked(runner, args):
    result = runner(args)
    if result.returncode:
        raise ValueError(
            "GitHub release command failed; retry the publish job after checking its permissions."
        )
    return result


def view(runner, tag):
    # One authenticated list includes both drafts and published releases.
    # The single-tag endpoint would add a 404 round trip for every new draft.
    listing = checked(
        runner, ["gh", "api", "--paginate", "--slurp",
                 f"repos/{REPO}/releases?per_page=100"],
    )
    for page in json.loads(listing.stdout):
        for candidate in page:
            if candidate["tag_name"] == tag:
                return candidate
    return None


def same_file(left, right):
    with left.open("rb") as a, right.open("rb") as b:
        return (
            left.stat().st_size == right.stat().st_size
            and hashlib.file_digest(a, "sha256").digest()
            == hashlib.file_digest(b, "sha256").digest()
        )


def ensure_release(tag, *, runner=run, pause=time.sleep):
    prerelease = "-" in tag
    current = view(runner, tag)
    if current is None:
        checked(
            runner,
            [
                "gh",
                "release",
                "create",
                tag,
                "--repo",
                REPO,
                "--draft",
                "--verify-tag",
                "--generate-notes",
                "--latest=false",
                *(["--prerelease"] if prerelease else []),
            ],
        )
        # Creation can succeed before GitHub's release listing exposes the
        # draft. Retry only this read; never create a second draft or overwrite
        # published assets while waiting for metadata to become visible.
        for delay in (0, 1, 2, 4, 8):
            if delay:
                pause(delay)
            current = view(runner, tag)
            if current is not None:
                break
        if current is None:
            raise ValueError(
                "Draft was created but is not visible yet. Retry the publish job; no rebuild is needed."
            )
    if current["tag_name"] != tag or current["prerelease"] != prerelease:
        raise ValueError("GitHub release metadata differs from the requested tag.")
    return current


def mirror(bundle, key, tag, *, runner=run, pause=time.sleep, stage_only=False):
    manifest = release.verify_bundle(bundle, key, tag=tag)
    names = release.asset_names(manifest)
    expected = set(names)
    current = ensure_release(tag, runner=runner, pause=pause)
    assets = {asset["name"] for asset in current["assets"]}
    if assets - expected:
        raise ValueError(
            "GitHub release contains unexpected assets; inspect it before retrying."
        )
    if current["draft"]:
        checked(
            runner,
            [
                "gh",
                "release",
                "upload",
                tag,
                "--repo",
                REPO,
                *[str(bundle / name) for name in names],
                "--clobber",
            ],
        )
    elif assets != expected:
        raise ValueError("Published GitHub release is incomplete. Choose a new tag.")
    # Verify both a new draft and an already-published retry. No published asset
    # is overwritten, even when an earlier job failed after GitHub publication.
    with tempfile.TemporaryDirectory() as temp:
        folder = Path(temp)
        checked(
            runner,
            [
                "gh",
                "release",
                "download",
                tag,
                "--repo",
                REPO,
                "--dir",
                str(folder),
                *[arg for name in names for arg in ("--pattern", name)],
            ],
        )
        if {path.name for path in folder.iterdir()} != expected or any(
            path.is_symlink()
            or not path.is_file()
            or not same_file(bundle / path.name, path)
            for path in folder.iterdir()
        ):
            raise ValueError("GitHub release asset verification failed.")
    if current["draft"] and not stage_only:
        checked(
            runner,
            [
                "gh",
                "release",
                "edit",
                tag,
                "--repo",
                REPO,
                "--draft=false",
                "--latest=false",
            ],
        )
    return {
        "tag": tag,
        "github_release": f"https://github.com/{REPO}/releases/tag/{tag}",
        "state": ("draft_verified" if stage_only else "published")
        if current["draft"] else "existing_verified",
    }


def prepare_rc(tag, *, runner=run):
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+-rc\.[0-9]+", tag):
        raise ValueError("Only release candidates can prepare a draft before signing.")
    ensure_release(tag, runner=runner)


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path)
    parser.add_argument("--public-key", type=Path)
    parser.add_argument("--tag", required=True)
    parser.add_argument("--stage-only", action="store_true")
    parser.add_argument("--prepare-rc", action="store_true")
    args = parser.parse_args()
    if args.prepare_rc:
        if args.bundle or args.public_key or args.stage_only:
            parser.error("--prepare-rc only accepts --tag")
        prepare_rc(args.tag)
        return
    if not args.bundle or not args.public_key:
        parser.error("--bundle and --public-key are required")
    print(json.dumps(mirror(args.bundle, args.public_key, args.tag,
                            stage_only=args.stage_only), indent=2))


if __name__ == "__main__":
    main()
