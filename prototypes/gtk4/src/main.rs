//! A standalone read-only touchscreen prototype. No UI lease, device commands,
//! Tauri lifecycle, updater or service management.
use gtk::{gdk, glib, prelude::*};
use std::{cell::RefCell, sync::mpsc, time::Duration};
mod home;
mod panels;
mod readings;
mod ui;
include!(concat!(env!("OUT_DIR"), "/shared.rs"));
use ui::{get, register, visible};

thread_local! {
    static REQUEST: RefCell<Option<mpsc::Sender<bool>>> = const {RefCell::new(None)};
}
const PANELS: [&str; 3] = ["device", "battery", "network"];
fn action(name: &str) {
    if name == "hardware" {
        let grid = get("hardware-grid").unwrap();
        let open = !grid.widget().get_visible();
        visible(grid, open);
        ui::set_text(get("hardware-caret").unwrap(), if open { "▾" } else { "▸" });
        return;
    }
    if name != "refresh" {
        let open = PANELS.contains(&name);
        for id in PANELS {
            visible(get(id).unwrap(), id == name);
        }
        visible(get("shade").unwrap(), open);
        // Prevent clicks or tab navigation from reaching the covered dashboard.
        get("root").unwrap().widget().set_sensitive(!open);
        if open {
            get(name)
                .unwrap()
                .widget()
                .child_focus(gtk::DirectionType::TabForward);
        }
    }
    let fast = get("device").unwrap().widget().get_visible();
    REQUEST.with_borrow(|tx| {
        if let Some(tx) = tx {
            let _ = tx.send(fast);
        }
    });
}

fn panel_root() -> gtk::Overlay {
    let root = home::build();
    register(root, "root");
    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&root.widget()));
    let shade = ui::col(0, "shade");
    ui::expand(shade, true, true);
    register(shade, "shade");
    visible(shade, false);
    overlay.add_overlay(&shade.widget());
    for key in PANELS {
        let w = panels::build(key);
        ui::align(w, 3, 3);
        register(w, key);
        visible(w, false);
        overlay.add_overlay(&w.widget());
    }
    if let Some(w) = get("device-cores") {
        visible(w, false)
    }
    overlay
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

fn main() {
    let args: Vec<String> = std::env::args().collect();
    let has = |flag: &str| args.iter().any(|s| s == flag);
    let compact = has("--compact");
    gtk::init().expect("requires a GTK4 display");
    let css = gtk::CssProvider::new();
    css.connect_parsing_error(|_, _, err| eprintln!("CSS: {err}"));
    css.load_from_string(&[include_str!("base.css"), home::CSS, panels::CSS].join("\n"));
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().unwrap(),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
    let app = glib::MainLoop::new(None, false);
    let win = gtk::Window::new();
    win.set_title(Some("Sourccey · GTK4 preview"));
    win.set_decorated(false);
    win.set_resizable(false);
    win.set_default_size(
        if compact { 800 } else { 1024 },
        if compact { 480 } else { 600 },
    );
    let body = panel_root();
    win.set_child(Some(&body));
    let quit = app.clone();
    win.connect_close_request(move |_| {
        quit.quit();
        glib::Propagation::Proceed
    });
    let keys = gtk::EventControllerKey::new();
    let quit = app.clone();
    keys.connect_key_pressed(move |_, key, _, _| {
        if key != gdk::Key::Escape {
            return glib::Propagation::Proceed;
        }
        if get("shade").unwrap().widget().get_visible() {
            action("close")
        } else {
            quit.quit()
        }
        glib::Propagation::Stop
    });
    win.add_controller(keys);
    win.present();
    if !has("--offline") {
        sample()
    }
    if has("--bench") || has("--render") {
        exercise(app.clone(), has("--render"))
    }
    app.run();
}

// Only exercise our own widgets. Render exports use GTK's widget paintable,
// never the desktop's framebuffer or any other application's window.
fn exercise(app: glib::MainLoop, render: bool) {
    println!("ready");
    // Bench commands arrive over a pipe. No repeating benchmark timer at idle.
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
                            assert!(get(&cmd).unwrap().widget().get_visible())
                        }
                    }
                    "close" => action("close"),
                    "scroll" => {
                        let adjustment = get("device-scroll")
                            .unwrap()
                            .as_type::<gtk::ScrolledWindow>()
                            .vadjustment();
                        adjustment.set_value(if adjustment.value() > 0. {
                            0.
                        } else {
                            adjustment.upper()
                        });
                    }
                    "render" if render => {
                        let body = get("root").unwrap().widget().parent().unwrap();
                        let p = gtk::WidgetPaintable::new(Some(&body));
                        let snap = gtk::Snapshot::new();
                        p.snapshot(&snap, body.width() as f64, body.height() as f64);
                        let node = snap.to_node().expect("empty render");
                        let renderer = body.native().unwrap().renderer().unwrap();
                        let tex = renderer.render_texture(&node, None);
                        let page = PANELS
                            .into_iter()
                            .find(|id| get(id).unwrap().widget().get_visible())
                            .unwrap_or("home");
                        tex.save_to_png(format!("{page}.png")).unwrap();
                    }
                    _ => panic!("invalid test action"),
                }
                println!("done {cmd}");
            });
        }
        app.quit();
    });
}
