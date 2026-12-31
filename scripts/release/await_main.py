"""Wait on an ephemeral runner for one exact child of the dispatch commit."""

import os
import re
import subprocess
import time


def git(*args):
    return subprocess.check_output(["git", *args], text=True, timeout=20).strip()


def compatible_parent(sha):
    parents = git("show", "-s", "--format=%P", sha).split()
    if len(parents) != 1:
        return None
    # Both the signer and the runners check the same build inputs. The
    # prestarted host container has the parent's robot source mounted.
    changed = git("diff", "--name-only", parents[0], sha, "--", ".github",
                  ".cargo", "scripts/release", "robot", "kiosk/Cargo.lock",
                  "kiosk/Cargo.toml")
    return None if changed else parents[0]


def await_main(base, expected, tag, read_tip, pause=time.sleep):
    if not re.fullmatch(r"[0-9a-f]{40}", expected) or expected == base:
        raise ValueError("Supply the full SHA of the next main commit")
    if not re.fullmatch(r"v[0-9]+\.[0-9]+\.[0-9]+-rc\.[0-9]+", tag):
        raise ValueError("Prewarming requires an RC tag")
    for _ in range(180):
        tip = read_tip()
        if tip == expected:
            return
        if tip != base:
            raise RuntimeError("Unexpected main commit. Rebase and dispatch again.")
        pause(1)
    raise TimeoutError("Timed out waiting for next main commit")


def main():
    base, expected = os.environ["GITHUB_SHA"], os.environ["NEXT_SHA"]
    tag = os.environ["RELEASE_TAG"]
    if os.environ["GITHUB_REF"] != "refs/heads/main" or git("rev-parse", "HEAD") != base:
        raise RuntimeError("Only the current main checkout can prewarm")

    def tip():
        return subprocess.check_output(
            ["gh", "api", "repos/{owner}/{repo}/git/ref/heads/main", "--jq", ".object.sha"],
            text=True, timeout=10,
        ).strip()

    print(f"Ready for {tag} at {expected}", flush=True)
    await_main(base, expected, tag, tip)
    git("-c", "credential.helper=", "-c", "credential.helper=!gh auth git-credential",
        "fetch", "--no-tags", "--depth=2", "origin", "refs/heads/main")
    if git("rev-parse", "FETCH_HEAD") != expected or compatible_parent(expected) != base:
        raise RuntimeError("Main moved or build inputs changed. Dispatch after the push.")
    if git("show", "-s", "--format=%(trailers:key=Kiosk-Candidate,valueonly)", expected) != tag:
        raise RuntimeError("The pushed commit must require this candidate")
    git("checkout", "--detach", expected)
    if git("rev-parse", "HEAD") != expected or git("status", "--porcelain", "-uno"):
        raise RuntimeError("Unexpected working tree")
    print(f"Testing {tag} from main at {expected}", flush=True)


if __name__ == "__main__":
    main()
