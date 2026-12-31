#!/usr/bin/env python3
"""Signed kiosk staging, supervised activation and administrator recovery."""

from __future__ import annotations

import argparse
import contextlib
import fcntl
import hashlib
import json
import os
import pwd
import re
import shutil
import stat
import subprocess
import tempfile
import time
import urllib.error
import urllib.parse
import urllib.request
from pathlib import Path

REPOSITORY = "vulcan-forge/sourccey-kiosk"
LATEST = f"https://github.com/{REPOSITORY}/releases/latest/download/"
DEFAULT_RELEASE_BASE = (
    "https://sourccey.nyc3.digitaloceanspaces.com/updater/sourccey-kiosk/"
)
PACKAGE = "sourccey-kiosk"
MAX_PACKAGE = 64 * 1024 * 1024
SEMVER = re.compile(r"(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)(?:-([0-9A-Za-z.-]+))?\Z")


@contextlib.contextmanager
def motion_lock(path=Path("/run/sourccey-motion.lock")):
    # Legacy UI-only installs have no managed host.
    if not path.exists():
        yield
        return
    with path.open("rb") as lock:
        try:
            fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        except BlockingIOError as exc:
            raise UpdateError("Stop the active robot session first.") from exc
        yield


from progress import Progress


class UpdateError(Exception):
    pass


def active_control_processes(proc=Path("/proc")):
    """Identify control owners without exposing credentials from process arguments."""
    found = []
    for process in proc.iterdir():
        if not process.name.isdigit():
            continue
        try:
            args = (process / "cmdline").read_bytes().split(b"\0")
        except FileNotFoundError:
            continue
        for argument in args:
            name = argument.decode(errors="replace")
            if (
                Path(name).name
                in (
                    "sourccey-host",
                    "sourccey_host.py",
                    "sourccey-manual-drive",
                    "sourccey-calibrate",
                    "sourccey-teleop-calibrate",
                    "vulcan-studio",
                    "sourccey-desktop",
                )
                or name.endswith(
                    (".sourccey_host", ".manual_drive", ".websocket_relay.main")
                )
                or (
                    name.startswith("lerobot_robot_sourccey.")
                    and name.endswith((".calibrate", ".modules.torque.untorque"))
                )
                or (Path(name).name == "worker.py" and "/sourccey-host/" in name)
            ):
                found.append((process.name, Path(name).name))
                break
    return found


class BusyError(UpdateError):
    pass


class RolledBackError(UpdateError):
    pass


def version_tuple(value: str, *, stable: bool = True) -> tuple[int, int, int]:
    match = SEMVER.fullmatch(value)
    if not match or (stable and match[4]):
        raise UpdateError(
            "Expected a stable semantic version."
            if stable
            else "Invalid release version."
        )
    if match[4] and any(
        not part or (part.isdigit() and len(part) > 1 and part.startswith("0"))
        for part in match[4].split(".")
    ):
        raise UpdateError("Invalid prerelease identifier.")
    return tuple(int(match[i]) for i in (1, 2, 3))


def release_base(value):
    parts = urllib.parse.urlsplit(value)
    if (
        parts.scheme != "https"
        or not parts.hostname
        or parts.username
        or parts.password
        or parts.query
        or parts.fragment
        or ".." in urllib.parse.unquote(parts.path).split("/")
    ):
        raise UpdateError(
            "Release storage must be an HTTPS folder without credentials or query parameters."
        )
    return value.rstrip("/") + "/"


def release_prefix(tag=None, base=None):
    if tag is not None:
        if not tag.startswith("v"):
            raise UpdateError("Expected a release tag such as v0.1.0.")
        version_tuple(tag[1:], stable=False)
    if base:
        return release_base(base) + (tag or "latest") + "/"
    return (
        f"https://github.com/{REPOSITORY}/releases/download/{tag}/" if tag else LATEST
    )


def manifest_urls(tag=None, base=None):
    if base and tag is None:
        root = release_base(base)
        return root + "latest.json", root + "latest.sig"
    root = release_prefix(tag, base)
    return root + "update.json", root + "update.sig"


