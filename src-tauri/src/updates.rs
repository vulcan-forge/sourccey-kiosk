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
    let expires = read_json(Path::new("/run/sourccey-kiosk-updater/maintenance.json"))
        .and_then(|value| value.get("expires_at").and_then(Value::as_u64));
    status["maintenance_ready"] =
        json!(expires.is_some_and(|expiry| expiry > now() && expiry <= now() + 300));
    status["current_version"] = json!(env!("CARGO_PKG_VERSION"));
    status["configured"] = json!(configured);
    status["runtime_installed"] =
        read_json(Path::new("/etc/sourccey-kiosk/runtime.json")).unwrap_or(Value::Null);
    status["runtime_target"] = read_json(Path::new(
        "/usr/lib/sourccey-kiosk/provision/robot/runtime.json",
    ))
    .unwrap_or(Value::Null);
    status
}

async fn start_job(unit: &'static str) -> Result<(), String> {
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
    let Ok(directory) = std::env::var("XDG_RUNTIME_DIR") else {
        return;
    };
    let folder = Path::new(&directory).join("sourccey-kiosk");
    if fs::create_dir_all(&folder).is_err() {
        return;
    }
    let temporary = folder.join(".ready.json");
    let body = json!({ "version": env!("CARGO_PKG_VERSION"), "pid": std::process::id(), "ready_at": now() });
    if fs::write(&temporary, body.to_string()).is_ok() {
        let _ = fs::rename(temporary, folder.join("ready.json"));
    }
}
