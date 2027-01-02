//! Integration test for a private Xvfb session. No call leaves this process.
use super::*;
use serde_json::{json, Value};
use std::time::Duration;

#[test]
fn readings_wake_the_ui_with_one_pending_snapshot() {
    let context = glib::MainContext::new();
    let seen = std::rc::Rc::new(RefCell::new(Vec::new()));
    let output = seen.clone();
    let tx = snapshots(&context, move |v| output.borrow_mut().push(v));
    context.iteration(false);
    assert!(!context.pending());
    tx.try_send(1).unwrap();
    assert!(tx.try_send(2).unwrap_err().is_full());
    assert!(context.iteration(false));
    assert_eq!(*seen.borrow(), [1]);
    std::thread::spawn(move || tx.send_blocking(2).unwrap())
        .join()
        .unwrap();
    assert!(context.iteration(false));
    assert_eq!(*seen.borrow(), [1, 2]);
    assert!(!context.pending());
}

#[test]
fn shutdown_on_unix_signals() {
    // Signal only an isolated copy of this test. No GTK display or robot
    // session is opened, and no other test inherits the signal handlers.
    const CHILD: &str = "SOURCCEY_GTK_SIGNAL_TEST";
    if let Ok(name) = std::env::var(CHILD) {
        let app = glib::MainLoop::new(None, false);
        shutdown_signals(&app);
        let timeout = app.clone();
        let expired = std::rc::Rc::new(std::cell::Cell::new(false));
        let failed = expired.clone();
        glib::timeout_add_local_once(Duration::from_secs(3), move || {
            failed.set(true);
            timeout.quit();
        });
        glib::idle_add_local_once(move || {
            let sig = if name == "INT" {
                libc::SIGINT
            } else {
                libc::SIGTERM
            };
            // SAFETY: raise targets only this child with its handler installed.
            unsafe { libc::raise(sig) };
        });
        app.run();
        assert!(!expired.get());
        return;
    }
    for name in ["INT", "TERM"] {
        let result = std::process::Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "smoke::shutdown_on_unix_signals"])
            .env(CHILD, name)
            .status()
            .unwrap();
        assert!(result.success(), "{name}: {result}");
    }
}

