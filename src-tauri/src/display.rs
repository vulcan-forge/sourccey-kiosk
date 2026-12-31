#[path = "shared/power.rs"]
mod power;
pub use power::DisplayPower;
use serde_json::Value;

#[tauri::command]
pub async fn set_screen_idle(
    idle: bool,
    state: tauri::State<'_, DisplayPower>,
) -> Result<Value, String> {
    let display = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || display.set(idle))
        .await
        .map_err(|_| "Display request interrupted".to_string())?
}
