#!/usr/bin/env python3
"""Configure the kiosk repository's release credentials once, without printing secrets."""

import argparse
import json
import shutil
import subprocess
import sys
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
sys.path.insert(0, str(ROOT / "scripts/release"))
import release

REPO = "vulcan-forge/sourccey-kiosk"
REQUIRED = {
    "KIOSK_UPDATE_PRIVATE_KEY",
    "SPACES_ACCESS_KEY_ID",
    "SPACES_SECRET_ACCESS_KEY",
}


def run(args, **kwargs):
    return subprocess.run(args, check=True, capture_output=True, text=True, **kwargs)


def configure(write=False):
    gh = shutil.which("gh") or str(Path.home() / ".local/bin/gh")
    doctl = shutil.which("doctl") or str(Path.home() / ".local/bin/doctl")
    run([gh, "auth", "status"])
    secrets = {
        row["name"]
        for row in json.loads(
            run([gh, "secret", "list", "--repo", REPO, "--json", "name"]).stdout
        )
    }
    variables = {
        row["name"]
        for row in json.loads(
            run([gh, "variable", "list", "--repo", REPO, "--json", "name"]).stdout
        )
    }
    missing = REQUIRED - secrets
    if not write:
        print("Missing secret names: " + (", ".join(sorted(missing)) or "none"))
        print(
            "Signing public key variable: "
            + ("configured" if "KIOSK_UPDATE_PUBLIC_KEY" in variables else "missing")
        )
        return not missing and "KIOSK_UPDATE_PUBLIC_KEY" in variables
    keys = ROOT / ".local/release-signing"
    if "KIOSK_UPDATE_PRIVATE_KEY" not in secrets:
        if not keys.exists():
            release.keygen(keys)
        private = keys / "update-private.pem"
        public = keys / "update-public.pem"
        if not private.exists() or not public.exists():
            raise ValueError(
                "Incomplete local signing keypair. Restore your backup before continuing."
            )
        run(
            [gh, "variable", "set", "KIOSK_UPDATE_PUBLIC_KEY", "--repo", REPO],
            input=public.read_text(),
        )
        run(
            [gh, "secret", "set", "KIOSK_UPDATE_PRIVATE_KEY", "--repo", REPO],
            input=private.read_text(),
        )
    elif "KIOSK_UPDATE_PUBLIC_KEY" not in variables:
        raise ValueError(
            "Signing secret exists but public key variable is missing. Restore its matching public key explicitly."
        )
    if {"SPACES_ACCESS_KEY_ID", "SPACES_SECRET_ACCESS_KEY"} - secrets:
        if {"SPACES_ACCESS_KEY_ID", "SPACES_SECRET_ACCESS_KEY"} & secrets:
            raise ValueError(
                "Partial Spaces configuration exists. Complete or remove it explicitly before creating a replacement key."
            )
        result = run(
            [
                doctl,
                "--context",
                "sourccey-kiosk",
                "spaces",
                "keys",
                "create",
                "sourccey-kiosk-github-releases",
                "--grants",
                "bucket=sourccey;permission=readwrite",
                "--output",
                "json",
                "--show",
            ]
        )
        parsed = json.loads(result.stdout)
        key = parsed[0] if isinstance(parsed, list) else parsed.get("key", parsed)
        try:
            for name, field in [
                ("SPACES_ACCESS_KEY_ID", "access_key"),
                ("SPACES_SECRET_ACCESS_KEY", "secret_key"),
            ]:
                run([gh, "secret", "set", name, "--repo", REPO], input=key[field])
        except Exception:
            run(
                [
                    doctl,
                    "--context",
                    "sourccey-kiosk",
                    "spaces",
                    "keys",
                    "delete",
                    key["access_key"],
                ]
            )
            # Remove partial values so retrying cannot pair credentials incorrectly.
            for name in ("SPACES_ACCESS_KEY_ID", "SPACES_SECRET_ACCESS_KEY"):
                subprocess.run(
                    [gh, "secret", "delete", name, "--repo", REPO], capture_output=True
                )
            raise
    print(
        "Release credentials configured for "
        + REPO
        + ". Keep the local signing keypair backed up."
    )
    return True


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "--configure",
        action="store_true",
        help="Create missing signing/Spaces credentials and save them as encrypted GitHub Actions secrets",
    )
    args = parser.parse_args()
    try:
        sys.exit(0 if configure(args.configure) else 1)
    except subprocess.CalledProcessError:
        sys.exit(
            "Credential setup failed. Check gh login, repository Secrets/Variables permissions and the doctl context."
        )
    except (OSError, ValueError) as exc:
        sys.exit(str(exc))