static LOCKED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static COMMANDS: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
static QA_FAILED: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static CALIBRATING: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
pub fn reply(input: &Value) -> Result<Value, String> {
    Ok(match input["op"].as_str().unwrap_or_default() {
        "status" => {
            let active = ACTIVE.load(std::sync::atomic::Ordering::SeqCst);
            let blocker = LOCKED
                .load(std::sync::atomic::Ordering::SeqCst)
                .then_some("Motion disabled");
            let job = CALIBRATING.load(std::sync::atomic::Ordering::SeqCst);
            let maintenance = if QA_FAILED.load(std::sync::atomic::Ordering::SeqCst) {
                json!({"job":"qa","result":"failed","error":"Audio <test> failed"})
            } else if job == 3 {
                json!({"job":"homeFull","result":"failed","error":"Fixture moved"})
            } else if job == 0 {
                json!({"job":"homeCalibration","result":"failed","error":"outside saved range"})
            } else {
                json!({"job":if job==1 {"homeCalibration"} else {"homeFull"},"result":"running","stage":"Calibrating…"})
            };
            json!({"protocol":1,"maintenance":maintenance,"mode":if active{"remote"}else{"observe"},"epoch":if job == 3 {"after-failure"} else {"test-only"},"runtime":{"implementation":"native"},
                "maintenance_available":true,"maintenance_handoff":true,"untorque_available":true,"lift_configured":true,"homing_calibration":true,"passive_calibration":true,"sample":{"pid":1,"control":{"actions_enabled":active,"studio_enabled":false,"start_blocker":blocker},"cameras":{"front_left":true},"capabilities":{"base_ready":true,
                    "connector":{"version":1,"boot":"test","device":"fixture","revision":"rev1","parts":["base"]}}}})
        }
        "remote" | "disarm" => {
            assert_eq!(input["confirmed"], true);
            assert_eq!(input["epoch"], "test-only");
            if input["op"] == "remote" {
                assert_eq!(input["studioParts"], json!([]));
                assert_eq!(input["studioBoot"], "test");
            }
            ACTIVE.store(input["op"] == "remote", std::sync::atomic::Ordering::SeqCst);
            json!({"session":"test-session"})
        }
        "drive" => {
            if input["session"] != "test-session" {
                return Err("Wrong session".into());
            }
            COMMANDS.lock().unwrap().push(input.clone());
            json!({})
        }
        "homeCalibration" | "homeFull" => {
            assert_eq!(input["writeHome"], true);
            let full = input["op"] == "homeFull";
            if full {
                assert_eq!(input["motionReady"], true);
            }
            CALIBRATING.store(
                if full { 2 } else { 1 },
                std::sync::atomic::Ordering::SeqCst,
            );
            json!({"session":"fixture-only"})
        }
        "maintenancePulse" => json!({}),
        "stop" => {
            CALIBRATING.store(0, std::sync::atomic::Ordering::SeqCst);
            json!({})
        }
        "audioStatus" => json!({"playback_enabled":false,"microphone_enabled":false}),
        "network" => {
            json!({"devices":[["wlan0","wifi","disconnected",""]],"wifiEnabled":true,"saved":[],"wifi":[["Test only",72,"WPA2",""]],"hotspot":{"configured":false}})
        }
        "pairStatus" => json!({"status":"claimed","portal":"test.invalid"}),
        "system" => json!({"ip":"192.0.2.1","passwordChanged":true}),
        "get_update_status" => json!({"state":"idle","configured":false}),
        "calibration" => json!({"left":{"saved":true},"right":{"saved":true}}),
        "logs" if input["maintenanceFirst"] == true => json!("Maintenance qa audio failed"),
        "logs" => json!({}),
        "environmentStatus" => json!({}),
        "robotDisplay" if input["name"] == "poll" => json!({"agent":true}),
        _ => return Err("Test service rejected operation".into()),
    })
}
fn settle() {
    let context = glib::MainContext::default();
    // Drain events across two display frames. Poll asynchronous state separately.
    for _ in 0..5 {
        while context.pending() {
            context.iteration(false);
        }
        std::thread::sleep(Duration::from_millis(8));
    }
}
fn find(root: &gtk::Widget, f: &impl Fn(&gtk::Widget) -> bool) -> Option<gtk::Widget> {
    if !root.is_mapped() {
        return None;
    }
    if f(root) {
        return Some(root.clone());
    }
    let mut w = root.first_child();
    while let Some(c) = w {
        if let Some(found) = find(&c, f) {
            return Some(found);
        }
        w = c.next_sibling()
    }
    None
}
fn tap(root: &gtk::Widget, s: &str) {
    let w = find(root, &|w| {
        w.is_sensitive()
            && w.ancestor(gtk::Button::static_type()).is_some()
            && w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().as_str() == s)
    })
    .unwrap_or_else(|| panic!("Missing {s}"));
    let b = w
        .ancestor(gtk::Button::static_type())
        .unwrap()
        .downcast::<gtk::Button>()
        .unwrap();
    b.emit_clicked();
    settle();
}
fn entry(root: &gtk::Widget) -> gtk::Entry {
    find(root, &|w| w.is::<gtk::Entry>())
        .unwrap()
        .downcast()
        .unwrap()
}
#[test]
#[ignore = "Requires a private GTK display (xvfb-run)"]
fn touchscreen() {
    gtk::init().unwrap();
    bridge::init(bridge::Mode::Fixture);
    assert!(!bridge::enabled());
    let app = glib::MainLoop::new(None, false);
    let (win, frame) = window(&app, false);
    let icon = |color| {
        ui::glyph("robot", 20, color)
            .downcast::<gtk::Image>()
            .unwrap()
            .paintable()
            .unwrap()
    };
    assert_eq!(icon("#fdba74"), icon("#fdba74"));
    assert_ne!(icon("#fdba74"), icon("#a6afbd"));
    win.present();
    settle();
    let root = frame.upcast_ref::<gtk::Widget>();
    assert!(get("device").is_none() && get("battery").is_none());
    action("device");
    let first = get("device").unwrap().widget();
    navigate("close");
    action("device");
    assert_eq!(get("device").unwrap().widget(), first);
    navigate("close");
    tap(root, "Pair robot");
    assert!(shell::blocked());
    navigate("close");
    tap(root, "Robot");
    assert_eq!(shell::route(), "robot");
    let shown = |name: &str| {
        find(root, &|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().as_str() == name)
        })
    };
    let diagnostics = || {
        find(root, &|w| {
            w.downcast_ref::<gtk::Label>()
                .is_some_and(|l| l.text().contains("Motion disabled"))
        })
    };
    assert!(diagnostics().is_none());
    tap(root, "Logs");
    assert!(diagnostics().is_some());
    tap(root, "Logs");
    assert!(shown("Studio access").is_none());
    assert!(!shown("Control Robot").unwrap().is_sensitive());
    assert!(shown("↑ Forward").is_none());
    assert!(!robot::key(gdk::Key::w, true));
    LOCKED.store(false, std::sync::atomic::Ordering::SeqCst);
    for _ in 0..40 {
        settle();
        if shown("Control Robot").is_some_and(|l| l.is_sensitive()) {
            break;
        }
    }
    assert!(shown("↑ Forward").is_none());
    tap(root, "Control Robot");
    assert!(COMMANDS.lock().unwrap().is_empty());
    assert!(shown("↑ Forward").unwrap().is_sensitive());
    assert!(ACTIVE.load(std::sync::atomic::Ordering::SeqCst));
    assert!(robot::key(gdk::Key::w, true));
    settle();
    assert!(robot::is_held());
    action("device");
    settle();
    assert!(!robot::is_held());
    navigate("close");
    robot::key(gdk::Key::w, false);
    settle();
    {
        let commands = COMMANDS.lock().unwrap();
        assert_eq!(commands.first().unwrap()["key"], "w");
        assert_eq!(commands.last().unwrap()["key"], "");
        assert_eq!(
            commands.last().unwrap()["press"],
            commands.first().unwrap()["press"]
        );
    }
    tap(root, "Stop Robot");
    assert!(!ACTIVE.load(std::sync::atomic::Ordering::SeqCst));
    assert!(shown("↑ Forward").is_none());
    tap(root, "Calibrate");
    assert_eq!(shell::route(), "calibrate");
    tap(root, "Advanced");
    assert!(shown("Advanced calibration").is_some());
    assert!(!ACTIVE.load(std::sync::atomic::Ordering::SeqCst));
    tap(root, "Cancel");
    assert!(shown("outside saved range").is_none());
    tap(root, "Calibrate");
    assert_eq!(CALIBRATING.load(std::sync::atomic::Ordering::SeqCst), 1);
    assert!(shown("Calibrating…").is_some());
    assert!(find(root, &|w| w.is::<gtk::Spinner>()).is_some());
    tap(root, "Stop now");
    assert_eq!(CALIBRATING.load(std::sync::atomic::Ordering::SeqCst), 0);
    for _ in 0..12 {
        settle();
    }
    tap(root, "Advanced");
    let consent = find(root, &|w| w.is_sensitive() && w.is::<gtk::CheckButton>())
        .unwrap()
        .downcast::<gtk::CheckButton>()
        .unwrap();
    consent.set_active(true);
    for _ in 0..4 {
        settle();
    }
    tap(root, "Calibrate");
    assert_eq!(CALIBRATING.load(std::sync::atomic::Ordering::SeqCst), 2);
    assert!(shown("View robot logs").is_none());
    CALIBRATING.store(3, std::sync::atomic::Ordering::SeqCst);
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while shown("View robot logs").is_none() && std::time::Instant::now() < deadline {
        settle();
    }
    tap(root, "View robot logs");
    assert_eq!(shell::route(), "logs");
    assert!(shown("All Logs").is_some());
    CALIBRATING.store(0, std::sync::atomic::Ordering::SeqCst);
    // Logs already has the Settings sidebar.
    tap(root, "Calibration");
    assert_eq!(shell::route(), "calibrate");
    tap(root, "Settings");
    tap(root, "Set New Password");
    let current = entry(root);
    assert!(keyboard::active());
    tap(root, "Shift");
    tap(root, "W");
    assert_eq!(current.text(), "W");
    tap(root, "⌫");
    assert_eq!(current.text(), "");
    tap(root, "Done");
    tap(root, "Cancel");
    tap(root, "Network");
    assert!(shell::blocked());
    navigate("close");
    tap(&get("body").unwrap().widget(), "Network");
    assert_eq!(shell::route(), "network");
    tap(root, "Ethernet");
    assert!(shell::blocked());
    navigate("close");
    tap(root, "Audio");
    QA_FAILED.store(true, std::sync::atomic::Ordering::SeqCst);
    tap(root, "QA");
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while shown("View robot logs").is_none() && std::time::Instant::now() < deadline {
        settle();
    }
    assert!(shown("Robot QA: Audio <test> failed").is_some());
    tap(root, "View robot logs");
    assert_eq!(shell::route(), "logs");
    assert!(shown("All Logs").is_some());
    let log_loaded = || {
        find(root, &|w| {
            w.downcast_ref::<gtk::TextView>().is_some_and(|view| {
                let b = view.buffer();
                b.text(&b.start_iter(), &b.end_iter(), false)
                    .contains("Maintenance qa audio failed")
            })
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(2);
    while log_loaded().is_none() && std::time::Instant::now() < deadline {
        settle();
    }
    assert!(log_loaded().is_some());
    QA_FAILED.store(false, std::sync::atomic::Ordering::SeqCst);
    tap(root, "System");
    tap(root, "Kiosk Updates");
    assert_eq!(shell::route(), "setup");
    // The shell's next two-second poll must also populate the update page.
    let loaded = || {
        find(root, &|w| {
            w.downcast_ref::<gtk::Label>().is_some_and(|l| {
                l.text()
                    .starts_with("Check for a signed touchscreen update")
            })
        })
    };
    let deadline = std::time::Instant::now() + Duration::from_secs(3);
    while loaded().is_none() && std::time::Instant::now() < deadline {
        settle();
    }
    assert!(
        loaded().is_some(),
        "Update page did not receive shell status"
    );
    for name in [
        "logs",
        "developer",
        "developer-maintenance",
        "qa-cameras",
        "qa-lidar",
        "power",
        "home",
        "chat",
    ] {
        navigate(name);
        settle();
        assert_eq!(shell::route(), name);
    }
    tap(root, "Discover robots   →");
    tap(root, "Connect");
    entry(root).set_text("Open controls");
    tap(root, "Open");
    assert!(shell::blocked());
    assert_eq!(shell::route(), "chat");
    tap(root, "Open full controls");
    assert_eq!(shell::route(), "robot");
    assert!(!robot::is_held());
    navigate("home");
    crate::readings::check_hardware_widgets();
    for name in ["device", "battery", "network-dialog", "hw-microphone"] {
        action(name);
        settle();
        assert!(shell::blocked());
        navigate("close");
    }
    idle::sleep();
    navigate("robot");
    assert!(idle::sleeping());
    assert_eq!(shell::route(), "home");
    idle::wake();
    assert!(!idle::sleeping());
    win.close();
    settle();
}
