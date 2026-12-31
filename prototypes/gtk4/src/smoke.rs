//! Integration test for a private Xvfb session. No call leaves this process.
use super::*;
use serde_json::{json, Value};
static ACTIVE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static COMMANDS: std::sync::Mutex<Vec<Value>> = std::sync::Mutex::new(Vec::new());
pub fn reply(input: &Value) -> Result<Value, String> {
    Ok(match input["op"].as_str().unwrap_or_default() {
        "status" => {
            let active = ACTIVE.load(std::sync::atomic::Ordering::SeqCst);
            json!({"protocol":1,"mode":if active{"remote"}else{"observe"},"epoch":"test-only","runtime":{"implementation":"native"},
                "sample":{"pid":1,"control":{"actions_enabled":active},"cameras":{"front_left":true},"capabilities":{"base_ready":true,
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
        "audioStatus" => json!({"playback_enabled":false,"microphone_enabled":false}),
        "network" => {
            json!({"devices":[["wlan0","wifi","disconnected",""]],"wifiEnabled":true,"saved":[],"wifi":[["Test only",72,"WPA2",""]],"hotspot":{"configured":false}})
        }
        "pairStatus" => json!({"status":"claimed","portal":"test.invalid"}),
        "system" => json!({"ip":"192.0.2.1","passwordChanged":true}),
        "get_update_status" => json!({"state":"idle","configured":false}),
        "calibration" => json!({"left":{"saved":true},"right":{"saved":true}}),
        "logs" => json!({}),
        "environmentStatus" => json!({}),
        "robotDisplay" if input["name"] == "poll" => json!({"agent":true}),
        _ => return Err("Test service rejected operation".into()),
    })
}
fn settle() {
    let context = glib::MainContext::default();
    for _ in 0..12 {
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
    win.present();
    settle();
    let root = frame.upcast_ref::<gtk::Widget>();
    tap(root, "Pair robot");
    assert!(shell::blocked());
    navigate("close");
    tap(root, "Robot");
    assert_eq!(shell::route(), "robot");
    tap(root, "Start Robot");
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
    tap(root, "Calibrate");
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
    tap(root, "QA");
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
    for _ in 0..30 {
        if loaded().is_some() {
            break;
        }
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
