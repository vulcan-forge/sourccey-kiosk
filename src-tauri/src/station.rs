mod display;
#[path = "shared/station.rs"]
mod transport;
use serde_json::Value;
pub(crate) use transport::request;

#[tauri::command]
pub async fn station(mut input: Value) -> Result<Value, String> {
    tauri::async_runtime::spawn_blocking(move || {
        let revision = if input["op"] == "status" {
            input
                .as_object_mut()
                .and_then(|map| map.remove("displayRevision"))
                .and_then(|v| v.as_u64())
        } else {
            None
        };
        let data = request(input)?;
        Ok(match revision {
            Some(previous) => display::reply(data, previous),
            None => data,
        })
    })
    .await
    .map_err(|_| "Request interrupted".to_string())?
}
