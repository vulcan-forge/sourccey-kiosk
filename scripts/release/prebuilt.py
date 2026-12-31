"""Select a complete pair of tested binaries from this exact main commit."""

import json
import os
import subprocess
import time

from await_main import compatible_parent


def matches(run, sha, tag, parent=None):
    return (
        run["head_branch"] == "main"
        and run["event"] == "workflow_dispatch"
        and (
            (run["head_sha"] == sha and run["display_title"] == f"Native checks {tag}")
            or (parent is not None and run["head_sha"] == parent
                and run["display_title"] == f"Prewarmed {tag} {sha}")
        )
        and run["path"] == ".github/workflows/manual-tests.yml"
    )


def candidate(runs, sha, tag, artifacts, parent=None):
    for run in runs:
        if not matches(run, sha, tag, parent) or run["conclusion"] != "success":
            continue
        target = "" if run["head_sha"] == sha else f"{sha}-"
        suffix = f"-{tag}-{target}{run['run_attempt']}"
        names = {a["name"] for a in artifacts(run["id"]) if not a["expired"]}
        if all(f"{crate}-arm64{suffix}" in names for crate in ("kiosk", "robot")):
            return run["id"], suffix
    return None


def api(path):
    return json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"],
        timeout=15,
    ))


def resolve(sha, tag, required, request=api, pause=time.sleep, parent=None):
    # A marked commit can start its release concurrently with manual checks.
    # Never let a late, cancelled or incomplete candidate bypass the test gate.
    path = ("workflows/manual-tests.yml/runs?branch=main&event=workflow_dispatch"
            "&per_page=20")
    if not parent:
        path += f"&head_sha={sha}"
    for attempt in range(180 if required else 1):
        runs = [r for r in request(path)["workflow_runs"] if matches(r, sha, tag, parent)]
        if required and runs and runs[0]["conclusion"] not in (None, "success"):
            raise RuntimeError(f"Candidate {runs[0]['id']} did not pass")
        pair = candidate(
            runs[:1] if required else runs, sha, tag,
            lambda run: request(f"runs/{run}/artifacts")["artifacts"], parent,
        )
        if pair or not required:
            return pair
        if attempt == 0:
            print(f"Waiting for successful manual checks for {tag} on {sha}", flush=True)
        pause(0.4 if attempt < 120 else 6)
    raise TimeoutError("No complete tested pair for the required candidate")


def main():
    sha, tag = os.environ["GITHUB_SHA"], os.environ["GITHUB_REF_NAME"]
    required = subprocess.check_output(
        ["git", "show", "-s", "--format=%(trailers:key=Kiosk-Candidate,valueonly)", sha],
        text=True,
    ).splitlines()
    parent = compatible_parent(sha) if tag in required else None
    result = resolve(sha, tag, tag in required, parent=parent)
    if result:
        run, suffix = result
        print(f"Using tested {tag} binaries from main workflow run {run}")
        with open(os.environ["GITHUB_OUTPUT"], "a") as stream:
            print(f"run={run}", file=stream)
            print(f"suffix={suffix}", file=stream)
    else:
        print("No matching pair of tested artifacts. Building from source.")


if __name__ == "__main__":
    main()
