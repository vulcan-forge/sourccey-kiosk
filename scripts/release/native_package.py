"""Assemble a single ARM64 Debian archive from the two native builds."""

import json
from pathlib import Path
import shutil
import subprocess
import tempfile

import release

ROOT = release.ROOT
UI = "/usr/lib/sourccey-kiosk/sourccey-gtk4"
HOST = "/usr/lib/sourccey-kiosk/provision/robot/sourccey-host"


def require_arm64(path):
    with path.open("rb") as stream:
        header = stream.read(64)
    if (len(header) != 64 or header[:6] != b"\x7fELF\x02\x01"
            or int.from_bytes(header[18:20], "little") != 183
            or not path.stat().st_mode & 0o111):
        raise ValueError(f"Expected an executable ARM64 ELF file: {path}")


def check_script(path):
    if not path.stat().st_mode & 0o111 or b"\r" in path.read_bytes():
        raise ValueError(f"Check executable permissions and Linux line endings: {path}")
    subprocess.run(["sh", "-n", str(path)], check=True)


def build(output):
    version = release.validate("v" + release.current_version())
    files = json.loads((ROOT / "deploy/package-files.json").read_text())
    for destination in (UI, HOST):
        require_arm64(ROOT / files[destination])
    for name in ("postinst", "postrm", "session/sourccey-kiosk", "session/sourccey-kiosk-session"):
        check_script(ROOT / "deploy" / name)
    output.mkdir(parents=True, exist_ok=True)
    package = output / f"sourccey-kiosk_{version}_arm64.deb"
    with tempfile.TemporaryDirectory(dir=output) as temp:
        stage = Path(temp) / "package"
        control = stage / "DEBIAN"
        control.mkdir(parents=True)
        for name, source in files.items():
            original = ROOT / source
            target = stage / name.lstrip("/")
            target.parent.mkdir(parents=True, exist_ok=True)
            shutil.copyfile(original, target)
            target.chmod(0o755 if original.stat().st_mode & 0o111 else 0o644)
        for script in ("postinst", "postrm"):
            shutil.copyfile(ROOT / "deploy" / script, control / script)
            (control / script).chmod(0o755)
        (control / "control").write_text(
            "Package: sourccey-kiosk\n"
            f"Version: {version.replace('-', '~', 1)}\n"
            "Architecture: arm64\n"
            "Maintainer: Vulcan Robotics\n"
            "Depends: libgtk-4-1 (>= 4.8), librsvg2-common, python3 (>= 3.11), "
            "openssl, polkitd, util-linux, network-manager, python3-pexpect, "
            "udev, libzmq5, python3-smbus\n"
            "Description: Sourccey robot touchscreen interface and native host\n"
        )
        archive = Path(temp) / package.name
        subprocess.run(
            ["dpkg-deb", "--build", "--root-owner-group", "-Zzstd", "-z3",
             str(stage), str(archive)], check=True,
        )
        release.verify_payload(archive)
        archive.replace(package)
    return package


if __name__ == "__main__":
    print(build(ROOT / "dist/deb"))
