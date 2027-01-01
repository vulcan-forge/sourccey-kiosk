use crate::{
    bridge, connect, glyph, idle, robot, settings,
    ui::{get, visible},
};
use gtk::{prelude::*, Align, Box as Panel, Button, Label, Orientation, Widget};
use std::cell::{Cell, OnceCell, RefCell};
thread_local! {
    static ROOT:OnceCell<gtk::Overlay>=const{OnceCell::new()};
    static ROUTE:RefCell<String>=RefCell::new("home".into());
    static PAGE:RefCell<Option<Panel>>=const{RefCell::new(None)};
    static DIALOGS:RefCell<Vec<Widget>>=const{RefCell::new(Vec::new())};
    static UPDATING:Cell<bool>=const{Cell::new(false)};
}
pub fn route() -> String {
    ROUTE.with_borrow(Clone::clone)
}
pub fn blocked() -> bool {
    DIALOGS.with_borrow(|d| !d.is_empty())
}
pub fn updating() -> bool {
    UPDATING.with(Cell::get)
}
pub fn root() -> gtk::Overlay {
    ROOT.with(|r| r.get().unwrap().clone())
}
fn top() -> Widget {
    DIALOGS
        .with_borrow(|d| d.last().cloned())
        .unwrap_or_else(|| get("root").unwrap().widget())
}
fn push(w: &Widget) {
    robot::interrupt();
    crate::keyboard::hide();
    top().set_sensitive(false);
    if blocked() {
        top().set_opacity(0.)
    }
    visible(get("shade").unwrap(), true);
    DIALOGS.with_borrow_mut(|stack| stack.push(w.clone()));
    root().add_overlay(w);
    w.set_visible(true);
}
fn pop() {
    let Some(old) = DIALOGS.with_borrow_mut(Vec::pop) else {
        return;
    };
    crate::keyboard::hide();
    old.set_visible(false);
    root().remove_overlay(&old);
    visible(get("shade").unwrap(), blocked());
    top().set_opacity(1.);
    top().set_sensitive(true);
    crate::refresh();
}