def fetch_manifest(fetch, folder, tag, base):
    url, _ = manifest_urls(tag, base)
    try:
        fetch(url, folder / "update.json", 65536)
        return True
    except urllib.error.HTTPError as exc:
        if exc.code == 404 and tag is None:
            return False
        if (
            exc.code != 403
            or tag is not None
            or url != DEFAULT_RELEASE_BASE + "latest.json"
        ):
            raise
        # Unauthenticated Spaces GETs can return AccessDenied for absent keys.
        # This metadata can explain absence only. It never selects a version,
        # authorizes a package, or overrides signature/asset errors.
        try:
            path = folder / "layout.json"
            fetch(DEFAULT_RELEASE_BASE + "layout.json", path, 16384)
            layout = json.loads(path.read_bytes())
        except (OSError, ValueError, UpdateError):
            raise exc from None
        if (
            isinstance(layout, dict)
            and layout.get("schema") == 1
            and layout.get("repository") == REPOSITORY
            and layout.get("base_url") == DEFAULT_RELEASE_BASE
            and layout.get("stable_initialized") is False
        ):
            return False
        raise UpdateError(
            "Stable update feed access denied (HTTP 403). Check publication and public read access."
        ) from exc


def discovery_version(data: bytes) -> str:
    """Use untrusted discovery metadata only to locate an immutable signature."""
    if len(data) > 65536:
        raise UpdateError("Discovery manifest exceeds the size limit.")
    try:
        value = json.loads(data)
        version = value["version"]
        if not isinstance(version, str):
            raise ValueError("Invalid version")
        version_tuple(version)
    except (ValueError, KeyError, TypeError) as exc:
        raise UpdateError("Invalid stable discovery manifest.") from exc
    return version


def resolved_signature_url(folder: Path, tag, base) -> str:
    # latest.json is the commit point. Its signature is fetched from the already
    # verified immutable tag folder, so a two-object latest.sig/json switch or
    # mixed caches cannot select an unrelated signature. No package URL is used
    # until read_manifest has authenticated and validated the entire manifest.
    if base and tag is None:
        version = discovery_version((folder / "update.json").read_bytes())
        return release_prefix("v" + version, base) + "update.sig"
    return manifest_urls(tag, base)[1]


def run(args: list[str], **kwargs) -> subprocess.CompletedProcess:
    return subprocess.run(
        args,
        check=kwargs.pop("check", True),
        capture_output=True,
        text=True,
        timeout=kwargs.pop("timeout", 120),
        **kwargs,
    )


def atomic_json(path: Path, value: dict, mode: int = 0o644) -> None:
    path.parent.mkdir(parents=True, exist_ok=True)
    fd, temporary = tempfile.mkstemp(prefix=".status-", dir=path.parent)
    try:
        with os.fdopen(fd, "w") as stream:
            os.fchmod(stream.fileno(), mode)
            json.dump(value, stream, sort_keys=True)
            stream.write("\n")
            stream.flush()
            os.fsync(stream.fileno())
        os.replace(temporary, path)
    finally:
        Path(temporary).unlink(missing_ok=True)


class HTTPSRedirects(urllib.request.HTTPRedirectHandler):
    def redirect_request(self, request, fp, code, message, headers, newurl):
        if not newurl.startswith("https://"):
            raise UpdateError("Update redirects must use HTTPS.")
        return super().redirect_request(request, fp, code, message, headers, newurl)


def download(url: str, destination: Path, limit: int, *, progress=None) -> None:
    if not url.startswith("https://"):
        raise UpdateError("Update downloads require HTTPS.")
    opener = urllib.request.build_opener(HTTPSRedirects())
    request = urllib.request.Request(
        url, headers={"User-Agent": "Sourccey-Kiosk-Updater/1"}
    )
    started = time.monotonic()
    with opener.open(request, timeout=30) as response, destination.open("wb") as stream:
        total = 0
        reported = 0.0
        if progress:
            progress(0)
        while chunk := response.read(64 * 1024):
            total += len(chunk)
            if total > limit or time.monotonic() - started > 600:
                raise UpdateError("Update download exceeded its size or time limit.")
            stream.write(chunk)
            if progress and time.monotonic() - reported >= 0.5:
                progress(total)
                reported = time.monotonic()
        if progress:
            progress(total)
        stream.flush()
        os.fsync(stream.fileno())


