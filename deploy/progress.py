"""Display-only setup progress shared by source setup and the fixed updater."""

import json
import os
import tempfile
import time
import uuid
from pathlib import Path

BUSY = {
    "preparing",
    "checking",
    "building",
    "downloading",
    "verifying",
    "installing",
    "repairing_runtime",
    "restarting",
}


class Progress:
    def __init__(self, path, source="download", *, resume=False, **fields):
        self.path = Path(path) if path is not None else None
        previous = {}
        if resume and self.path is not None:
            try:
                candidate = json.loads(self.path.read_text())
                if candidate.get("state") in BUSY:
                    previous = candidate
            except (OSError, ValueError):
                pass
        self.data = previous or {
            "operation_id": uuid.uuid4().hex,
            "started_at": int(time.time()),
            "source": source,
        }
        self.data.update(fields)

    @classmethod
    def user(cls, source, **fields):
        runtime = Path(os.environ.get("XDG_RUNTIME_DIR", f"/run/user/{os.getuid()}"))
        return cls(
            runtime / "sourccey-kiosk/setup-progress.json"
            if runtime.is_dir()
            else None,
            source,
            **fields,
        )

    def set(self, state, message, **fields):
        if state != self.data.get("state"):
            for key in ("completed_bytes", "total_bytes"):
                self.data.pop(key, None)
        if state == "error":
            self.data["failed_stage"] = self.data.get("state")
        self.data.update(
            state=state,
            message=message,
            updated_at=int(time.time()),
            updated_at_ms=time.time_ns() // 1_000_000,
            pid=os.getpid(),
            **fields,
        )
        try:
            self.data["pid_start"] = (
                Path(f"/proc/{os.getpid()}/stat")
                .read_text()
                .rsplit(") ", 1)[1]
                .split()[19]
            )
        except (OSError, IndexError):
            self.data.pop("pid_start", None)
        if self.path is None:
            return  # Headless first setup has no login session to display progress.
        self.path.parent.mkdir(mode=0o755, parents=True, exist_ok=True)
        if os.geteuid() == 0:
            self.path.parent.chmod(0o755)
        with tempfile.NamedTemporaryFile(
            mode="w", dir=self.path.parent, prefix=".progress-", delete=False
        ) as stream:
            temporary = Path(stream.name)
            try:
                json.dump(self.data, stream)
                stream.flush()
                os.fsync(stream.fileno())
                temporary.chmod(0o644)
                os.replace(temporary, self.path)
            finally:
                temporary.unlink(missing_ok=True)
