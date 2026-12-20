use serde_json::{json, Value};
use std::fs;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

fn now() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs()
}

fn read_json(path: &Path) -> Option<Value> {
    let metadata = fs::metadata(path).ok()?;
    if !metadata.is_file() || metadata.len() > 16_384 {
        return None;
    }
    serde_json::from_slice(&fs::read(path).ok()?).ok()
}

fn progress_time(value: &Value) -> u64 {
    value
        .get("updated_at_ms")
        .and_then(Value::as_u64)
        .unwrap_or_else(|| value.get("updated_at").and_then(Value::as_u64).unwrap_or(0) * 1000)
}

fn busy(state: &str) -> bool {
    matches!(
        state,
        "preparing"
            | "checking"
            | "building"
            | "downloading"
            | "verifying"
            | "installing"
            | "repairing_runtime"
            | "restarting"
    )
}

fn detect_interruption(status: &mut Value) {
    if !busy(status.get("state").and_then(Value::as_str).unwrap_or("")) {
        return;
    }
    let Some(pid) = status.get("pid").and_then(Value::as_u64) else {
        return;
    };
    let expected = status.get("pid_start").and_then(Value::as_str);
    let alive = fs::read_to_string(format!("/proc/{pid}/stat"))
        .ok()
        .is_some_and(|stat| {
            expected.is_none_or(|start| {
                stat.rsplit_once(") ")
                    .is_some_and(|(_, fields)| fields.split_whitespace().nth(19) == Some(start))
            })
        });
    if !alive {
        status["failed_stage"] = status["state"].clone();
        status["state"] = json!("interrupted");
        status["message"] = json!("The update process stopped before reporting completion. Check the setup terminal or update logs before retrying.");
    }
}

#[tauri::command]
pub fn get_update_status() -> Value {
    let configured = Path::new("/etc/sourccey-kiosk/update-public.pem").exists();
    let mut status = read_json(Path::new("/run/sourccey-kiosk-updater/status.json"))
        .filter(Value::is_object)
        .unwrap_or_else(|| {
            json!({
                "state": if configured { "idle" } else { "unconfigured" },
                "message": if configured { "Updates are checked in the background." }
                    else { "Updates have not been set up on this kiosk yet." }
            })
        });
    // Source builds run as the login account. This is display-only state; root
    // update authorization is always checked by the fixed updater service.
    if let Ok(directory) = std::env::var("XDG_RUNTIME_DIR") {
        if let Some(setup) =
            read_json(&Path::new(&directory).join("sourccey-kiosk/setup-progress.json"))
                .filter(Value::is_object)
        {
            if progress_time(&setup) > progress_time(&status) {
                let stable_check = status.get("stable_check").cloned();
                status = setup;
                if let Some(check) = stable_check {
                    status["stable_check"] = check;
                }
            }
        }
    }
    detect_interruption(&mut status);
    let expires = read_json(Path::new("/run/sourccey-kiosk-updater/maintenance.json"))
        .and_then(|value| value.get("expires_at").and_then(Value::as_u64));
    status["maintenance_ready"] =
        json!(expires.is_some_and(|expiry| expiry > now() && expiry <= now() + 300));
    status["current_version"] = json!(env!("CARGO_PKG_VERSION"));
    if status.get("version").and_then(Value::as_str) == Some(env!("CARGO_PKG_VERSION")) {
        status["restart_required"] = json!(false);
    }
    status["configured"] = json!(configured);
    status["development"] = json!(crate::ui_session::development());
    if crate::ui_session::development() {
        status["maintenance_ready"] = json!(false);
    }
    status["runtime_installed"] =
        read_json(Path::new("/etc/sourccey-kiosk/runtime.json")).unwrap_or(Value::Null);
    status["runtime_target"] = read_json(Path::new(
        "/usr/lib/sourccey-kiosk/provision/robot/runtime.json",
    ))
    .unwrap_or(Value::Null);
    status
}

async fn start_job(unit: &'static str) -> Result<(), String> {
    if crate::ui_session::development() {
        return Err(
            "Exit development mode and use the installed kiosk for updates or runtime repair."
                .into(),
        );
    }
    #[cfg(target_os = "linux")]
    {
        tauri::async_runtime::spawn_blocking(move || {
            let result = std::process::Command::new("/usr/bin/systemctl")
                .args(["--no-ask-password", "--no-block", "start", unit])
                .output()
                .map_err(|_| "The update service is unavailable.".to_string())?;
            if result.status.success() {
                Ok(())
            } else {
                Err("Updates need administrator setup on this kiosk.".to_string())
            }
        })
        .await
        .map_err(|_| "The update request could not finish.".to_string())?
    }
    #[cfg(not(target_os = "linux"))]
    {
        let _ = unit;
        Err("Updates are available on installed Linux kiosks.".to_string())
    }
}

#[tauri::command]
pub async fn check_for_update() -> Result<(), String> {
    start_job("sourccey-kiosk-check.service").await
}

#[tauri::command]
pub async fn install_update() -> Result<(), String> {
    start_job("sourccey-kiosk-apply.service").await
}

#[tauri::command]
pub async fn repair_robot_runtime() -> Result<(), String> {
    start_job("sourccey-kiosk-runtime.service").await
}

#[tauri::command]
pub async fn reinstall_kiosk() -> Result<(), String> {
    start_job("sourccey-kiosk-reinstall.service").await
}

pub fn report_loaded_page() {
    let Some(folder) = crate::ui_session::runtime_dir() else {
        return;
    };
    if fs::create_dir_all(&folder).is_err() {
        return;
    }
    let temporary = folder.join(".ready.json");
    let body = json!({ "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id(), "ready_at": now(), "invocation_id": std::env::var("INVOCATION_ID").ok() });
    if fs::write(&temporary, body.to_string()).is_ok() {
        let _ = fs::rename(temporary, folder.join("ready.json"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn exited_setup_is_interrupted_but_completed_setup_stays_complete() {
        let mut status = json!({"state":"building", "pid":u32::MAX, "pid_start":"0"});
        detect_interruption(&mut status);
        assert_eq!(status["state"], "interrupted");
        assert_eq!(status["failed_stage"], "building");
        status["state"] = json!("installed");
        detect_interruption(&mut status);
        assert_eq!(status["state"], "installed");
    }

    #[test]
    fn current_setup_process_remains_active() {
        let mut status = json!({"state":"building", "pid":std::process::id()});
        detect_interruption(&mut status);
        assert_eq!(status["state"], "building");
    }
}