def read_manifest(directory: Path, public_key: Path, *, stable: bool = True) -> dict:
    manifest = directory / "update.json"
    signature = directory / "update.sig"
    if manifest.stat().st_size > 65536 or signature.stat().st_size != 64:
        raise UpdateError("Invalid manifest or signature size.")
    try:
        run(
            [
                "openssl",
                "pkeyutl",
                "-verify",
                "-pubin",
                "-inkey",
                str(public_key),
                "-rawin",
                "-in",
                str(manifest),
                "-sigfile",
                str(signature),
            ]
        )
    except subprocess.CalledProcessError as exc:
        raise UpdateError("Update signature verification failed.") from exc
    value = json.loads(manifest.read_text())
    version = value.get("version", "")
    version_tuple(version, stable=stable)
    if (
        value.get("schema") != 1
        or value.get("repository") != REPOSITORY
        or value.get("platform") != "linux-arm64"
    ):
        raise UpdateError("Update is for a different repository or platform.")
    package = value.get("package", {})
    expected_file = f"sourccey-kiosk_{version}_arm64.deb"
    expected_url = (
        f"https://github.com/{REPOSITORY}/releases/download/v{version}/{expected_file}"
    )
    if package.get("file") != expected_file or package.get("url") not in (
        expected_url,
        DEFAULT_RELEASE_BASE + f"v{version}/{expected_file}",
    ):
        raise UpdateError("Unexpected package location.")
    if not re.fullmatch(r"[a-f0-9]{64}", package.get("sha256", "")):
        raise UpdateError("Invalid package hash.")
    if type(package.get("size")) is not int or not 0 < package["size"] <= MAX_PACKAGE:
        raise UpdateError("Invalid package size.")
    if package.get("deb_version") not in (version, version.replace("-", "~", 1)):
        raise UpdateError("Package version does not match the release.")
    return value


def verify_package(directory: Path, manifest: dict, runner=run) -> Path:
    metadata = manifest["package"]
    package = directory / metadata["file"]
    if (
        not stat.S_ISREG(package.lstat().st_mode)
        or package.stat().st_size != metadata["size"]
    ):
        raise UpdateError("Package size/type verification failed.")
    with package.open("rb") as stream:
        digest = hashlib.file_digest(stream, "sha256").hexdigest()
    if digest != metadata["sha256"]:
        raise UpdateError("Package checksum verification failed.")
    # Parse package metadata only after authenticating the exact bytes.
    for field, expected in (
        ("Package", PACKAGE),
        ("Architecture", "arm64"),
        ("Version", metadata["deb_version"]),
    ):
        actual = runner(["dpkg-deb", "--field", str(package), field]).stdout.strip()
        if actual != expected:
            raise UpdateError(f"Unexpected Debian package {field}.")
    return package


@contextlib.contextmanager
def cached_archives(package: Path, manifest: dict):
    """APT --no-download requires a cached archive, even for a local .deb.

    Keep only the already-verified bytes in a private cache, using APT's Debian
    version filename (which differs from a prerelease tag's asset filename).
    """
    with tempfile.TemporaryDirectory(
        prefix="apt-archives-", dir=package.parent
    ) as folder:
        archive = (
            Path(folder) / f"{PACKAGE}_{manifest['package']['deb_version']}_arm64.deb"
        )
        shutil.copyfile(package, archive)
        yield Path(folder)


