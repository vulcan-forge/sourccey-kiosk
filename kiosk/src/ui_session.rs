//! A UI lease, separate from the hardware host's lock and lifecycle.
use serde_json::Value;
use std::fs::{File, OpenOptions};
use std::os::unix::fs::OpenOptionsExt;
use std::path::{Path, PathBuf};

pub fn development() -> bool {
    std::env::var("SOURCCEY_KIOSK_DEV").as_deref() == Ok("1")
}

pub fn runtime_dir() -> Option<PathBuf> {
    std::env::var_os("XDG_RUNTIME_DIR").map(|path| {
        PathBuf::from(path).join(if development() {
            "sourccey-kiosk-dev"
        } else {
            "sourccey-kiosk"
        })
    })
}

pub fn check_host(state: &Value, expected: &str) -> Result<(), String> {
    if state["protocol"].as_u64() != Some(1) {
        return Err("The installed robot host uses an unsupported UI protocol.".into());
    }
    if state["runtime"]["implementation"] != "native"
        || state["runtime"]["version"].as_str() != Some(expected)
    {
        return Err(
            "Dev UI/runtime mismatch. Use compatible source; dev mode never upgrades the host."
                .into(),
        );
    }
    Ok(())
}

fn lock(path: &Path) -> Result<File, String> {
    let file = OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .mode(0o600)
        .open(path)
        .map_err(|error| format!("Cannot open UI lock: {error}"))?;
    file.try_lock().map_err(|_| {
        "Another Sourccey UI owns this display. Stop it before switching UI versions.".to_string()
    })?;
    Ok(file)
}

pub fn acquire() -> Result<Option<File>, String> {
    let installed = Path::new("/etc/sourccey-kiosk/updater.json").exists();
    if cfg!(debug_assertions) && installed && !development() {
        return Err("Use python3 scripts/robot_dev.py start on an installed robot; it manages UI handover and recovery.".into());
    }
    if development() {
        let folder = runtime_dir().ok_or("No private development runtime directory")?;
        let lease: Value = serde_json::from_slice(
            &std::fs::read(folder.join("lease.json"))
                .map_err(|_| "No managed dev session. Use python3 scripts/robot_dev.py start.")?,
        )
        .map_err(|_| "Invalid dev session lease")?;
        let invocation = std::env::var("INVOCATION_ID").map_err(|_| "No managed dev service")?;
        if invocation.is_empty()
            || lease["invocation_id"].as_str() != Some(&invocation)
            || !lease["manager_pid"]
                .as_u64()
                .is_some_and(|pid| Path::new(&format!("/proc/{pid}")).exists())
        {
            return Err("The managed dev session is no longer active.".into());
        }
        let state = crate::station::request(serde_json::json!({"op":"status"}))?;
        let pins: Value = serde_json::from_str(include_str!("../../deploy/robot/runtime.json"))
            .map_err(|_| "Invalid source runtime pins")?;
        check_host(
            &state,
            pins["version"].as_str().ok_or("Missing runtime pin")?,
        )?;
        // Compilation has finished. Only now retire the installed UI, never the host.
        let stopped = std::process::Command::new("/usr/bin/systemctl")
            .args(["--user", "stop", "sourccey-kiosk.service"])
            .status()
            .map_err(|_| "Cannot stop the installed UI")?;
        if !stopped.success() {
            return Err("Cannot hand over the installed UI. The host was not changed.".into());
        }
    }
    let Some(directory) = std::env::var_os("XDG_RUNTIME_DIR") else {
        if installed || development() {
            return Err("The robot login has no private runtime directory.".into());
        }
        return Ok(None);
    };
    // Never put this lock inside a service RuntimeDirectory, or unlink it on exit:
    // another UI could otherwise lock a different inode while this one still runs.
    lock(&PathBuf::from(directory).join("sourccey-kiosk-ui.lock")).map(Some)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn only_one_ui_owns_the_lock_and_exit_releases_it() {
        let path =
            std::env::temp_dir().join(format!("sourccey-ui-test-{}.lock", std::process::id()));
        let first = lock(&path).unwrap();
        assert!(lock(&path).is_err());
        drop(first);
        assert!(lock(&path).is_ok());
        std::fs::remove_file(path).unwrap();
    }

    #[test]
    fn dev_requires_matching_installed_protocol_and_runtime() {
        let state =
            json!({"protocol": 1, "runtime": {"implementation":"native","version":"expected"}});
        assert!(check_host(&state, "expected").is_ok());
        assert!(check_host(&state, "different").is_err());
        assert!(check_host(
            &json!({"protocol":2,"runtime":{"implementation":"native","version":"expected"}}),
            "expected"
        )
        .is_err());
    }
}
