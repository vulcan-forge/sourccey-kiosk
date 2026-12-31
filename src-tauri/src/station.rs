mod display;
use serde_json::Value;
use std::io::{Read, Write};
use std::os::unix::net::UnixStream;
use std::process::{Command, Stdio};
use std::time::Duration;

pub(crate) fn request(input: Value) -> Result<Value, String> {
    let mut bytes = serde_json::to_vec(&input).map_err(|_| "Invalid request")?;
    if bytes.len() > 4000 {
        return Err("Request too large".into());
    }
    bytes.push(b'\n');
    let mut output = Vec::new();
    let audio = matches!(
        input["op"].as_str(),
        Some("audioStatus" | "audioDirection" | "audioVolume" | "audioTest")
    );
    match input["op"].as_str().unwrap_or_default() {
        "status" | "calibration" | "observe" | "disarm" | "remote" | "local" | "stop" | "drive"
        | "calibrate" | "full" | "qa" | "qaSection" | "maintenancePulse" | "untorque"
        | "audioStatus" | "audioDirection" | "audioVolume" | "audioTest" => {
            let mut socket = UnixStream::connect(if audio {
                "/run/sourccey-host/audio-control"
            } else {
                "/run/sourccey-host/control"
            })
            .map_err(|_| "Robot service unavailable")?;
            socket
                .set_read_timeout(Some(Duration::from_secs(if audio { 11 } else { 1 })))
                .map_err(|_| "Socket unavailable")?;
            socket.write_all(&bytes).map_err(|_| "Robot disconnected")?;
            socket
                .take(131072)
                .read_to_end(&mut output)
                .map_err(|_| "Robot request timed out")?;
        }
        "deviceStats" => return Ok(crate::system::device::snapshot()),
        "system" => return Ok(crate::system::snapshot()),
        "logs" | "clearLogs" | "environmentStatus" | "saveHotspot" | "hotspotSecret"
        | "wifiMode" | "pair" | "robotCode" | "robotDisplay" | "pairStatus" | "environment"
        | "password" | "network" | "join" | "hotspot" | "activate" | "forget" | "disconnect"
        | "ethernet" | "radio" => {
            let mut child = Command::new("/usr/bin/python3")
                .args(["-I", "/usr/lib/sourccey-kiosk/station.py"])
                .stdin(Stdio::piped())
                .stdout(Stdio::piped())
                .spawn()
                .map_err(|_| "Settings unavailable")?;
            child
                .stdin
                .take()
                .ok_or("Missing input")?
                .write_all(&bytes)
                .map_err(|_| "Settings unavailable")?;
            output = child
                .wait_with_output()
                .map_err(|_| "Settings unavailable")?
                .stdout;
        }
        _ => return Err("Unsupported request".into()),
    }
    let mut reply: Value = serde_json::from_slice(&output)
        .map_err(|_| "Install the kiosk services to use this feature.")?;
    reply.get_mut("data").map(Value::take).ok_or_else(|| {
        reply["error"]
            .as_str()
            .unwrap_or("Operation failed")
            .to_string()
    })
}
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