class Updater:
    def __init__(
        self,
        *,
        state=Path("/var/lib/sourccey-kiosk-updater"),
        public=Path("/run/sourccey-kiosk-updater"),
        config=Path("/etc/sourccey-kiosk/updater.json"),
        key=Path("/etc/sourccey-kiosk/update-public.pem"),
        runner=run,
        downloader=download,
        proc=Path("/proc"),
        os_release=Path("/etc/os-release"),
    ):
        self.state, self.public, self.config, self.key = state, public, config, key
        self.runner, self.downloader, self.proc, self.os_release = (
            runner,
            downloader,
            proc,
            os_release,
        )

    def status(self, state: str, message: str, **extra) -> None:
        self.public.mkdir(mode=0o755, parents=True, exist_ok=True)
        self.public.chmod(0o755)
        if not hasattr(self, "progress"):
            self.progress = Progress(self.public / "status.json")
        self.progress.set(state, message, **extra)

    def platform_check(self) -> None:
        if self.runner(["dpkg", "--print-architecture"]).stdout.strip() != "arm64":
            raise UpdateError("This release requires a 64-bit ARM64 operating system.")
        values = {}
        for line in self.os_release.read_text().splitlines():
            if "=" in line:
                key, value = line.split("=", 1)
                values[key] = value.strip('"')
        if values.get("ID") not in ("debian", "raspbian") or values.get(
            "VERSION_CODENAME"
        ) not in ("bookworm", "trixie"):
            raise UpdateError(
                "Supported baseline: 64-bit Raspberry Pi OS Bookworm or Trixie."
            )

    def installed_version(self) -> str:
        return self.runner(
            ["dpkg-query", "--show", "--showformat=${Version}", PACKAGE]
        ).stdout.strip()

    @contextlib.contextmanager
    def lock(self):
        self.state.mkdir(mode=0o700, parents=True, exist_ok=True)
        with (self.state / "lock").open("a") as lock:
            try:
                fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
            except BlockingIOError as exc:
                raise BusyError("Another update operation is running.") from exc
            yield

    def stable_manifest(self, folder, fetch, signature_url):
        # Always fetch latest.json. On an unchanged feed reuse only the detached
        # signature, authenticating the fresh bytes with the pinned key again.
        cache = self.state / "stable-signature.json"
        digest = hashlib.sha256((folder / "update.json").read_bytes()).hexdigest()
        signature = folder / "update.sig"
        try:
            entry = json.loads(cache.read_bytes())
            if isinstance(entry, dict) and entry.get("sha256") == digest:
                signature.write_bytes(bytes.fromhex(entry["signature"]))
                return read_manifest(folder, self.key)
        except (OSError, KeyError, ValueError, TypeError, UpdateError):
            pass
        signature.unlink(missing_ok=True)
        fetch(signature_url, signature, 64)
        manifest = read_manifest(folder, self.key)
        atomic_json(cache, {"sha256": digest, "signature": signature.read_bytes().hex()}, 0o600)
        return manifest

    def check(self, tag=None, *, base=None, allow_older=False, bundle=None, background=False):
        with self.lock():
            self.platform_check()
            if (self.state / "transaction.json").exists():
                raise UpdateError(
                    "An interrupted installation needs administrator recovery."
                )
            if base is None and self.config.exists():
                base = json.loads(self.config.read_text()).get("release_base")
            base = base or DEFAULT_RELEASE_BASE
            stable = tag is None and bundle is None

            def fetch(url, path, limit, progress=None):
                if bundle is None:
                    if progress and self.downloader is download:
                        self.downloader(url, path, limit, progress=progress)
                    else:
                        self.downloader(url, path, limit)
                else:
                    source = bundle / path.name
                    if source.stat().st_size > limit:
                        raise UpdateError("Bundle file exceeds the size limit.")
                    shutil.copyfile(source, path)

            if background and stable:
                # Leave a ready update visible while polling. Explicit checks
                # still provide immediate progress feedback.
                self.progress = Progress(self.public / "status.json")
            else:
                self.status("checking", "Checking for updates.")
            with tempfile.TemporaryDirectory(
                prefix="download-", dir=self.state
            ) as temporary:
                folder = Path(temporary)
                if bundle is not None:
                    fetch("", folder / "update.json", 65536)
                elif not fetch_manifest(fetch, folder, tag, base):
                    self.status(
                        "unavailable",
                        "No stable release has been published yet.",
                        stable_check={"version": None, "checked_at": int(time.time())},
                    )
                    return None
                signature_url = ""
                if bundle is None:
                    signature_url = resolved_signature_url(folder, tag, base)
                if stable:
                    manifest = self.stable_manifest(folder, fetch, signature_url)
                else:
                    fetch(signature_url, folder / "update.sig", 64)
                    manifest = read_manifest(folder, self.key, stable=False)
                if tag and manifest["version"] != tag[1:]:
                    raise UpdateError("Signed version differs from the requested tag.")
                # Only a verified stable manifest can replace the last result.
                # Preview tags and offline packages have their own version.
                if stable:
                    self.progress.data["stable_check"] = {
                        "version": manifest["version"],
                        "checked_at": int(time.time()),
                    }
                installed = self.installed_version()
                comparison = self.runner(
                    [
                        "dpkg",
                        "--compare-versions",
                        manifest["package"]["deb_version"],
                        "ne" if allow_older else "gt",
                        installed,
                    ],
                    check=False,
                )
                if comparison.returncode != 0:
                    self.status("up_to_date", "Your kiosk is up to date.")
                    return None
                version = manifest["version"]
                ready = self.state / "ready"
                if ready.exists():
                    try:
                        cached = read_manifest(ready, self.key, stable=stable)
                        verify_package(ready, cached, self.runner)
                        if cached == manifest:
                            self.status(
                                "ready",
                                "An update is ready to install.",
                                version=version,
                            )
                            return version
                    except (
                        OSError,
                        ValueError,
                        UpdateError,
                        subprocess.SubprocessError,
                    ):
                        pass
                self.status("downloading", "Downloading an update.", version=version)
                package = manifest["package"]
                fetch(
                    release_prefix("v" + version, base) + package["file"]
                    if base
                    else package["url"],
                    folder / package["file"],
                    package["size"],
                    progress=lambda count: self.status(
                        "downloading",
                        "Downloading the signed kiosk package.",
                        version=version,
                        completed_bytes=count,
                        total_bytes=package["size"],
                    ),
                )
                self.status(
                    "verifying",
                    "Verifying the package signature and checksum.",
                    version=version,
                )
                verify_package(folder, manifest, self.runner)
                # Only replace the staged package once the replacement is verified.
                old = self.state / "stale-ready"
                if old.exists():
                    shutil.rmtree(old)
                if ready.exists():
                    ready.rename(old)
                try:
                    folder.rename(ready)
                except OSError:
                    if old.exists():
                        old.rename(ready)
                    raise
                if old.exists():
                    shutil.rmtree(old)
                self.status("ready", "An update is ready to install.", version=version)
                return version

    def ensure_host_stopped(self) -> None:
        # Also reject independently launched legacy hosts.
        # Never infer safety from the absence of a desktop connection.
        if conflicts := active_control_processes(self.proc):
            raise UpdateError(
                "Stop the robot host, manual drive, relay and old desktop before setup or updates: "
                + ", ".join(f"PID {pid} ({name})" for pid, name in conflicts)
            )

    def maintenance(self) -> None:
        with self.lock(), motion_lock():
            self.ensure_host_stopped()
            atomic_json(
                self.public / "maintenance.json",
                {"expires_at": int(time.time()) + 300},
                0o644,
            )
            self.status(
                "ready" if (self.state / "ready").exists() else "idle",
                "Maintenance is enabled for five minutes.",
            )

    def require_maintenance(self) -> None:
        permit = self.public / "maintenance.json"
        info = permit.lstat()
        if not stat.S_ISREG(info.st_mode) or info.st_uid != 0 or info.st_mode & 0o022:
            raise UpdateError("Invalid maintenance authorization.")
        expiry = json.loads(permit.read_text()).get("expires_at", 0)
        if not time.time() < expiry <= time.time() + 300:
            raise UpdateError("Maintenance authorization has expired.")
        self.ensure_host_stopped()
        permit.unlink()

    def user(self):
        name = json.loads(self.config.read_text())["kiosk_user"]
        if not re.fullmatch(r"[a-z_][a-z0-9_-]{0,31}", name):
            raise UpdateError("Invalid kiosk account.")
        account = pwd.getpwnam(name)
        if account.pw_uid == 0:
            raise UpdateError("The kiosk must run as a non-root account.")
        return account

    def session(self, args: list[str]):
        user = self.user()
        return self.runner(
            [
                "runuser",
                "--user",
                user.pw_name,
                "--",
                "env",
                f"XDG_RUNTIME_DIR=/run/user/{user.pw_uid}",
                f"DBUS_SESSION_BUS_ADDRESS=unix:path=/run/user/{user.pw_uid}/bus",
                "systemctl",
                "--user",
                *args,
            ]
        )

    def restart_and_wait(self, version: str) -> None:
        self.status(
            "restarting",
            "Restarting the kiosk and waiting for its ready signal.",
            version=version,
        )
        started = int(time.time())
        self.session(["daemon-reload"])
        self.session(["restart", "sourccey-kiosk.service"])
        marker = Path(f"/run/user/{self.user().pw_uid}/sourccey-kiosk/ready.json")
        start_wait = time.monotonic()
        while time.monotonic() - start_wait < 45:
            try:
                health = json.loads(marker.read_text())
                pid = int(
                    self.session(
                        [
                            "show",
                            "--property=MainPID",
                            "--value",
                            "sourccey-kiosk.service",
                        ]
                    ).stdout
                )
                if (
                    pid > 0
                    and health.get("pid") == pid
                    and health.get("version") == version
                    and health.get("ready_at", 0) >= started
                ):
                    return
            except (OSError, ValueError, subprocess.SubprocessError):
                pass
            time.sleep(0.2 if time.monotonic() - start_wait < 3 else 1)
        raise UpdateError(
            "The new kiosk did not report a loaded page within 45 seconds."
        )

    def install(self, directory: Path, *, stable: bool = True) -> dict:
        manifest = read_manifest(directory, self.key, stable=stable)
        package = verify_package(directory, manifest, self.runner)
        self.ensure_host_stopped()
        with cached_archives(package, manifest) as archives:
            self.runner(
                [
                    "apt-get",
                    "install",
                    "--no-download",
                    "--allow-downgrades",
                    "-y",
                    "-o",
                    f"Dir::Cache::archives={archives}",
                    str(package.resolve()),
                ],
                timeout=180,
            )
        if self.installed_version() != manifest["package"]["deb_version"]:
            raise UpdateError("Installed package version did not match the release.")
        # Activate the executable from this verified package while still
        # holding the motion lock. The same path handles rollback/recovery.
        # Legacy and UI-only installations need explicit full provisioning.
        runtime_path = self.config.with_name("runtime.json")
        target = manifest.get("source", {}).get("runtime", {})
        if (
            runtime_path.exists()
            and json.loads(runtime_path.read_text()).get("implementation") == "native"
            and target.get("implementation") == "native"
        ):
            self.runner(
                [
                    "/usr/bin/python3", "-I",
                    "/usr/lib/sourccey-kiosk/provision/runtime_setup.py",
                    "--activate-host", self.user().pw_name,
                ],
                timeout=60,
            )
            if json.loads(runtime_path.read_text()) != target:
                raise UpdateError("Installed host metadata differs from the signed package.")
        self.restart_and_wait(manifest["version"])
        return manifest

    def apply(
        self,
        *,
        rollback: bool = False,
        allow_older=False,
        expected_version=None,
        reinstall=False,
        touchscreen=False,
    ) -> None:
        if touchscreen and (rollback or reinstall or allow_older or expected_version):
            raise UpdateError(
                "The touchscreen can only install the next stable release."
            )
        # The observation worker holds the motion lock. Validate the signed
        # release and rollback copy before asking it to release hardware.
        with self.lock(), contextlib.ExitStack() as stack:
            if not touchscreen:
                stack.enter_context(motion_lock())
            self.platform_check()
            if (self.state / "transaction.json").exists():
                raise UpdateError(
                    "Recover the interrupted installation before applying another update."
                )
            if not touchscreen:
                self.require_maintenance()
            self.session(["is-active", "--quiet", "sourccey-kiosk.service"])
            target = self.state / (
                "installed" if reinstall else "previous" if rollback else "ready"
            )
            manifest = read_manifest(target, self.key, stable=touchscreen)
            if expected_version and manifest["version"] != expected_version:
                raise UpdateError(
                    "The staged release changed. Retry the requested update."
                )
            verify_package(target, manifest, self.runner)
            installed = self.installed_version()
            if (
                not rollback
                and not reinstall
                and not allow_older
                and self.runner(
                    [
                        "dpkg",
                        "--compare-versions",
                        manifest["package"]["deb_version"],
                        "gt",
                        installed,
                    ],
                    check=False,
                ).returncode
                != 0
            ):
                raise UpdateError("Update must be newer than the installed package.")
            # A verified copy of the currently installed release is required.
            current = self.state / "installed"
            prior = read_manifest(current, self.key, stable=False)
            verify_package(current, prior, self.runner)
            if prior["package"]["deb_version"] != installed:
                raise UpdateError(
                    "The rollback copy does not match the installed package."
                )
            if touchscreen:
                self._install_ready(target, manifest, prior)
            else:
                self._activate(target, manifest, prior, rollback, reinstall)
                self.status(
                    "installed",
                    "The kiosk was reinstalled."
                    if reinstall
                    else "The kiosk update is installed.",
                    version=manifest["version"],
                )

    def _install_ready(self, target, manifest, prior):
        # Only the fixed local systemd job uses this path. Never issue a
        # general maintenance permit or accept a package path from the UI.
        from update_host import HostBusy, UpdateHost

        version = manifest["version"]
        permit = self.public / "maintenance.json"
        if (
            permit.exists()
            and json.loads(permit.read_text())["expires_at"] > time.time()
        ):
            self.require_maintenance()
        host = UpdateHost(self.runner) if self.config.with_name("runtime.json").exists() else None
        self.status(
            "installing",
            "Checking robot activity before installation.",
            version=version,
        )
        warning = ""
        try:
            try:
                if host:
                    host.pause(active_control_processes(self.proc))
                with motion_lock():
                    self.ensure_host_stopped()
                    self._activate(target, manifest, prior)
            finally:
                # Release the motion lock first. Never resume hardware with an
                # incomplete transaction, including a failed rollback.
                if (
                    host
                    and host.paused
                    and not (self.state / "transaction.json").exists()
                ):
                    self.status(
                        "restarting", "Restoring observations and checking hardware."
                    )
                    if active_control_processes(self.proc):
                        warning = "Another controller is running. Check observations in Robot maintenance."
                    else:
                        warning = host.restore()
        except HostBusy as exc:
            self.status("ready", str(exc), version=version, hardware_warning=warning)
            return
        except RolledBackError:
            self.status(
                "rolled_back",
                "The update failed. The previous kiosk was restored.",
                version=prior["version"],
                hardware_warning=warning,
            )
            raise
        except Exception:
            if warning:
                self.status(
                    "error",
                    "The installation could not finish.",
                    hardware_warning=warning,
                )
            raise
        message = "The kiosk update is installed."
        if host and host.paused and not warning:
            message += " Observations restored. IMU, arm motors and cameras are reporting. Motor actions are off."
        elif host and not host.paused:
            message += " Observations were already off and remain off."
        self.status("installed", message, version=version, hardware_warning=warning)

    def _activate(self, target, manifest, prior, rollback=False, reinstall=False):
        current = self.state / "installed"
        # Keep recovery material on disk if a process, package operation, or
        # power interruption prevents the transaction from completing.
        transaction = Path(tempfile.mkdtemp(prefix="transaction-", dir=self.state))
        try:
            backup = transaction / "backup"
            selected = transaction / "selected"
            shutil.copytree(current, backup)
            shutil.copytree(target, selected)
            self.status(
                "installing",
                "Installing the kiosk update.",
                version=manifest["version"],
            )
            journal = self.state / "transaction.json"
            atomic_json(
                journal,
                {
                    "from": prior["version"],
                    "to": manifest["version"],
                    "directory": transaction.name,
                },
                0o600,
            )
            try:
                self.install(selected, stable=False)
            except Exception as failure:
                try:
                    self.install(backup, stable=False)
                    journal.unlink()
                except Exception as recovery:
                    raise UpdateError(
                        "Installation and automatic rollback failed; administrator recovery is required."
                    ) from recovery
                self.status(
                    "rolled_back",
                    "The update failed; the previous kiosk was restored.",
                    failure=(getattr(failure, "stderr", None) or str(failure))[-600:],
                    target_version=manifest["version"],
                )
                raise RolledBackError("Update failed and was rolled back.") from failure
            if not reinstall:
                previous = self.state / "previous"
                if previous.exists():
                    shutil.rmtree(previous)
                shutil.copytree(backup, previous)
            shutil.rmtree(current)
            shutil.copytree(selected, current)
            journal.unlink()
            if not rollback and not reinstall:
                shutil.rmtree(target)
        finally:
            if not (self.state / "transaction.json").exists():
                shutil.rmtree(transaction)

    def repair_runtime(self) -> None:
        with self.lock():
            with motion_lock():
                self.platform_check()
                self.require_maintenance()
                if (self.state / "transaction.json").exists():
                    raise UpdateError("Recover the interrupted kiosk update first.")
                user = self.user()
                self.progress = Progress(self.public / "status.json", "runtime")
                self.status(
                    "repairing_runtime",
                    "Installing the robot runtime bundled with this kiosk release.",
                )
                self.runner(["systemctl", "stop", "sourccey-host.service"])
                self.runner(
                    [
                        "/usr/bin/python3",
                        "-I",
                        "/usr/lib/sourccey-kiosk/provision/runtime_setup.py",
                        user.pw_name,
                    ],
                    timeout=3600,
                )
            # A fresh supervisor returns with motor actions disabled.
            self.runner(["systemctl", "start", "sourccey-host.service"])
            self.status(
                "runtime_installed",
                "Robot runtime installed. Motor actions remain disabled.",
            )

    def recover(self) -> None:
        with self.lock(), motion_lock():
            self.platform_check()
            self.require_maintenance()
            journal = self.state / "transaction.json"
            name = json.loads(journal.read_text()).get("directory", "")
            if not re.fullmatch(r"transaction-[a-zA-Z0-9_-]+", name):
                raise UpdateError("Invalid recovery journal.")
            transaction = self.state / name
            backup = transaction / "backup"
            restored = self.install(backup, stable=False)
            installed = self.state / "installed"
            if installed.exists():
                shutil.rmtree(installed)
            shutil.copytree(backup, installed)
            journal.unlink()
            shutil.rmtree(transaction)
            self.status(
                "rolled_back",
                "The previous kiosk was restored after an interrupted update.",
                version=restored["version"],
            )


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument(
        "operation",
        choices=(
            "check",
            "apply",
            "install_ready",
            "maintenance",
            "rollback",
            "recover",
            "update",
            "repair_runtime",
            "reinstall",
        ),
    )
    parser.add_argument("--tag")
    parser.add_argument("--bundle", type=Path)
    parser.add_argument("--release-base-url")
    args = parser.parse_args()
    if args.tag and args.bundle:
        parser.error("Choose a tag or a bundle.")
    if (args.tag or args.bundle or args.release_base_url) and args.operation not in (
        "check",
        "update",
        "rollback",
    ):
        parser.error("Release selection applies to check, update or rollback.")
    if os.geteuid() != 0:
        parser.error("This fixed-function helper must run as root.")
    os.umask(0o077)
    updater = Updater()
    try:
        if args.operation in ("update", "rollback") and (
            args.operation == "update" or args.tag or args.bundle
        ):
            version = updater.check(
                args.tag,
                base=args.release_base_url,
                bundle=args.bundle,
                allow_older=args.operation == "rollback",
            )
            if version:
                updater.maintenance()
                updater.apply(
                    allow_older=args.operation == "rollback", expected_version=version
                )
        elif args.operation == "check":
            updater.check(
                args.tag, base=args.release_base_url, bundle=args.bundle,
                background=os.environ.get("TRIGGER_UNIT") == "sourccey-kiosk-check.timer",
            )
        elif args.operation == "rollback":
            updater.maintenance()
            updater.apply(rollback=True)
        elif args.operation == "reinstall":
            updater.apply(reinstall=True)
        elif args.operation in ("apply", "install_ready"):
            updater.apply(touchscreen=args.operation == "install_ready")
        else:
            getattr(updater, args.operation)()
        return 0
    except BusyError as exc:
        print(str(exc), flush=True)
        return 75
    except RolledBackError as exc:
        print(str(exc), flush=True)
        return 1
    except Exception as exc:
        # A failed download or install never changes boot/session dependencies.
        updater.status("error", str(exc)[:300])
        print(f"Kiosk update: {exc}", flush=True)
        return 1


if __name__ == "__main__":
    raise SystemExit(main())
