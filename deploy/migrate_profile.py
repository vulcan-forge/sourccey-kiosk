"""One-time import of calibration and pairing data. Run as the kiosk user."""
import json
import os
import tempfile
import uuid
from pathlib import Path


def create_json(target, value):
    target.parent.mkdir(mode=0o700, parents=True, exist_ok=True)
    payload = json.dumps(value, allow_nan=False)
    with tempfile.NamedTemporaryFile(dir=target.parent, mode="w", delete=False) as tmp:
        staged = Path(tmp.name)
        tmp.write(payload)
        tmp.flush()
        os.fsync(tmp.fileno())
    try:
        os.link(staged, target)
    except FileExistsError:
        pass
    finally:
        staged.unlink(missing_ok=True)


def migrate(home):
    identity = home / ".config/sourccey-kiosk/device-id.json"
    if not identity.exists():
        create_json(identity, str(uuid.uuid4()))
    uuid.UUID(json.loads(identity.read_text()))
    # Only read existing JSON. Never import packages or execute files from the cache.
    old = home / ".cache/huggingface/lerobot"
    new = home / ".local/share/sourccey"
    files = [
        "calibration/robots/sourccey_follower/sourccey_left.json",
        "calibration/robots/sourccey_follower/sourccey_right.json",
        "calibration/robots/sourccey_z_actuator/sourccey_z_actuator.json",
    ]
    files.extend(
        f"pairing/{env}/vulcan_app_credentials.json"
        for env in ("local", "staging", "production")
    )
    for name in files:
        src = old / name
        if (new / name).exists() or not src.is_file() or src.is_symlink():
            continue
        try:
            if src.stat().st_size > 65536:
                raise ValueError("Unexpected file size")
            data = json.loads(src.read_bytes())
            if not isinstance(data, dict):
                raise ValueError("Malformed profile")
            create_json(new / name, data)
        except (ValueError, OSError) as exc:
            raise ValueError(f"Check existing profile {name} before migration.") from exc


if __name__ == "__main__":
    if os.geteuid() == 0:
        raise SystemExit("Run as the kiosk account.")
    migrate(Path.home())
