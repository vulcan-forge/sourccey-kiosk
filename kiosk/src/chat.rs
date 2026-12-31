//! The display protocol can select a read-only tab. It cannot invoke a link,
//! forward a station operation, or activate any drive or maintenance controls.
use crate::{bridge, glyph, modal, navigate, shell};
use gtk::{prelude::*, Align, Box as Panel, Button, Label, Orientation};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    rc::Rc,
    time::{Duration, Instant},
};
const TABS: [(&str, &str, &str, &str); 7] = [
    ("status", "Status", "Service logs", "logs"),
    ("cameras", "Cameras", "View camera test", "qa-cameras"),
    ("lidar", "LiDAR", "View LiDAR test", "qa-lidar"),
    ("drive", "Full controls", "Open full controls", "robot"),
    ("images", "Images", "View camera test", "qa-cameras"),
    ("qa", "QA", "Open supervised QA", "qa"),
    (
        "calibration",
        "Calibration",
        "Open guided calibration",
        "calibrate",
    ),
];
fn version_label() -> String {
    format!("Sourccey · v{}", crate::version())
}
fn tab(s: &str) -> Option<usize> {
    TABS.iter().position(|t| t.0 == s)
}
fn local(message: &str) -> Option<usize> {
    let lower = message
        .trim()
        .trim_end_matches(['.', '?', '!'])
        .to_ascii_lowercase();
    let strip = |s: &str, prefixes: &[&str]| {
        prefixes
            .iter()
            .find_map(|p| s.strip_prefix(p))
            .unwrap_or(s)
            .to_owned()
    };
    let plain = strip(&lower, &["please ", "can you "]);
    let plain = strip(&plain, &["open ", "show ", "check ", "test ", "run "]);
    let target = plain.strip_prefix("me ").unwrap_or(&plain);
    let target = target.strip_prefix("the ").unwrap_or(target);
    tab(match target {
        "battery" | "robot status" => "status",
        "all cameras" | "camera" | "left wrist" | "right wrist" => "cameras",
        "full controls" | "controls" => "drive",
        "calibrate" => "calibration",
        t => t,
    })
}
fn col(n: i32) -> Panel {
    Panel::new(Orientation::Vertical, n)
}
fn row(n: i32) -> Panel {
    Panel::new(Orientation::Horizontal, n)
}
fn label(s: &str) -> Label {
    Label::builder()
        .label(s)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .xalign(0.)
        .hexpand(true)
        .max_width_chars(50)
        .build()
}
fn ready(v: &Value) -> &'static str {
    match v.as_bool() {
        Some(true) => "Ready",
        Some(false) => "Check",
        _ => "Unknown",
    }
}
fn status(s: &Value) -> &str {
    let mode = s["mode"].as_str();
    let active = s["sample"]["control"]["actions_enabled"].as_bool();
    if s.is_null() {
        "Runtime not connected"
    } else if s["protocol"] != 1 {
        "Runtime update required"
    } else if s["stopping"] == true {
        s["message"].as_str().unwrap_or("Stopping")
    } else if s["maintenance"]["result"] == "running" {
        s["maintenance"]["stage"].as_str().unwrap_or("Maintenance")
    } else {
        match mode {
            Some("idle") => "Standing by",
            Some("observe") if active == Some(false) => "Observations only · actions disabled",
            Some("observe") => "Waiting for observations",
            Some("remote") if active != Some(true) => "Waiting for action confirmation",
            Some("disarming") => "Disabling actions",
            Some("local") => "Local drive ready",
            Some("remote") => "Workstation ready",
            _ => "Runtime not connected",
        }
    }
}
fn details(which: usize, s: &Value, saved: &Value) -> String {
    let sample = &s["sample"];
    let mut lines = Vec::new();
    match TABS[which].0 {
        "status" => {
            lines.push(status(s).to_owned());
            lines.push(format!(
                "Battery · {}",
                crate::ui::get("home-battery-level")
                    .unwrap()
                    .as_type::<Label>()
                    .text()
            ));
            lines.push(format!(
                "Control · {}",
                sample["control"]["owner"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("No reported owner")
            ));
        }
        "drive" => lines.push(status(s).into()),
        "cameras" | "images" => {
            if let Some(cams) = sample["cameras"].as_object() {
                for (key, v) in cams {
                    lines.push(format!("{} · {}", key.replace('_', " "), ready(v)))
                }
            }
            if lines.is_empty() {
                lines.push("No camera readings available.".into())
            }
            lines.push("Use the individual camera test for image previews.".into());
        }
        "lidar" => lines.push(format!("Front scanner · {}", ready(&sample["lidar"]))),
        "qa" => {
            if let Some(qa) = s["qa_results"].as_object() {
                for (key, v) in qa {
                    lines.push(format!(
                        "{key} · {}",
                        v["result"].as_str().unwrap_or("Unknown")
                    ))
                }
            }
        }
        "calibration" => {
            for side in ["left", "right"] {
                let flag = match saved[side]["saved"].as_bool() {
                    Some(true) => "Calibration saved",
                    Some(false) => "Calibration missing",
                    None => "Unknown",
                };
                lines.push(format!("{side} arm · {flag}"));
            }
        }
        _ => {}
    }
    lines.join("\n\n")
}

struct Chat {
    discover: Panel,
    start: Button,
    found: Label,
    connected: Panel,
    tools: Button,
    badge: Button,
    messages: Panel,
    link: Button,
    send: Button,
    draft: gtk::Entry,
    error: Label,
    hint: Label,
    wait: Label,
    state: RefCell<Value>,
    linked: Cell<bool>,
    agent: Cell<bool>,
    busy: Cell<bool>,
    polling: Cell<bool>,
    generation: Cell<u64>,
    next: Cell<Instant>,
    pending: RefCell<Option<(String, Instant)>>,
    inspector: RefCell<gtk::glib::WeakRef<gtk::DropDown>>,
}
impl Chat {
    fn refresh(&self) {
        let linked = self.linked.get();
        let agent = self.agent.get();
        let online = self.state.borrow()["protocol"] == 1;
        let pending = self.pending.borrow().is_some();
        let busy = self.busy.get();
        self.badge.set_label(if online {
            "Sourccey    Connected"
        } else {
            "Sourccey    Offline"
        });
        self.start.set_sensitive(!busy);
        self.link.set_label(if linked {
            "Disconnect agent"
        } else {
            "Connect an agent"
        });
        self.link.set_sensitive(!pending && !busy);
        self.wait.set_visible(pending);
        self.hint.set_visible(linked && !agent);
        self.draft.set_placeholder_text(Some(if agent {
            "Ask the paired agent…"
        } else {
            "Ask for status, cameras or controls…"
        }));
        self.draft.set_editable(!busy);
        self.send.set_label(if agent { "Send" } else { "Open" });
        self.send
            .set_sensitive(online && !pending && !busy && !self.draft.text().trim().is_empty());
    }
    fn fail(&self, s: &str) {
        self.error.set_text(s);
        self.error.set_visible(!s.is_empty())
    }
    fn add(&self, from: &str, msg: &str) {
        let item = col(4);
        let sender = label(from);
        sender.add_css_class("chat-sender");
        item.append(&sender);
        item.append(&label(msg));
        self.messages.append(&item);
        if self.messages.observe_children().n_items() > 48 {
            self.messages.remove(&self.messages.first_child().unwrap())
        }
    }
    fn inspect(self: &Rc<Self>, index: usize) {
        if let Some(chooser) = self.inspector.borrow().upgrade() {
            chooser.set_selected(index as u32);
            return;
        }
        if shell::blocked() {
            return;
        }
        let panel = col(16);
        let chooser = gtk::DropDown::from_strings(&TABS.map(|t| t.1));
        chooser.set_selected(index as u32);
        self.inspector.replace(chooser.downgrade());
        panel.append(&chooser);
        let body = label("");
        panel.append(&body);
        let jump = Button::new();
        let menu = chooser.downgrade();
        jump.connect_clicked(move |_| {
            if let Some(menu) = menu.upgrade() {
                navigate(TABS[menu.selected() as usize].3)
            }
        });
        panel.append(&jump);
        let disconnect = Button::with_label("Disconnect chat");
        disconnect.connect_clicked(|_| navigate("chat"));
        panel.append(&disconnect);
        let menu = chooser.downgrade();
        let weak = Rc::downgrade(self);
        let saved = Rc::new(RefCell::new(Value::Null));
        let render = Rc::new(move |data: Option<Value>| {
            if let (Some(c), Some(menu)) = (weak.upgrade(), menu.upgrade()) {
                if let Some(v) = data {
                    saved.replace(v);
                }
                let which = menu.selected() as usize;
                body.set_text(&details(which, &c.state.borrow(), &saved.borrow()));
                jump.set_label(TABS[which].2);
                disconnect.set_sensitive(!c.busy.get() && c.pending.borrow().is_none());
            }
        });
        render(None);
        let update = render.clone();
        chooser.connect_selected_notify(move |_| update(None));
        let update = render.clone();
        gtk::glib::timeout_add_local(Duration::from_secs(1), move || {
            if Rc::strong_count(&update) == 1 {
                return gtk::glib::ControlFlow::Break;
            }
            update(None);
            gtk::glib::ControlFlow::Continue
        });
        bridge::poll(&panel, 10000, json!({"op":"calibration"}), move |r| {
            render(Some(r.unwrap_or_default()))
        });
        modal(&version_label(), 465, panel.upcast());
    }
    fn begin(self: &Rc<Self>) {
        if self.found.get_visible() {
            self.discover.set_visible(false);
            self.connected.set_visible(true);
            self.badge.set_visible(true);
            self.tools.set_visible(true);
            self.refresh();
            return;
        }
        self.busy.set(true);
        self.fail("");
        self.refresh();
        self.start.set_label("Checking…");
        let weak = Rc::downgrade(self);
        bridge::call(json!({"op":"status"}), move |r| {
            if let Some(c) = weak.upgrade() {
                c.busy.set(false);
                if r.is_ok_and(|v| v["protocol"] == 1) {
                    c.found.set_visible(true);
                    c.start.set_label("Connect")
                } else {
                    c.fail("Local robot service unavailable. Check Developer Settings and retry.");
                    c.start.set_label("Discover robots")
                }
                c.refresh();
            }
        });
    }
    fn enable(self: &Rc<Self>) {
        self.generation.set(self.generation.get().wrapping_add(1));
        self.fail("");
        if self.linked.replace(false) {
            self.agent.set(false);
            self.refresh();
            return;
        }
        self.busy.set(true);
        self.refresh();
        let weak = Rc::downgrade(self);
        bridge::call(json!({"op":"pairStatus"}), move |r| {
            if let Some(c) = weak.upgrade() {
                c.busy.set(false);
                if r.is_ok_and(|v| v["status"] == "claimed") {
                    c.linked.set(true);
                    c.next.set(Instant::now());
                } else if !shell::blocked() {
                    account()
                }
                c.refresh()
            }
        });
    }
    fn submit(self: &Rc<Self>) {
        if !self.send.is_sensitive() {
            return;
        }
        let message = self.draft.text().trim().to_string();
        self.fail("");
        if let Some(index) = local(&message) {
            self.draft.set_text("");
            self.inspect(index);
            return;
        }
        if !self.agent.get() {
            if !self.linked.get() {
                self.enable()
            } else {
                self.fail("Connect an agent in the paired Vulcan app.")
            }
            return;
        }
        self.busy.set(true);
        self.refresh();
        let weak = Rc::downgrade(self);
        bridge::call(
            json!({"op":"robotDisplay","name":"ask","text":message}),
            move |r| {
                if let Some(c) = weak.upgrade() {
                    c.busy.set(false);
                    let reply = r.unwrap_or_default();
                    if let Some(id) = reply["id"].as_str().filter(|s| !s.is_empty()) {
                        c.pending.replace(Some((id.into(), Instant::now())));
                        c.add("You", &message);
                        c.draft.set_text("");
                        c.next.set(Instant::now());
                    } else {
                        c.fail("Could not send. Check the paired Vulcan workspace.")
                    }
                    c.refresh();
                }
            },
        );
    }
    fn tick(self: &Rc<Self>) {
        if self
            .pending
            .borrow()
            .as_ref()
            .is_some_and(|p| p.1.elapsed() >= Duration::from_secs(420))
        {
            self.pending.take();
            self.fail("Message expired. Try again.");
        }
        if self.state.borrow()["protocol"] != 1 {
            self.agent.set(false);
            return;
        }
        if !self.linked.get()
            || self.busy.get()
            || self.polling.get()
            || Instant::now() < self.next.get()
            || shell::blocked() && self.inspector.borrow().upgrade().is_none()
        {
            return;
        }
        self.polling.set(true);
        self.next.set(Instant::now() + Duration::from_secs(3));
        let generation = self.generation.get();
        let weak = Rc::downgrade(self);
        let id = self
            .pending
            .borrow()
            .as_ref()
            .map(|p| p.0.clone())
            .unwrap_or_default();
        bridge::call(
            json!({"op":"robotDisplay","name":"poll","id":id}),
            move |r| {
                if let Some(c) = weak.upgrade() {
                    c.polling.set(false);
                    if c.generation.get() != generation
                        || !c.linked.get()
                        || c.state.borrow()["protocol"] != 1
                    {
                        return;
                    }
                    let reply = r.unwrap_or_default();
                    c.agent.set(reply["agent"] == true);
                    if let Some(panel) = reply["panel"].as_str() {
                        if let Some(index) = tab(panel) {
                            c.inspect(index)
                        } else if panel == "chat" && c.inspector.borrow().upgrade().is_some() {
                            navigate("close")
                        }
                    }
                    if let Some(answer) = reply["answer"].as_str().filter(|a| !a.is_empty()) {
                        if c.pending.borrow().as_ref().is_some_and(|p| p.0 == id) {
                            c.pending.take();
                            c.add("Vulcan", answer);
                        }
                    }
                    c.refresh();
                }
            },
        );
    }
}
fn account() {
    let panel = col(12);
    panel.append(&label(
        "Sign in or create an account in the Vulcan app. Pair this robot there to use its agent.",
    ));
    panel.append(&crate::connect::page("pair-inline"));
    modal("Vulcan account", 620, panel.upcast());
}
pub fn page() -> gtk::Widget {
    let root = col(12);
    root.set_vexpand(true);
    let header = row(8);
    root.append(&header);
    let badge = Button::new();
    header.append(&badge);
    let spacer = col(0);
    spacer.set_hexpand(true);
    header.append(&spacer);
    let tools = Button::builder()
        .child(&glyph("tools", 20, "#f3ecdf"))
        .build();
    header.append(&tools);
    let profile = Button::builder()
        .child(&glyph("account", 20, "#f3ecdf"))
        .build();
    header.append(&profile);
    profile.add_css_class("chat-account");
    profile.connect_clicked(|_| account());
    let discover = col(20);
    discover.add_css_class("card");
    discover.set_width_request(370);
    discover.set_halign(Align::Center);
    discover.set_valign(Align::Center);
    discover.set_vexpand(true);
    let title = label("Connect a robot");
    title.add_css_class("heading");
    discover.append(&title);
    let found = label(&version_label());
    found.set_visible(false);
    discover.append(&found);
    let start = Button::with_label("Discover robots   →");
    start.add_css_class("primary");
    start.set_height_request(62);
    discover.append(&start);
    root.append(&discover);
    let connected = col(12);
    root.append(&connected);
    for w in [
        connected.upcast_ref::<gtk::Widget>(),
        badge.upcast_ref(),
        tools.upcast_ref(),
    ] {
        w.set_visible(false)
    }
    let messages = col(12);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&messages)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .build();
    scroll
        .vadjustment()
        .connect_upper_notify(|a| a.set_value(a.upper()));
    connected.append(&scroll);
    let wait = label("Waiting for approval and a reply in Vulcan…");
    connected.append(&wait);
    let hint = label("In the paired Vulcan app, select this robot and connect an agent.");
    connected.append(&hint);
    let compose = col(6);
    compose.add_css_class("card");
    connected.append(&compose);
    let draft = gtk::Entry::builder().max_length(500).build();
    compose.append(&draft);
    let buttons = row(8);
    compose.append(&buttons);
    let link = Button::new();
    buttons.append(&link);
    let spacer = col(0);
    spacer.set_hexpand(true);
    buttons.append(&spacer);
    let send = Button::new();
    send.add_css_class("primary");
    buttons.append(&send);
    let error = label("");
    error.set_visible(false);
    root.append(&error);
    let c = Rc::new(Chat {
        discover,
        start,
        found,
        connected,
        tools,
        badge,
        messages,
        link,
        send,
        draft,
        error,
        hint,
        wait,
        state: RefCell::default(),
        linked: Cell::new(false),
        agent: Cell::new(false),
        busy: Cell::new(false),
        polling: Cell::new(false),
        generation: Cell::new(0),
        next: Cell::new(Instant::now()),
        pending: RefCell::default(),
        inspector: RefCell::default(),
    });
    for (button, handle) in [
        (&c.start, Chat::begin as fn(&Rc<Chat>)),
        (&c.tools, |c| c.inspect(0)),
        (&c.badge, |c| c.inspect(0)),
        (&c.link, Chat::enable),
        (&c.send, Chat::submit),
    ] {
        let weak = Rc::downgrade(&c);
        button.connect_clicked(move |_| {
            if let Some(c) = weak.upgrade() {
                handle(&c)
            }
        });
    }
    let weak = Rc::downgrade(&c);
    c.draft.connect_changed(move |_| {
        if let Some(c) = weak.upgrade() {
            c.refresh()
        }
    });
    let weak = Rc::downgrade(&c);
    c.draft.connect_activate(move |_| {
        if let Some(c) = weak.upgrade() {
            c.submit()
        }
    });
    bridge::poll(&root, 1000, json!({"op":"status"}), move |r| {
        c.state.replace(r.unwrap_or_default());
        c.tick();
        c.refresh()
    });
    root.upcast()
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn chat_only_selects_known_panels() {
        assert_eq!(local("Can you show me the battery?"), tab("status"));
        assert_eq!(local("Open controls"), tab("drive"));
        assert_eq!(local("Please check all cameras"), tab("cameras"));
        assert_eq!(local("Drive forward"), None);
        assert_eq!(tab("install_update"), None);
        assert_eq!(tab("qaSection"), None);
    }
}
