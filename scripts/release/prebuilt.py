"""Select a complete pair of tested binaries from this exact main commit."""

import json
import os
import subprocess


def candidate(runs, sha, tag, artifacts):
    for run in runs:
        if not (
            run["head_sha"] == sha and run["head_branch"] == "main"
            and run["event"] == "workflow_dispatch" and run["conclusion"] == "success"
            and run["display_title"] == f"Native checks {tag}"
            and run["path"] == ".github/workflows/manual-tests.yml"
        ):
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


def main():
    sha, tag = os.environ["GITHUB_SHA"], os.environ["GITHUB_REF_NAME"]
    runs = api("workflows/manual-tests.yml/runs?branch=main&event=workflow_dispatch"
               f"&status=success&head_sha={sha}&per_page=10")["workflow_runs"]
    result = candidate(runs, sha, tag, lambda run: api(f"runs/{run}/artifacts")["artifacts"])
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
