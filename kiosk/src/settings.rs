//! Native Settings workspace. Screens own their models, while controls and
//! asynchronous completions hold weak references so closing a screen releases it.
use crate::{
    bridge::{call, poll},
    glyph, modal, navigate,
};
use gtk::{glib, prelude::*, Align, Orientation};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
};
mod audio;
mod developer;
mod updates;
pub use updates::{busy, on_update_status, stable_update, stage_label};
pub const CSS: &str = include_str!("settings.css");

fn column(gap: i32) -> gtk::Box {
    gtk::Box::new(Orientation::Vertical, gap)
}
fn row(gap: i32) -> gtk::Box {
    gtk::Box::new(Orientation::Horizontal, gap)
}
fn text(t: &str, c: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(t));
    l.set_xalign(0.);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(54);
    l.set_hexpand(true);
    for class in c.split_ascii_whitespace() {
        l.add_css_class(class)
    }
    l
}
fn set(label: &gtk::Label, value: &str) {
    if label.text().as_str() != value {
        label.set_text(value)
    }
    label.set_visible(!value.is_empty());
}
fn feedback() -> gtk::Label {
    let w = text("", "s-feedback");
    w.set_visible(false);
    w
}
fn card(title: &str, desc: &str) -> gtk::Box {
    let w = column(10);
    w.add_css_class("s-card");
    if !title.is_empty() {
        w.append(&text(title, "s-card-title"))
    }
    if !desc.is_empty() {
        w.append(&text(desc, "s-muted"))
    }
    w
}
fn button(title: &str, class: &str) -> gtk::Button {
    let b = gtk::Button::with_label(title);
    b.add_css_class("s-action");
    if !class.is_empty() {
        b.add_css_class(class)
    }
    b
}
fn jump(title: &str, route: &'static str) -> gtk::Button {
    let b = button(title, "");
    b.set_halign(Align::Start);
    b.connect_clicked(move |_| navigate(route));
    b
}
fn field(name: &str, secret: bool) -> gtk::Entry {
    let e = gtk::Entry::new();
    e.add_css_class("s-entry");
    e.set_placeholder_text(Some(name));
    e.set_hexpand(true);
    e.set_width_chars(6);
    e.set_visibility(!secret);
    crate::ui::accessible_label(&e, name);
    e
}
fn pair(name: &str, value: &impl IsA<gtk::Widget>) -> gtk::Box {
    let w = row(12);
    w.add_css_class("s-pair");
    w.append(&text(name, "s-muted"));
    value.as_ref().set_valign(Align::Center);
    w.append(value);
    w
}
fn readout(parent: &gtk::Box, name: &str) -> gtk::Label {
    let label = text("Unavailable", "s-readout");
    label.set_xalign(1.);
    label.set_selectable(true);
    parent.append(&pair(name, &label));
    label
}
fn badge(icon: &str, color: &str) -> gtk::Box {
    let w = row(0);
    w.add_css_class("s-icon");
    w.set_valign(Align::Center);
    w.append(&glyph(icon, 19, color));
    w
}
fn click<T: 'static>(btn: &gtk::Button, model: &Rc<T>, run: impl Fn(Rc<T>) + 'static) {
    let weak = Rc::downgrade(model);
    btn.connect_clicked(move |_| {
        if let Some(m) = weak.upgrade() {
            run(m)
        }
    });
}
// The owner is the screen container. Models must not retain that container.
fn retain<T: 'static>(owner: &gtk::Box, model: Rc<T>) {
    owner.connect_destroy(move |_| {
        let _ = &model;
    });
}
fn clear(w: &gtk::Box) {
    while let Some(child) = w.first_child() {
        w.remove(&child)
    }
}
fn value<'a>(v: &'a Value, k: &str) -> &'a str {
    v[k].as_str().unwrap_or_default()
}

