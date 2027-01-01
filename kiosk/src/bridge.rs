//! GTK may run beside the installed UI only as a read-only observer.
//! Mutations pass through the command allowlist and supervised services.
use gtk::{gio, glib, prelude::*};
use serde_json::Value;
use std::{cell::Cell, rc::Rc, sync::OnceLock, time::Duration};

#[derive(Clone, Copy, PartialEq)]
pub enum Mode {
    Offline,
    Preview,
    Kiosk,
    #[cfg(test)]
    Fixture,
}
static MODE: OnceLock<Mode> = OnceLock::new();
pub fn init(mode: Mode) {
    assert!(MODE.set(mode).is_ok());
}
pub fn enabled() -> bool {
    MODE.get() == Some(&Mode::Kiosk)
}
// Only UI controls can opt into the in-process fixture. Hardware access,
// display power, shutdown flushing and service readiness still require Kiosk.
pub fn interactive() -> bool {
    #[cfg(test)]
    if MODE.get() == Some(&Mode::Fixture) {
        return true;
    }
    enabled()
}
type Reply = Result<Value, String>;

fn dispatch(mode: Mode, input: Value) -> Reply {
    #[cfg(test)]
    if mode == Mode::Fixture {
        return crate::smoke::reply(&input);
    }
    let op = input["op"].as_str().unwrap_or_default();
    if mode == Mode::Offline {
        return Err("Offline preview".into());
    }
    if mode == Mode::Preview
        && !matches!(
            op,
            "status"
                | "audioStatus"
                | "system"
                | "deviceStats"
                | "get_update_status"
                | "calibration"
        )
    {
        return Err("Read-only preview. Open the controlling kiosk to use this feature.".into());
    }
    let job = match op {
        "get_update_status" => return Ok(crate::updates::get_update_status(crate::version())),
        "check_for_update" => "sourccey-kiosk-check.service",
        "install_update" => "sourccey-kiosk-apply.service",
        "repair_robot_runtime" => "sourccey-kiosk-runtime.service",
        "reinstall_kiosk" => "sourccey-kiosk-reinstall.service",
        _ => return crate::station::request(input),
    };
    crate::updates::start_job(job).map(|_| Value::Null)
}

async fn execute(input: Value) -> Reply {
    let mode = *MODE.get().unwrap();
    gio::spawn_blocking(move || {
        let channel = input["op"].as_str().and_then(crate::telemetry::monitor);
        let started = std::time::Instant::now();
        let reply = dispatch(mode, input);
        if let Some(channel) = channel {
            channel.publish(started, reply.as_ref().ok());
        }
        reply
    })
    .await
    .unwrap_or_else(|_| Err("Kiosk worker stopped".into()))
}

pub fn call(input: Value, done: impl FnOnce(Reply) + 'static) {
    glib::spawn_future_local(async move { done(execute(input).await) });
}

/// Each map starts one serial polling loop. Drop in-flight responses if the
/// owner was unmapped (even briefly) while waiting on a service.
pub fn poll(owner: &impl IsA<gtk::Widget>, ms: u64, input: Value, done: impl Fn(Reply) + 'static) {
    let generation = Rc::new(Cell::new(0u64));
    let token = generation.clone();
    owner.connect_unmap(move |_| token.set(token.get().wrapping_add(1)));
    let done = Rc::new(done);
    let launch = move |w: &gtk::Widget| {
        let token = generation.clone();
        let current = token.get();
        let weak = w.downgrade();
        let input = input.clone();
        let done = done.clone();
        glib::spawn_future_local(async move {
            let active = || current == token.get() && weak.upgrade().is_some_and(|w| w.is_mapped());
            while active() {
                if !crate::idle::sleeping() {
                    let reply = execute(input.clone()).await;
                    if !active() {
                        break;
                    }
                    done(reply);
                }
                glib::timeout_future(Duration::from_millis(ms.max(20))).await;
            }
        });
    };
    let widget = owner.as_ref();
    if widget.is_mapped() {
        launch(widget)
    }
    widget.connect_map(launch);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preview_rejects_mutations_and_private_reads_before_dispatch() {
        for op in [
            "observe",
            "drive",
            "stop",
            "local",
            "disarm",
            "remote",
            "qa",
            "calibrate",
            "captureCalibration",
            "inspectCalibration",
            "homeCalibration",
            "homeFull",
            "untorque",
            "maintenancePulse",
            "hotspotSecret",
            "password",
            "pair",
            "audioVolume",
            "join",
            "robotDisplay",
            "clearLogs",
            "install_update",
            "repair_robot_runtime",
            "reinstall_kiosk",
            "check_for_update",
            "unknown",
        ] {
            assert!(dispatch(Mode::Preview, serde_json::json!({"op":op}))
                .unwrap_err()
                .starts_with("Read-only"));
        }
        assert!(dispatch(Mode::Offline, serde_json::json!({"op":"status"})).is_err());
    }
}
