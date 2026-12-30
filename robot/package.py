"""Assemble the offline Pi trial on a build machine using only the standard library."""
import hashlib
import io
import sys
import tarfile
from pathlib import Path

ROOT = Path(__file__).resolve().parent


def package(binary, output):
    raw = binary.read_bytes()
    if raw[:6] != b"\x7fELF\x02\x01" or raw[18:20] != b"\xb7\x00":
        raise ValueError("Expected a little-endian Linux AArch64 ELF")
    files = {
        "sourccey-host": raw,
        "native_trial.py": (ROOT.parent / "deploy" / "native_trial.py").read_bytes(),
        "migrate_profile.py": (ROOT.parent / "deploy" / "migrate_profile.py").read_bytes(),
        "measure_pi.py": (ROOT.parent / "scripts" / "measure_pi.py").read_bytes(),
        "README.md": (ROOT / "README.md").read_bytes(),
    }
    files["SHA256SUMS"] = "".join(
        f"{hashlib.sha256(data).hexdigest()}  {name}\n" for name, data in files.items()
    ).encode()
    with tarfile.open(output, "w:gz") as archive:
        for name, data in files.items():
            info = tarfile.TarInfo(name)
            info.size = len(data)
            info.mode = 0o755 if name == "sourccey-host" else 0o644
            archive.addfile(info, io.BytesIO(data))
    with tarfile.open(output, "r:gz") as archive:
        for name, data in files.items():
            if archive.extractfile(name).read() != data:
                raise IOError(f"Failed to verify {name}")
    print(output, hashlib.sha256(output.read_bytes()).hexdigest())


if __name__ == "__main__":
    package(Path(sys.argv[1]), Path(sys.argv[2]))