pub fn page(route: &str) -> gtk::Widget {
    let (badge, title, desc) = match route {
        "audio" => (
            "SOUND & PRIVACY",
            "Audio",
            "Independent controls for your microphone and speakers.",
        ),
        "power" => (
            "DISPLAY",
            "Battery Data",
            "Dim the touchscreen to save power when the robot is idle.",
        ),
        "system" => (
            "MAINTENANCE",
            "System",
            "Software updates, diagnostics and advanced configuration.",
        ),
        "setup" => (
            "MAINTENANCE",
            "Kiosk Setup & Updates",
            "Keep your kiosk and robot runtime ready for the next session.",
        ),
        "developer" | "developer-maintenance" => (
            "Kiosk Settings",
            "Developer Settings",
            "Switch between production, staging and custom Vulcan environments.",
        ),
        "logs" => (
            "Kiosk Settings",
            "Logs",
            "Review local log files captured on the robot.",
        ),
        _ => (
            "YOUR ROBOT",
            "General",
            "SSH credentials and Vulcan pairing.",
        ),
    };
    let page = column(14);
    page.add_css_class("s-settings");
    let head = row(10);
    head.set_margin_top(5);
    let names = column(if route == "audio" { 7 } else { 10 });
    names.append(&text(badge, "s-eyebrow"));
    names.append(&text(
        title,
        if route == "audio" {
            "s-title s-compact"
        } else {
            "s-title"
        },
    ));
    names.append(&text(
        desc,
        if route == "audio" {
            "s-small"
        } else {
            "s-muted"
        },
    ));
    head.append(&names);
    if route != "audio" {
        head.set_margin_bottom(26)
    }
    page.append(&head);
    if matches!(
        route,
        "developer" | "developer-maintenance" | "logs" | "setup"
    ) {
        page.append(&jump("← Back to System", "system"))
    }
    match route {
        "audio" => audio::build(&page, &head),
        "power" => power(&page),
        "system" => system(&page),
        "developer" | "developer-maintenance" => {
            developer::build(&page, route == "developer-maintenance")
        }
        "logs" => logs(&page),
        "setup" => updates::build(&page),
        _ => {
            password(&page);
            page.append(&crate::connect::page("pair-inline"));
        }
    }
    page.upcast()
}

