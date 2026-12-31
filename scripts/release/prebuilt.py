"""Select a complete pair of tested binaries from this exact main commit."""

import json
import os
import subprocess
import time


def matches(run, sha, tag):
    return (
        run["head_sha"] == sha and run["head_branch"] == "main"
        and run["event"] == "workflow_dispatch"
        and run["display_title"] == f"Native checks {tag}"
        and run["path"] == ".github/workflows/manual-tests.yml"
    )


def candidate(runs, sha, tag, artifacts):
    for run in runs:
        if not matches(run, sha, tag) or run["conclusion"] != "success":
            continue
        suffix = f"-{tag}-{run['run_attempt']}"
        names = {a["name"] for a in artifacts(run["id"]) if not a["expired"]}
        if all(f"{crate}-arm64{suffix}" in names for crate in ("kiosk", "robot")):
            return run["id"], suffix
    return None


def api(path):
    return json.loads(subprocess.check_output(
        ["gh", "api", f"repos/{os.environ['GITHUB_REPOSITORY']}/actions/{path}"],
        timeout=15,
    ))


def resolve(sha, tag, required, request=api, pause=time.sleep):
    # A marked commit can start its release concurrently with manual checks.
    # Never let a late, cancelled or incomplete candidate bypass the test gate.
    path = ("workflows/manual-tests.yml/runs?branch=main&event=workflow_dispatch"
            f"&head_sha={sha}&per_page=20")
    for attempt in range(120 if required else 1):
        runs = [r for r in request(path)["workflow_runs"] if matches(r, sha, tag)]
        if required and runs and runs[0]["conclusion"] not in (None, "success"):
            raise RuntimeError(f"Candidate {runs[0]['id']} did not pass")
        pair = candidate(
            runs[:1] if required else runs, sha, tag,
            lambda run: request(f"runs/{run}/artifacts")["artifacts"],
        )
        if pair or not required:
            return pair
        if attempt == 0:
            print(f"Waiting for successful manual checks for {tag} on {sha}", flush=True)
        pause(1 if attempt < 60 else 6)
    raise TimeoutError("No complete tested pair for the required candidate")


def main():
    sha, tag = os.environ["GITHUB_SHA"], os.environ["GITHUB_REF_NAME"]
    required = subprocess.check_output(
        ["git", "show", "-s", "--format=%(trailers:key=Kiosk-Candidate,valueonly)", sha],
        text=True,
    ).splitlines()
    result = resolve(sha, tag, tag in required)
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