pub fn modal(title: &str, width: i32, content: Widget) {
    let dialog = Panel::new(Orientation::Vertical, 0);
    dialog.add_css_class("status-dialog");
    dialog.set_overflow(gtk::Overflow::Hidden);
    let inspector = title.starts_with("Sourccey · v");
    dialog.set_halign(if inspector { Align::End } else { Align::Center });
    dialog.set_valign(if inspector {
        Align::Fill
    } else {
        Align::Center
    });
    dialog.set_width_request(width.min(if crate::compact() { 760 } else { 984 }));
    let row = Panel::new(Orientation::Horizontal, 16);
    row.add_css_class("status-header");
    let title = Label::builder()
        .label(title)
        .xalign(0.)
        .hexpand(true)
        .ellipsize(gtk::pango::EllipsizeMode::End)
        .build();
    title.add_css_class("status-title");
    row.append(&title);
    let close = Button::builder()
        .child(&glyph("close", 20, "#f3ecdf"))
        .width_request(44)
        .height_request(44)
        .build();
    close.add_css_class("status-close");
    close.connect_clicked(|_| pop());
    row.append(&close);
    dialog.append(&row);
    let box_ = Panel::new(Orientation::Vertical, 0);
    box_.add_css_class("dialog-content");
    box_.append(&content);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&box_)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .propagate_natural_height(true)
        .max_content_height(if crate::compact() { 360 } else { 470 })
        .build();
    dialog.append(&scroll);
    push(dialog.upcast_ref());
}
pub fn resize_dialog(keyboard: bool) {
    if let Some(scroll) = top()
        .last_child()
        .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
    {
        let height = if crate::compact() { 360 } else { 470 };
        scroll.set_max_content_height(if keyboard {
            height - crate::keyboard::height()
        } else {
            height
        });
    }
}
fn settings_nav(route: &str) -> gtk::ScrolledWindow {
    let bar = Panel::new(Orientation::Vertical, 3);
    bar.add_css_class("categories");
    if crate::compact() {
        bar.add_css_class("compact")
    };
    let back = Button::with_label("←   Back to Home");
    back.set_halign(Align::Start);
    back.connect_clicked(|_| navigate("home"));
    back.add_css_class("back");
    bar.append(&back);
    let title = Panel::new(Orientation::Horizontal, 10);
    title.append(&glyph("settings", 24, "#fdba74"));
    title.append(&Label::new(Some("Settings")));
    title.add_css_class("cat-title");
    bar.append(&title);
    let sub = Label::new(Some("Make Sourccey yours"));
    sub.set_visible(false);
    sub.add_css_class("cat-caption");
    sub.set_xalign(0.);
    bar.append(&sub);
    for (key, title, subtitle, icon, color) in [
        (
            "settings",
            "General",
            "Account & pairing",
            "robot",
            "#a5b4fc",
        ),
        (
            "power",
            "Battery Data",
            "Touch to wake",
            "battery",
            "#5ee0ae",
        ),
        (
            "network",
            "Network",
            "Wi-Fi & connections",
            "network",
            "#93c5fd",
        ),
        (
            "audio",
            "Audio",
            "Microphone & speakers",
            "speaker",
            "#fda4af",
        ),
        (
            "calibrate",
            "Calibration",
            "Arms & lift",
            "robot",
            "#5ee0ae",
        ),
        ("qa", "QA", "Robot motion tests", "check", "#fcd34d"),
        ("system", "System", "Updates & advanced", "chip", "#94a3b8"),
    ] {
        let link = Button::new();
        let row = Panel::new(Orientation::Horizontal, 10);
        let img = glyph(icon, 18, color);
        img.set_valign(Align::Center);
        img.add_css_class("cat-icon");
        img.add_css_class(key);
        row.append(&img);
        let text = Panel::new(Orientation::Vertical, 2);
        text.set_hexpand(true);
        text.set_valign(Align::Center);
        for (s, class) in [(title, "cat-label"), (subtitle, "cat-small")] {
            let l = Label::new(Some(s));
            l.set_xalign(0.);
            l.add_css_class(class);
            text.append(&l);
        }
        row.append(&text);
        row.append(&glyph("arrow", 14, "#748093"));
        link.set_child(Some(&row));
        if key == route
            || key == "system"
                && matches!(
                    route,
                    "developer" | "developer-maintenance" | "logs" | "setup"
                )
            || key == "qa" && route.starts_with("qa-")
        {
            link.add_css_class("selected");
        }
        link.connect_clicked(move |_| navigate(key));
        bar.append(&link);
    }
    let note = Label::new(Some("●   Local robot settings"));
    note.set_visible(false);
    note.set_valign(Align::End);
    note.set_vexpand(true);
    note.add_css_class("cat-note");
    bar.append(&note);
    gtk::ScrolledWindow::builder()
        .child(&bar)
        .hexpand(false)
        .width_request(if crate::compact() { 195 } else { 240 })
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build()
}

