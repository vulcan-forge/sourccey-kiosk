//! The default UI observes the existing host. Only --kiosk may own controls.
use gtk::{gdk, glib, prelude::*};
use std::{cell::RefCell, sync::mpsc, time::Duration};
mod bridge;
mod chat;
mod connect;
mod home;
mod idle;
mod keyboard;
mod panels;
mod readings;
mod robot;
mod settings;
mod shell;
mod telemetry;
mod ui;
include!(concat!(env!("OUT_DIR"), "/shared.rs"));
use shell::{modal, navigate};
use ui::{get, glyph, register, visible};

thread_local! {
    static REQUEST: RefCell<Option<mpsc::Sender<bool>>> = const {RefCell::new(None)};
}
fn compact() -> bool {
    std::env::args().any(|s| s == "--compact")
}
fn action(name: &str) {
    match name {
        "gauge" => {
            let w = get("diagnostics").unwrap();
            visible(w, !w.widget().get_visible())
        }
        "hardware" => {
            let grid = get("hardware-grid").unwrap();
            let open = !grid.widget().get_visible();
            visible(grid, open);
            ui::set_text(get("hardware-caret").unwrap(), if open { "▾" } else { "▸" });
        }
        "refresh" => refresh(),
        "network" => navigate("network-dialog"),
        hw if hw.starts_with("hw-") => readings::details(&hw[3..]),
        _ => navigate(name),
    }
}
fn refresh() {
    let fast = get("device").unwrap().widget().get_visible();
    REQUEST.with_borrow(|tx| {
        if let Some(tx) = tx {
            let _ = tx.send(fast);
        }
    });
}
fn sample() {
    let (request, worker) = mpsc::channel();
    REQUEST.with_borrow_mut(|r| *r = Some(request));
    let (tx, rx) = mpsc::sync_channel(1);
    std::thread::spawn(move || readings::watch(worker, tx));
    glib::timeout_add_local(Duration::from_millis(125), move || {
        if let Ok(snapshot) = rx.try_recv() {
            readings::apply(snapshot)
        }
        glib::ControlFlow::Continue
    });
}
fn controls(win: &gtk::Window, app: &glib::MainLoop) {
    let quit = app.clone();
    win.connect_close_request(move |_| {
        robot::shutdown();
        quit.quit();
        glib::Propagation::Proceed
    });
    win.connect_is_active_notify(|w| {
        if !w.is_active() {
            robot::interrupt()
        }
    });
    let keys = gtk::EventControllerKey::new();
    keys.set_propagation_phase(gtk::PropagationPhase::Capture);
    let quit = app.clone();
    keys.connect_key_pressed(move |_, key, _, mods| {
        if idle::sleeping() {
            return glib::Propagation::Stop;
        }
        if key == gdk::Key::Escape {
            if shell::route() == "robot"
                && !shell::blocked()
                && !keyboard::active()
                && robot::key(key, true)
            {
                return glib::Propagation::Stop;
            }
            if keyboard::active() {
                keyboard::hide()
            } else if shell::blocked() {
                navigate("close")
            } else if !bridge::enabled() {
                quit.quit()
            } else {
                navigate("home")
            }
            return glib::Propagation::Stop;
        }
        if !keyboard::active() && !shell::blocked() {
            if mods.contains(gdk::ModifierType::CONTROL_MASK) && key == gdk::Key::m {
                navigate("chat");
                return glib::Propagation::Stop;
            }
            if shell::route() == "robot" && robot::key(key, true) {
                return glib::Propagation::Stop;
            }
        }
        glib::Propagation::Proceed
    });
    keys.connect_key_released(|_, key, _, _| {
        if shell::route() == "robot" {
            robot::key(key, false);
        }
    });
    win.add_controller(keys);
    if bridge::enabled() {
        use std::sync::atomic::{AtomicBool, Ordering};
        static EXIT: AtomicBool = AtomicBool::new(false);
        extern "C" fn stop(_: libc::c_int) {
            EXIT.store(true, Ordering::Relaxed)
        }
        for signal in [libc::SIGINT, libc::SIGTERM] {
            // SAFETY: the handler has static lifetime and only sets a lock-free
            // flag. All GTK calls and final stop requests stay on the main loop.
            unsafe {
                libc::signal(signal, stop as *const () as libc::sighandler_t);
            }
        }
        let quit = app.clone();
        glib::timeout_add_local(Duration::from_millis(100), move || {
            if EXIT.load(Ordering::Relaxed) {
                robot::shutdown();
                quit.quit();
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }
}

fn main() -> Result<(), String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let has = |flag: &str| args.iter().any(|s| s == flag);
    if args == ["--restore-screen"] {
        return power::DisplayPower::default().set(false).map(|_| ());
    }
    if has("--restore-screen") {
        return Err("Run --restore-screen separately.".into());
    }
    let controlling = has("--kiosk");
    let automated = has("--bench") || has("--render");
    let page = args
        .windows(2)
        .find(|w| w[0] == "--page")
        .map_or("home", |w| w[1].as_str());
    if controlling && (automated || has("--offline")) {
        return Err("Rendering and offline previews cannot control the kiosk.".into());
    }
    let _lease = if controlling {
        Some(ui_session::acquire()?.ok_or("Missing UI lease")?)
    } else {
        None
    };
    bridge::init(if controlling {
        bridge::Mode::Kiosk
    } else if has("--offline") {
        bridge::Mode::Offline
    } else {
        bridge::Mode::Preview
    });
    if !idle::restore() {
        return Err("Could not restore display brightness".into());
    }
    gtk::init().map_err(|_| "Requires a GTK4 display")?;
    let app = glib::MainLoop::new(None, false);
    let (win, frame) = window(&app, controlling);
    if page != "home" {
        navigate(page)
    }
    win.present();
    if !has("--offline") {
        sample()
    }
    if automated {
        exercise(app.clone(), has("--render"), frame)
    }
    app.run();
    robot::interrupt();
    if let Some(child) = win.child() {
        child.set_visible(false)
    }
    idle::restore();
    Ok(())
}

// Only export our GTK widgets. Never access the desktop framebuffer.
fn exercise(app: glib::MainLoop, render: bool, frame: gtk::Overlay) {
    thread_local! {static FRAME:std::cell::OnceCell<gtk::Overlay>=const{std::cell::OnceCell::new()};}
    FRAME.with(|c| c.set(frame).unwrap());
    println!("ready");
    std::thread::spawn(move || {
        for cmd in std::io::stdin().lines().map_while(Result::ok) {
            let app = app.clone();
            glib::idle_add_once(move || {
                match cmd.as_str() {
                    "quit" => {
                        app.quit();
                        return;
                    }
                    "device" | "battery" | "network" | "hardware" => {
                        let key = match cmd.as_str() {
                            "device" => "home-device",
                            "battery" => "home-battery-button",
                            "network" => "home-network-button",
                            _ => "home-hardware",
                        };
                        get(key).unwrap().as_type::<gtk::Button>().emit_clicked();
                        if cmd != "hardware" {
                            assert!(shell::blocked())
                        }
                    }
                    "close" => navigate("close"),
                    "scroll" => {
                        let adj = get("device-scroll")
                            .unwrap()
                            .as_type::<gtk::ScrolledWindow>()
                            .vadjustment();
                        adj.set_value(if adj.value() > 0. { 0. } else { adj.upper() });
                    }
                    s if s.starts_with("page ") => navigate(&s[5..]),
                    s if s.starts_with("hw-") => action(s),
                    s if render && s.starts_with("render") => {
                        let body = FRAME.with(|c| c.get().unwrap().clone());
                        let p = gtk::WidgetPaintable::new(Some(&body));
                        let snap = gtk::Snapshot::new();
                        p.snapshot(&snap, body.width() as f64, body.height() as f64);
                        let node = snap.to_node().expect("empty render");
                        let renderer = body.native().unwrap().renderer().unwrap();
                        let tex = renderer.render_texture(&node, None);
                        let file = if let Some(name) = s.strip_prefix("render ") {
                            name.to_string()
                        } else if let Some(id) = ["battery", "device"]
                            .into_iter()
                            .find(|id| get(id).unwrap().widget().get_visible())
                        {
                            id.into()
                        } else if shell::blocked() {
                            "network".into()
                        } else {
                            shell::route()
                        };
                        assert!(file.chars().all(|c| c.is_ascii_alphanumeric() || c == '-'));
                        tex.save_to_png(format!("{file}.png")).unwrap();
                    }
                    _ => panic!("invalid test action"),
                }
                println!("done {cmd}");
            });
        }
        app.quit();
    });
}

#[cfg(test)]
mod smoke;

fn window(app: &glib::MainLoop, controlling: bool) -> (gtk::Window, gtk::Overlay) {
    let css = gtk::CssProvider::new();
    css.connect_parsing_error(|_, section, err| {
        eprintln!("CSS {}: {err}", section.start_location().lines() + 1)
    });
    css.load_from_string(
        &[
            include_str!("base.css"),
            home::CSS,
            panels::CSS,
            include_str!("shell.css"),
            connect::CSS,
            settings::CSS,
            robot::CSS,
        ]
        .join("\n"),
    );
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let win = gtk::Window::new();
    win.set_title(Some(if controlling {
        "Sourccey"
    } else {
        "Sourccey · GTK4 preview"
    }));
    win.set_decorated(false);
    win.set_resizable(controlling);
    win.set_default_size(
        if compact() { 800 } else { 1024 },
        if compact() { 480 } else { 600 },
    );
    let frame = gtk::Overlay::new();
    let outer = gtk::Box::new(gtk::Orientation::Vertical, 0);
    frame.set_child(Some(&outer));
    let overlay = gtk::Overlay::new();
    overlay.set_vexpand(true);
    let root = home::build();
    register(root, "root");
    overlay.set_child(Some(&root.widget()));
    outer.append(&overlay);
    shell::install(&overlay);
    keyboard::install(&win, &outer);
    idle::install(&win, &frame);
    controls(&win, app);
    win.set_child(Some(&frame));
    if controlling {
        win.fullscreen();
        win.connect_map(|_| updates::report_loaded_page(env!("KIOSK_VERSION")));
    }
    (win, frame)
}
