#!/usr/bin/env python3
"""Create or verify the public GitHub mirror without changing published bytes."""

import argparse
import hashlib
import json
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
    result = runner(["gh", "api", f"repos/{REPO}/releases/tags/{tag}"])
    if result.returncode:
        if "HTTP 404" in result.stderr:
            # The tag endpoint omits drafts, including a draft just created by
            # this publisher. Authenticated release listings include them.
            listing = checked(
                runner,
                [
                    "gh",
                    "api",
                    "--paginate",
                    "--slurp",
                    f"repos/{REPO}/releases?per_page=100",
                ],
            )
            for page in json.loads(listing.stdout):
                for candidate in page:
                    if candidate["tag_name"] == tag:
                        return candidate
            return None
        raise ValueError("Cannot inspect GitHub release. Check the repository token.")
    return json.loads(result.stdout)


def same_file(left, right):
    with left.open("rb") as a, right.open("rb") as b:
        return (
            left.stat().st_size == right.stat().st_size
            and hashlib.file_digest(a, "sha256").digest()
            == hashlib.file_digest(b, "sha256").digest()
        )


def mirror(bundle, key, tag, *, runner=run, pause=time.sleep):
    manifest = release.verify_bundle(bundle, key, tag=tag)
    names = release.asset_names(manifest)
    expected = set(names)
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
    assets = {asset["name"] for asset in current["assets"]}
    if current["tag_name"] != tag or current["prerelease"] != prerelease:
        raise ValueError("GitHub release metadata differs from the requested tag.")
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
    if current["draft"]:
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
        "state": "published" if current["draft"] else "existing_verified",
    }


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("--bundle", type=Path, required=True)
    parser.add_argument("--public-key", type=Path, required=True)
    parser.add_argument("--tag", required=True)
    args = parser.parse_args()
    print(json.dumps(mirror(args.bundle, args.public_key, args.tag), indent=2))


if __name__ == "__main__":
    main()