pub fn navigate(name: &str) {
    if idle::sleeping() {
        return;
    }
    match name {
        "close" => return pop(),
        "pair" => return modal("Pair robot", 620, connect::page("pair")),
        "network-dialog" => return modal("Network Settings", 640, connect::page(name)),
        "battery" | "device" => {
            // Build each passive dialog once. A new dialog has placeholders
            // until refresh supplies its first reading.
            let panel = get(name).unwrap_or_else(|| {
                let panel = crate::panels::build(name);
                crate::ui::align(panel, 3, 3);
                crate::ui::register(panel, name);
                visible(panel, false);
                panel
            });
            push(&panel.widget());
            crate::refresh();
            return;
        }
        "home"
        | "robot"
        | "calibrate"
        | "settings"
        | "qa"
        | "qa-cameras"
        | "qa-lidar"
        | "audio"
        | "system"
        | "power"
        | "network"
        | "developer"
        | "developer-maintenance"
        | "logs"
        | "setup"
        | "chat" => {}
        _ => {
            eprintln!("Unknown kiosk page");
            return;
        }
    }
    robot::interrupt();
    crate::keyboard::hide();
    while blocked() {
        pop()
    }
    let body = get("body").unwrap().as_type::<Panel>();
    if let Some(old) = PAGE.with_borrow_mut(Option::take) {
        body.remove(&old)
    }
    ROUTE.with_borrow_mut(|s| name.clone_into(s));
    visible(get("home-viewport").unwrap(), name == "home");
    let categories = !matches!(name, "home" | "robot" | "chat" | "calibrate");
    visible(get("main-nav").unwrap(), !categories);
    for key in ["home", "robot", "settings"] {
        let w = get(&format!("nav-{key}")).unwrap().widget();
        let selected = key == name || key == "robot" && name == "calibrate";
        if w.has_css_class("home-current") == selected {
            continue;
        }
        if selected {
            w.add_css_class("home-current")
        } else {
            w.remove_css_class("home-current")
        }
        if let Some(row) = w.first_child().and_then(|c| c.downcast::<Panel>().ok()) {
            if let Some(old) = row.first_child() {
                row.remove(&old)
            }
            row.prepend(&glyph(
                key,
                20,
                if selected { "#fdba74" } else { "#a6afbd" },
            ));
        }
    }
    if name == "home" {
        crate::refresh();
        return;
    }
    let area = Panel::new(Orientation::Horizontal, 0);
    area.set_hexpand(true);
    if categories {
        area.append(&settings_nav(name))
    }
    let child = match name {
        "robot" | "calibrate" | "qa" | "qa-cameras" | "qa-lidar" => robot::page(name),
        "network" => connect::page(name),
        "chat" => crate::chat::page(),
        _ => settings::page(name),
    };
    let panel = Panel::new(Orientation::Vertical, 0);
    panel.add_css_class("workspace");
    if categories {
        panel.add_css_class("settings-area");
    }
    panel.append(&child);
    let view = gtk::ScrolledWindow::builder()
        .child(&panel)
        .hexpand(true)
        .vexpand(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    area.append(&view);
    body.append(&area);
    PAGE.with_borrow_mut(|p| *p = Some(area));
}

pub fn install(overlay: &gtk::Overlay) {
    ROOT.with(|r| r.set(overlay.clone()).unwrap());
    let badge = Button::builder()
        .halign(Align::End)
        .valign(Align::End)
        .build();
    badge.add_css_class("update-badge");
    badge.set_visible(false);
    badge.connect_clicked(|_| navigate("setup"));
    overlay.add_overlay(&badge);
    if crate::ui_session::development() {
        let dev = Label::new(Some("Dev preview"));
        dev.add_css_class("update-badge");
        dev.set_halign(Align::Start);
        dev.set_valign(Align::End);
        overlay.add_overlay(&dev);
    }
    bridge::poll(
        overlay,
        2000,
        serde_json::json!({"op":"get_update_status"}),
        move |result| {
            settings::on_update_status(&result);
            let data = result.unwrap_or_default();
            let state = data["state"].as_str().unwrap_or_default();
            let active = settings::busy(state);
            UPDATING.with(|b| b.set(active));
            badge.set_visible(active && route() != "setup" && !blocked());
            if active {
                badge.set_label(&format!(
                    "{}   ·   View update progress →",
                    settings::stage_label(state)
                ))
            }
            let notice = if data["hardware_warning"]
                .as_str()
                .is_some_and(|t| !t.is_empty())
            {
                "Check hardware"
            } else if settings::stable_update(&data) {
                "Update ready"
            } else {
                ""
            };
            let link = get("home-update").unwrap().as_type::<Button>();
            link.set_visible(
                data["configured"] == true && data["development"] != true && !notice.is_empty(),
            );
            link.set_label(notice);
        },
    );
    let shade = crate::ui::col(0, "shade");
    crate::ui::expand(shade, true, true);
    crate::ui::register(shade, "shade");
    visible(shade, false);
    let gesture = gtk::GestureClick::new();
    gesture.connect_released(|_, _, _, _| navigate("close"));
    shade.widget().add_controller(gesture);
    overlay.add_overlay(&shade.widget());
}