fn system(page: &gtk::Box) {
    let menu = card("", "");
    menu.set_spacing(0);
    menu.add_css_class("s-menu");
    for (index, (route, icon, title, desc)) in [
        (
            "setup",
            "refresh",
            "Kiosk Updates",
            "Update the kiosk or repair the robot runtime.",
        ),
        (
            "logs",
            "logs",
            "Logs",
            "Review local app and robot service logs.",
        ),
        (
            "developer",
            "tools",
            "Developer Settings",
            "Robot controls, cloud environments and endpoints.",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        if index > 0 {
            menu.append(&gtk::Separator::new(Orientation::Horizontal));
        }
        let link = gtk::Button::new();
        link.add_css_class("s-menu-item");
        let content = row(14);
        let labels = column(5);
        labels.set_valign(Align::Center);
        labels.append(&text(title, "s-item-title"));
        labels.append(&text(desc, "s-small"));
        content.append(&badge(icon, "#fdba74"));
        content.append(&labels);
        content.append(&glyph("arrow", 16, "#748093"));
        link.set_child(Some(&content));
        link.connect_clicked(move |_| navigate(route));
        menu.append(&link);
    }
    page.append(&menu);
}

fn power(page: &gtk::Box) {
    let content = card("", "");
    let line = row(10);
    let labels = column(4);
    labels.append(&text("Touch to wake", "s-card-title"));
    labels.append(&text("Show the dim screen after inactivity.", "s-muted"));
    let choices = [
        "1 minute",
        "3 minutes",
        "5 minutes",
        "10 minutes",
        "15 minutes",
        "30 minutes",
        "1 hour",
        "2 hours",
        "4 hours",
        "Never",
    ];
    let values = [60, 180, 300, 600, 900, 1800, 3600, 7200, 14400, 0];
    let select = gtk::DropDown::from_strings(&choices);
    select.add_css_class("s-timeout");
    crate::ui::accessible_label(&select, "Touch to wake");
    select.set_selected(
        values
            .iter()
            .position(|s| *s == crate::idle::delay())
            .unwrap_or(1) as u32,
    );
    let error = feedback();
    line.append(&labels);
    line.append(&select);
    content.append(&line);
    content.append(&error);
    select.connect_selected_notify(move |s| {
        if let Some(&seconds) = values.get(s.selected() as usize) {
            crate::idle::set_delay(seconds);
            set(
                &error,
                if crate::idle::delay() != seconds {
                    "Could not save the screen timeout on this kiosk."
                } else {
                    ""
                },
            );
        }
    });
    page.append(&content)
}

fn new_password() -> std::io::Result<String> {
    use std::io::Read;
    const ALPHABET: &[u8] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789!@#$%&*";
    let mut source = std::fs::File::open("/dev/urandom")?;
    let mut generated = String::with_capacity(24);
    let mut bytes = [0u8; 48];
    loop {
        source.read_exact(&mut bytes)?;
        for n in bytes {
            if (n as usize) < 256 / ALPHABET.len() * ALPHABET.len() {
                generated.push(ALPHABET[n as usize % ALPHABET.len()] as char);
                if generated.len() == 24 {
                    return Ok(generated);
                }
            }
        }
    }
}
fn compact_address(s: &str) -> &str {
    s.split_whitespace()
        .find(|s| s.parse::<std::net::Ipv4Addr>().is_ok())
        .unwrap_or(if s.contains(':') {
            "IPv6 only"
        } else {
            "Unavailable"
        })
}
struct Password {
    current: gtk::Entry,
    new: gtk::Entry,
    repeat: gtk::Entry,
    edit: gtk::Button,
    show: gtk::Button,
    save: gtk::Button,
    form: gtk::Box,
    message: gtk::Label,
    factory: gtk::Label,
    saved: Cell<bool>,
}
impl Password {
    fn valid(&self) -> bool {
        !self.current.text().is_empty()
            && self.new.text().chars().count() >= 12
            && self.new.text() == self.repeat.text()
    }
    fn reset(&self) {
        for entry in [&self.current, &self.new, &self.repeat] {
            entry.set_text("")
        }
        self.new.set_visibility(false);
        self.show.set_label("Show");
        self.form.set_visible(false);
        self.edit.set_visible(true)
    }
    fn save(self: Rc<Self>) {
        if !self.valid() || !self.form.is_sensitive() {
            return;
        }
        self.form.set_sensitive(false);
        set(&self.message, "");
        let weak = Rc::downgrade(&self);
        call(
            json!({"op":"password","current":self.current.text().as_str(),"password":self.new.text().as_str()}),
            move |reply| {
                let Some(p) = weak.upgrade() else { return };
                p.form.set_sensitive(true);
                match reply {
                    Ok(_) => {
                        p.reset();
                        p.saved.set(true);
                        p.factory.set_visible(false);
                        set(&p.message, "Robot account password updated.")
                    }
                    Err(e) => set(&p.message, &e),
                }
            },
        );
    }
}
fn password(page: &gtk::Box) {
    let panel = card(
        "Robot SSH Credentials",
        "SSH and local login use the same password.",
    );
    let ip = readout(&panel, "IP Address");
    let user = readout(&panel, "Username");
    let model = Rc::new(Password {
        current: field("Current password", true),
        new: field("New password", true),
        repeat: field("Repeat password", true),
        edit: button("Set New Password", "primary"),
        show: button("Show", ""),
        save: button("Save Password", "s-green"),
        form: column(8),
        message: feedback(),
        factory: text(
            "The factory default is vulcan. If you’ve changed it, use the password you chose.",
            "s-muted",
        ),
        saved: Cell::new(false),
    });
    model.factory.set_visible(false);
    model.form.set_visible(false);
    panel.append(&pair("Password", &model.edit));
    panel.append(&model.factory);
    let random = button("Randomize", "s-purple");
    let cancel = button("Cancel", "");
    let inputs = row(8);
    inputs.append(&model.new);
    inputs.append(&model.show);
    inputs.append(&random);
    model
        .form
        .append(&text("Current password", "s-field-title"));
    model.form.append(&model.current);
    model.form.append(&text("New password", "s-field-title"));
    model.form.append(&inputs);
    model.form.append(&text("Repeat password", "s-field-title"));
    model.form.append(&model.repeat);
    model
        .form
        .append(&text("Use at least 12 characters.", "s-small"));
    let actions = row(8);
    actions.append(&model.save);
    actions.append(&cancel);
    model.form.append(&actions);
    panel.append(&model.form);
    panel.append(&model.message);
    model.save.set_sensitive(false);
    for entry in [&model.current, &model.new, &model.repeat] {
        let weak = Rc::downgrade(&model);
        entry.connect_changed(move |_| {
            if let Some(m) = weak.upgrade() {
                m.save.set_sensitive(m.valid())
            }
        });
    }
    click(&model.edit, &model, |m| {
        m.edit.set_visible(false);
        m.form.set_visible(true);
        set(&m.message, "");
        m.current.grab_focus();
    });
    click(&model.show, &model, |m| {
        let reveal = m.show.label().as_deref() == Some("Show");
        m.new.set_visibility(reveal);
        m.show.set_label(if reveal { "Hide" } else { "Show" })
    });
    click(&random, &model, |m| match new_password() {
        Ok(p) => {
            m.new.set_text(&p);
            m.repeat.set_text(&p)
        }
        Err(_) => set(&m.message, "Password generation unavailable."),
    });
    click(&cancel, &model, |m| m.reset());
    click(&model.save, &model, Password::save);
    let weak = Rc::downgrade(&model);
    poll(&panel, 10000, json!({"op":"system"}), move |r| {
        let v = r.unwrap_or_default();
        ip.set_text(compact_address(value(&v, "ip")));
        user.set_text(
            v["username"]
                .as_str()
                .filter(|s| !s.is_empty())
                .unwrap_or("Unavailable"),
        );
        if let Some(m) = weak.upgrade() {
            m.factory
                .set_visible(v["passwordChanged"] == false && !m.saved.get())
        }
    });
    retain(&panel, model);
    page.append(&panel);
}
struct Logs {
    refresh: gtk::Button,
    clear: gtk::Button,
    output: gtk::TextBuffer,
    status: gtk::Label,
}
impl Logs {
    fn read(self: Rc<Self>, clear: bool) {
        if !self.refresh.is_sensitive() {
            return;
        }
        self.refresh.set_sensitive(false);
        self.clear.set_sensitive(false);
        set(&self.status, "");
        let weak = Rc::downgrade(&self);
        call(
            json!({"op":if clear{"clearLogs"}else{"logs"}, "maintenanceFirst":!clear}),
            move |r| {
                let Some(m) = weak.upgrade() else { return };
                m.refresh.set_sensitive(true);
                m.clear.set_sensitive(true);
                match r {
                    Ok(v) => {
                        let lines = if clear {
                            set(&m.status, "Logs cleared.");
                            None
                        } else {
                            v.as_str().filter(|s| !s.is_empty())
                        };
                        m.output.set_text(lines.unwrap_or("No logs available."));
                    }
                    Err(e) => set(&m.status, &e),
                }
            },
        );
    }
}
fn logs(page: &gtk::Box) {
    let body = card(
        "All Logs",
        "QA and calibration logs appear first, newest first. Credentials are redacted.",
    );
    let view = gtk::TextView::new();
    view.set_editable(false);
    view.set_monospace(true);
    view.set_wrap_mode(gtk::WrapMode::WordChar);
    view.add_css_class("s-log");
    let m = Rc::new(Logs {
        refresh: button("Refresh", ""),
        clear: button("Clear Logs", "danger"),
        output: view.buffer(),
        status: feedback(),
    });
    let line = row(8);
    line.append(&m.refresh);
    line.append(&m.clear);
    body.append(&line);
    body.append(&m.status);
    let scroller = gtk::ScrolledWindow::new();
    scroller.set_policy(gtk::PolicyType::Never, gtk::PolicyType::Automatic);
    scroller.set_min_content_height(260);
    scroller.set_child(Some(&view));
    body.append(&scroller);
    click(&m.refresh, &m, |m| m.read(false));
    click(&m.clear, &m, |m| {
        let content = column(14);
        content.append(&text("This removes the local log history shown here. Save anything you need for troubleshooting first.","s-muted"));
        let actions = row(8);
        actions.append(&jump("Cancel", "close"));
        let confirm = button("Clear logs", "danger");
        click(&confirm, &m, |m| {
            navigate("close");
            m.read(true)
        });
        actions.append(&confirm);
        content.append(&actions);
        modal("Clear logs?", 460, content.upcast())
    });
    page.append(&body);
    m.clone().read(false);
    retain(&body, m);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn general_ip_is_compact() {
        assert_eq!(compact_address("fe80::a 192.0.2.1"), "192.0.2.1");
        assert_eq!(compact_address("fe80::a"), "IPv6 only");
        assert_eq!(compact_address(""), "Unavailable")
    }
}
