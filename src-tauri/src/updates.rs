#[path = "shared/updates.rs"]
mod core;
pub fn report_loaded_page() {
    core::report_loaded_page(env!("CARGO_PKG_VERSION"));
}

#[tauri::command]
pub fn get_update_status() -> serde_json::Value {
    core::get_update_status(env!("CARGO_PKG_VERSION"))
}

async fn start_job(unit: &'static str) -> Result<(), String> {
    tauri::async_runtime::spawn_blocking(move || core::start_job(unit))
        .await
        .map_err(|_| "The update request could not finish.".to_string())?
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
