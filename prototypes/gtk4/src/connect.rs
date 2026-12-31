//! Native network and pairing workflows. All service operations go through
//! the kiosk bridge. Widgets are scoped to the page or modal that owns them.
use crate::{bridge, glyph, modal, navigate};
use gtk::{glib, prelude::*};
use serde_json::{json, Value};
use std::{cell::RefCell, rc::Rc};

mod network;
mod pair;
mod wifi;

pub const CSS: &str = include_str!("connect.css");
const SOFT: &str = "#fdba74";
const MUTED: &str = "#a6afbd";

pub fn page(route: &str) -> gtk::Widget {
    match route {
        "pair" => pair::panel(true),
        "pair-inline" => pair::panel(false),
        "network" => network::settings(),
        "network-dialog" => wifi::picker(None),
        _ => unreachable!("unknown connection page"),
    }
    .upcast()
}

/// Only call on an awake, unobstructed Home page. A prompt suppressed during
/// active control remains eligible once the host is back in observation mode.
pub fn prompt(status: &Value) -> bool {
    thread_local! { static LAST: RefCell<String> = const { RefCell::new(String::new()) }; }
    let control = &status["sample"]["control"];
    if !matches!(text(&status["mode"]), "idle" | "observe")
        || status["stopping"] == true
        || control["actions_enabled"] == true
        || !(control["owner"].is_null() || control["owner"] == "" || control["owner"] == false)
    {
        return false;
    }
    let id = text(&status["pair_prompt"]);
    LAST.with_borrow_mut(|last| {
        if id.is_empty() || id == last {
            return false;
        }
        id.clone_into(last);
        true
    })
}

fn text(v: &Value) -> &str {
    v.as_str().unwrap_or_default()
}
fn items(v: &Value) -> &[Value] {
    v.as_array().map_or(&[], Vec::as_slice)
}
fn fallback<'a>(s: &'a str, default: &'a str) -> &'a str {
    if s.is_empty() {
        default
    } else {
        s
    }
}
fn compact(ip: &str) -> &str {
    ip.split_whitespace()
        .find(|s| s.parse::<std::net::Ipv4Addr>().is_ok())
        .unwrap_or(if ip.contains(':') { "IPv6 only" } else { "" })
}
fn col(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Vertical, gap)
}
fn row(gap: i32) -> gtk::Box {
    gtk::Box::new(gtk::Orientation::Horizontal, gap)
}
fn clear(root: &gtk::Box) {
    while let Some(child) = root.first_child() {
        root.remove(&child)
    }
}
fn label(s: &str, style: &str) -> gtk::Label {
    let l = gtk::Label::new(Some(s));
    l.set_xalign(0.);
    if !style.is_empty() {
        l.add_css_class(style)
    }
    if matches!(
        style,
        "s-title" | "s-card-title" | "cn-title" | "cn-subtitle"
    ) {
        l.set_accessible_role(gtk::AccessibleRole::Heading);
    }
    if matches!(style, "cn-feedback" | "cn-loading") {
        l.set_accessible_role(gtk::AccessibleRole::Status);
    }
    l
}
fn flex(s: &str, style: &str) -> gtk::Label {
    let l = label(s, style);
    l.set_ellipsize(gtk::pango::EllipsizeMode::End);
    l.set_hexpand(true);
    l
}
fn description(s: &str, style: &str) -> gtk::Label {
    let l = label(s, style);
    l.set_wrap(true);
    l.set_wrap_mode(gtk::pango::WrapMode::WordChar);
    l.set_max_width_chars(52);
    l
}
fn alert() -> gtk::Label {
    let l = description("", "cn-feedback");
    l.set_visible(false);
    l
}
fn say(l: &gtk::Label, s: &str) {
    l.set_text(s);
    l.set_visible(!s.is_empty())
}
fn entry(title: &str, secret: bool) -> gtk::Entry {
    let e = gtk::Entry::new();
    e.set_hexpand(true);
    e.set_width_chars(8);
    e.set_input_hints(gtk::InputHints::NO_SPELLCHECK);
    e.set_visibility(!secret);
    if secret {
        e.set_input_purpose(gtk::InputPurpose::Password);
    }
    e.update_property(&[gtk::accessible::Property::Label(title)]);
    e
}
fn secret_visibility(e: &gtk::Entry, b: &gtk::Button, visible: bool, noun: &str) {
    e.set_visibility(visible);
    let action = if visible { "Hide" } else { "Show" };
    b.set_label(action);
    b.update_property(&[gtk::accessible::Property::Label(&format!(
        "{action} {noun}"
    ))])
}
fn btn(title: &str, class: &str) -> gtk::Button {
    let button = gtk::Button::with_label(title);
    if !class.is_empty() {
        button.add_css_class(class)
    }
    button
}
fn with_child(child: &impl IsA<gtk::Widget>, class: &str) -> gtk::Button {
    let b = gtk::Button::new();
    b.set_child(Some(child));
    b.add_css_class(class);
    b
}

/// Handlers never own their container. Closing a modal drops its input fields.
fn click(parent: &gtk::Box, b: &gtk::Button, run: impl Fn(&gtk::Box) + 'static) {
    let weak = parent.downgrade();
    b.connect_clicked(move |_| {
        if let Some(root) = weak.upgrade() {
            run(&root)
        }
    });
}

/// Rebuild only on success. Failed joins leave the existing password field
/// available for corrections. Never retain the request payload in UI state.
fn request(
    parent: &gtk::Box,
    feedback: &gtk::Label,
    payload: Value,
    ok: impl FnOnce(&gtk::Box, Value) + 'static,
) {
    dialog_request(None, parent, feedback, payload, ok)
}

fn dialog_request(
    settings: Option<network::Owner>,
    parent: &gtk::Box,
    feedback: &gtk::Label,
    payload: Value,
    ok: impl FnOnce(&gtk::Box, Value) + 'static,
) {
    if !parent.is_sensitive() {
        return;
    }
    parent.set_sensitive(false);
    say(feedback, "");
    let weak = parent.downgrade();
    let feedback = feedback.downgrade();
    network::dispatch(settings, payload, move |result| {
        let Some(root) = weak
            .upgrade()
            .filter(|w| w.is_mapped() && feedback.upgrade().is_some())
        else {
            return;
        };
        root.set_sensitive(true);
        match result {
            Ok(value) => ok(&root, value),
            Err(error) => {
                if let Some(out) = feedback.upgrade() {
                    say(&out, &error)
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn summary_prefers_ipv4_or_a_short_ipv6_hint() {
        assert_eq!(compact("fe80::1234 10.0.0.1 10.0.0.2"), "10.0.0.1");
        assert_eq!(compact("2001:db8::1"), "IPv6 only");
        assert_eq!(compact(""), "");
    }
    #[test]
    fn prompt_waits_for_controls_and_is_consumed_only_once() {
        let mut s = json!({"pair_prompt":"native-test","mode":"remote","sample":{"control":{}}});
        assert!(!prompt(&s));
        s["mode"] = json!("observe");
        s["sample"]["control"]["actions_enabled"] = json!(true);
        assert!(!prompt(&s));
        s["sample"]["control"]["actions_enabled"] = json!(false);
        s["sample"]["control"]["owner"] = json!("client");
        assert!(!prompt(&s));
        s["sample"]["control"]["owner"] = json!({"id":"client"});
        assert!(!prompt(&s));
        s["sample"]["control"]["owner"] = Value::Null;
        s["stopping"] = json!(true);
        assert!(!prompt(&s));
        s["stopping"] = json!(false);
        assert!(prompt(&s));
        assert!(!prompt(&s));
    }
}
