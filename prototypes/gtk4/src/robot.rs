//! GTK kiosk robot pages. The station is the sole authority for robot sessions.
//! Never persist a session or recreate one from a status sample.
use crate::{bridge, glyph, modal, navigate};
use gtk::{gdk, glib, prelude::*, Box as Panel, Button, Label, Orientation};
use serde_json::{json, Value};
use std::{
    cell::{Cell, RefCell},
    rc::{Rc, Weak},
    time::{Duration, Instant},
};

pub const CSS: &str = include_str!("robot.css");

mod controls;
mod maintenance;
mod policy;

use controls::Controls;
use maintenance::Guide;
use policy::*;

thread_local! {
    static CONTROLS: RefCell<Weak<Controls>> = RefCell::default();
    static GUIDE: RefCell<Weak<Guide>> = RefCell::default();
    static STOPPING: RefCell<Option<Rc<Value>>> = const { RefCell::new(None) };
}

pub fn page(route: &str) -> gtk::Widget {
    let root = column(16);
    root.add_css_class("robot-page");
    if route == "robot" {
        let controller = Controls::mount(&root);
        CONTROLS.with(|c| c.replace(Rc::downgrade(&controller)));
        root.connect_unmap(move |_| controller.disconnect());
    } else {
        let guide = Guide::mount(&root, route);
        GUIDE.with(|c| c.replace(Rc::downgrade(&guide)));
        root.connect_unmap(move |_| guide.interrupt());
    }
    root.upcast()
}

pub fn interrupt() {
    if let Some(c) = CONTROLS.with(|c| c.borrow().upgrade()) {
        c.stop_input();
    }
    if let Some(g) = GUIDE.with(|g| g.borrow().upgrade()) {
        g.interrupt();
    }
}

// Keep the last session-bound stop until the worker has replied. Window
// deactivation can immediately precede shutdown, when no further main-loop
// callbacks are guaranteed. A duplicate release is fenced by sequence or lease.
fn release(packet: Value, done: impl FnOnce(Result<Value, String>) + 'static) {
    let pending = Rc::new(packet);
    STOPPING.with_borrow_mut(|current| *current = Some(pending.clone()));
    bridge::call((*pending).clone(), move |result| {
        STOPPING.with_borrow_mut(|current| {
            if current.as_ref().is_some_and(|p| Rc::ptr_eq(p, &pending)) {
                *current = None;
            }
        });
        done(result);
    });
}

pub fn shutdown() {
    interrupt();
    if bridge::enabled() {
        if let Some(packet) = STOPPING.with_borrow_mut(Option::take) {
            let _ = crate::station::request((*packet).clone());
        }
    }
}

pub fn key(key: gdk::Key, down: bool) -> bool {
    CONTROLS
        .with(|c| c.borrow().upgrade())
        .is_some_and(|c| c.key(key, down))
}

pub fn is_held() -> bool {
    CONTROLS
        .with(|c| c.borrow().upgrade())
        .is_some_and(|c| c.is_held())
}

pub fn maintenance_active() -> bool {
    GUIDE
        .with(|g| g.borrow().upgrade())
        .is_some_and(|g| g.active())
}

fn column(gap: i32) -> Panel {
    Panel::new(Orientation::Vertical, gap)
}
fn row(gap: i32) -> Panel {
    Panel::new(Orientation::Horizontal, gap)
}

fn label(s: &str, style: &str) -> Label {
    let l = Label::builder()
        .label(s)
        .xalign(0.)
        .wrap(true)
        .wrap_mode(gtk::pango::WrapMode::WordChar)
        .hexpand(true)
        .max_width_chars(1)
        .build();
    if !style.is_empty() {
        l.add_css_class(style);
    }
    l
}

fn notice(l: &Label, s: &str) {
    if l.text() != s {
        l.set_text(s);
    }
    l.set_visible(!s.is_empty());
}

fn style(w: &impl IsA<gtk::Widget>, class: &str, on: bool) {
    if on {
        w.add_css_class(class);
    } else {
        w.remove_css_class(class);
    }
}

fn icon_button(name: &str, title: &str, color: &str) -> Button {
    let button = Button::new();
    let content = row(8);
    content.set_halign(gtk::Align::Center);
    content.append(&glyph(name, 18, color));
    content.append(&Label::new(Some(title)));
    button.set_child(Some(&content));
    button
}

fn disclosure(title: &str, child: &Panel) -> Button {
    let button = Button::new();
    button.add_css_class("rk-disclosure");
    let line = row(8);
    let name = label(title, "rk-bold");
    name.set_wrap(false);
    line.append(&name);
    let arrow = Label::new(Some("›"));
    arrow.add_css_class("rk-arrow");
    line.append(&arrow);
    button.set_child(Some(&line));
    child.set_visible(false);
    let panel = child.downgrade();
    button.connect_clicked(move |_| {
        if let Some(panel) = panel.upgrade() {
            panel.set_visible(!panel.is_visible());
        }
    });
    child.connect_visible_notify(move |w| {
        arrow.set_text(if w.is_visible() { "⌄" } else { "›" })
    });
    button
}

fn scroll_to(w: &impl IsA<gtk::Widget>, center: bool) {
    let Some(scroll) = w
        .ancestor(gtk::ScrolledWindow::static_type())
        .and_then(|w| w.downcast::<gtk::ScrolledWindow>().ok())
    else {
        return;
    };
    if let Some(point) = w.compute_point(&scroll, &gtk::graphene::Point::new(0., 0.)) {
        let adj = scroll.vadjustment();
        let offset = if center {
            (adj.page_size() - w.height() as f64) / 2.
        } else {
            12.
        };
        adj.set_value(adj.value() + f64::from(point.y()) - offset);
    }
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}

#[derive(Default)]
struct Status {
    value: Value,
    at: Option<Instant>,
}

impl Status {
    fn set(&mut self, result: Result<Value, String>) {
        self.value = result.ok().filter(current).unwrap_or_default();
        self.at = Some(Instant::now());
    }

    fn fresh(&self) -> &Value {
        if self
            .at
            .is_some_and(|at| at.elapsed() < Duration::from_millis(1500))
        {
            &self.value
        } else {
            &Value::Null
        }
    }
}
