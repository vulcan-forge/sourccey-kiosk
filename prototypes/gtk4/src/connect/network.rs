//! NetworkManager adapters, saved profiles and robot access point.
use super::*;

pub(super) type Owner = glib::WeakRef<gtk::Box>;

/// Closing a dialog does not cancel a request already sent to NetworkManager.
/// Keep the underlying page busy until it resolves, and apply the result there
/// even when the dialog has closed. Do not overwrite a newly mapped screen.
pub(super) fn dispatch(
    settings: Option<Owner>,
    payload: Value,
    done: impl FnOnce(Result<Value, String>) + 'static,
) {
    let origin = settings.and_then(|owner| {
        let page = owner.upgrade()?;
        let message = page.first_child()?.downcast::<gtk::Label>().ok()?;
        page.set_sensitive(false);
        say(&message, "Updating network settings…");
        Some((owner, message.downgrade()))
    });
    bridge::call(payload, move |result| {
        let active = origin.and_then(|(owner, message)| {
            let page = owner.upgrade().filter(|p| p.is_mapped())?;
            let message = message.upgrade().filter(|m| m.parent().is_some())?;
            Some((page, message))
        });
        if let Some((page, message)) = active {
            page.set_sensitive(true);
            match &result {
                Ok(value) => render(&page, Rc::new(value.clone()), "Network settings updated."),
                Err(error) => say(&message, error),
            }
        }
        done(result);
    });
}

pub(super) fn settings() -> gtk::Box {
    let page = col(14);
    page.add_css_class("s-settings");
    let heading = col(10);
    heading.set_margin_top(5);
    heading.append(&label("CONNECTIONS", "s-eyebrow"));
    heading.append(&label("Network", "s-title"));
    heading.append(&description(
        "Connect to Wi-Fi or share your robot's network.",
        "s-muted",
    ));
    heading.set_margin_bottom(26);
    page.append(&heading);
    let body = col(14);
    body.connect_map(load);
    body.connect_unmap(clear);
    page.append(&body);
    page
}

fn load(body: &gtk::Box) {
    clear(body);
    body.set_sensitive(true);
    let checking = label("Checking connections…", "s-muted");
    body.append(&checking);
    let active = checking.downgrade();
    let page = body.downgrade();
    bridge::call(json!({"op":"network"}), move |response| {
        let Some(body) = page
            .upgrade()
            .filter(|b| b.is_mapped() && active.upgrade().is_some())
        else {
            return;
        };
        match response {
            Ok(net) => render(&body, Rc::new(net), ""),
            Err(e) => {
                clear(&body);
                body.append(&description(&e, "cn-feedback"));
                let retry = btn("Try again", "");
                click(&body, &retry, load);
                retry.set_halign(gtk::Align::Start);
                let header = row(8);
                header.append(&flex("Wi-Fi & Ethernet", "s-card-title"));
                header.append(&retry);
                let section = col(10);
                section.add_css_class("s-card");
                section.append(&header);
                for (icon, title) in [
                    ("network", "Wi-Fi"),
                    ("ethernet", "Ethernet"),
                    ("settings", "Saved connections & Wi-Fi radio"),
                ] {
                    let item = link(icon, title, "Status unavailable");
                    item.set_sensitive(false);
                    section.append(&item);
                }
                body.append(&section)
            }
        }
    })
}

fn address(net: &Value) -> &str {
    fallback(compact(text(&net["ip"])), "No address assigned")
}

fn device_status<'a>(net: &'a Value, kind: &str) -> &'a str {
    if kind == "wifi" {
        if net["hotspot"]["active"] == true {
            return "Broadcasting robot Wi-Fi";
        }
        if net["wifiEnabled"] == false {
            return "Wi-Fi is off";
        }
    }
    let Some(d) = items(&net["devices"]).iter().find(|v| v[1] == kind) else {
        return "Not connected";
    };
    if d[2] == "connected" {
        fallback(text(&d[3]), "Connected")
    } else {
        fallback(text(&d[2]), "Not connected")
    }
}

fn link(icon: &str, name: &str, status: &str) -> gtk::Button {
    let line = row(12);
    line.append(&glyph(icon, 22, SOFT));
    let info = col(4);
    info.append(&flex(name, "cn-strong"));
    if !status.is_empty() {
        info.append(&flex(status, "cn-detail"))
    }
    line.append(&info);
    line.append(&glyph("arrow", 20, MUTED));
    with_child(&line, "cn-connection")
}

fn render(body: &gtk::Box, net: Rc<Value>, message: &str) {
    clear(body);
    let feedback = alert();
    say(&feedback, message);
    body.append(&feedback);
    let card = col(10);
    card.add_css_class("s-card");
    let header = row(8);
    let copy = col(4);
    copy.append(&flex("Wi-Fi & Ethernet", "s-card-title"));
    copy.append(&flex(address(&net), "s-muted"));
    header.append(&copy);
    let details_button = btn("Network details", "");
    let n = net.clone();
    details_button.connect_clicked(move |_| modal("Network details", 640, details(&n).upcast()));
    header.append(&details_button);
    let refresh = with_child(&glyph("refresh", 20, "#f3ecdf"), "cn-refresh");
    refresh.update_property(&[gtk::accessible::Property::Label("Refresh connections")]);
    click(body, &refresh, move |root| {
        request(root, &feedback, json!({"op":"network"}), |root, n| {
            render(root, Rc::new(n), "Network status refreshed.")
        })
    });
    header.append(&refresh);
    card.append(&header);
    let wifi = link("network", "Wi-Fi", device_status(&net, "wifi"));
    click(body, &wifi, |root| {
        modal("Wi-Fi", 640, wifi::picker(Some(root.downgrade())).upcast());
    });
    card.append(&wifi);
    let eth = link("ethernet", "Ethernet", device_status(&net, "ethernet"));
    let saved = link("settings", "Saved connections & Wi-Fi radio", "");
    for (button, wired, title) in [
        (eth, true, "Ethernet"),
        (saved, false, "Manage connections"),
    ] {
        let n = net.clone();
        click(body, &button, move |root| {
            let content = col(10);
            Manager {
                page: root.downgrade(),
                net: n.clone(),
                wired,
            }
            .show(&content, None, "");
            modal(title, 640, content.upcast());
        });
        card.append(&button);
    }
    body.append(&card);
    hotspot(body, &net);
}

pub(super) fn details(net: &Value) -> gtk::Box {
    let panel = col(12);
    for adapter in items(&net["devices"]) {
        let kind = text(&adapter[1]);
        if !matches!(kind, "wifi" | "ethernet") {
            continue;
        }
        let wifi = kind == "wifi";
        let id = text(&adapter[0]);
        let address = &net["addresses"][id];
        let card = col(8);
        card.add_css_class("cn-adapter");
        let h = row(12);
        h.append(&glyph(if wifi { "network" } else { "ethernet" }, 20, SOFT));
        h.append(&label(if wifi { "Wi-Fi" } else { "Ethernet" }, "cn-strong"));
        h.append(&flex(&format!("{id} · {}", text(&adapter[2])), "cn-detail"));
        card.append(&h);
        let field = |name: &str, value: &str| {
            let r = row(8);
            let key = label(name, "cn-detail");
            key.set_width_chars(12);
            r.append(&key);
            let val = description(value, "cn-value");
            val.set_hexpand(true);
            val.set_xalign(1.);
            val.set_selectable(true);
            r.append(&val);
            card.append(&r)
        };
        for ip in items(&address["ips"]).iter().filter_map(Value::as_str) {
            field(if ip.contains(':') { "IPv6" } else { "IPv4" }, ip)
        }
        field(
            "MAC address",
            fallback(text(&address["mac"]), "Unavailable"),
        );
        panel.append(&card);
    }
    if panel.first_child().is_none() {
        panel.append(&label("No network adapters detected.", "muted"))
    }
    panel
}

fn switch(name: &str, active: bool) -> gtk::Switch {
    let s = gtk::Switch::new();
    s.set_valign(gtk::Align::Center);
    s.set_active(active);
    s.update_property(&[gtk::accessible::Property::Label(name)]);
    s
}

// Updating a dialog replaces its model atomically with the service's snapshot.
// The parent page receives the same snapshot when a mutation succeeds.
#[derive(Clone)]
struct Manager {
    page: Owner,
    net: Rc<Value>,
    wired: bool,
}
impl Manager {
    fn run(&self, panel: &gtk::Box, feedback: &gtk::Label, op: &str, name: &str) {
        let mut next = self.clone();
        dialog_request(
            Some(self.page.clone()),
            panel,
            feedback,
            json!({"op":op,"name":name}),
            move |root, data| {
                next.net = Rc::new(data);
                next.show(root, None, "Network settings updated.");
            },
        );
    }
    fn action(
        &self,
        panel: &gtk::Box,
        feedback: &gtk::Label,
        title: &str,
        op: &'static str,
        id: &str,
    ) -> gtk::Button {
        let b = btn(title, if op == "forget" { "danger" } else { "" });
        let (model, out, id) = (self.clone(), feedback.clone(), id.to_owned());
        click(panel, &b, move |root| model.run(root, &out, op, &id));
        b
    }
    fn show(&self, panel: &gtk::Box, forget: Option<&str>, message: &str) {
        clear(panel);
        let feedback = alert();
        say(&feedback, message);
        panel.append(&feedback);
        let net = &self.net;
        let active = net["hotspot"]["active"] == true;
        if !self.wired {
            let fields = row(10);
            fields.add_css_class("cn-control");
            fields.append(&flex("Wi-Fi radio", "cn-strong"));
            let radio = switch("Enable Wi-Fi", net["wifiEnabled"] == true);
            radio.set_sensitive(!active && net["wifiEnabled"].is_boolean());
            let (model, out, owner) = (self.clone(), feedback.clone(), panel.downgrade());
            radio.connect_state_set(move |s, on| {
                // Keep the displayed switch in sync with the service on failure.
                if on == s.state() {
                    return glib::Propagation::Stop;
                }
                s.set_active(!on);
                if let Some(root) = owner.upgrade() {
                    model.run(&root, &out, "radio", if on { "on" } else { "off" })
                }
                glib::Propagation::Stop
            });
            fields.append(&radio);
            panel.append(&fields)
        }
        let kind = if self.wired { "ethernet" } else { "wifi" };
        let mut found = false;
        for d in items(&net["devices"]).iter().filter(|v| v[1] == kind) {
            found = true;
            let id = text(&d[0]);
            let line = row(8);
            line.add_css_class("cn-control");
            line.append(&flex(
                &format!("{} · {}", fallback(text(&d[3]), id), text(&d[2])),
                "",
            ));
            if d[2] == "connected" {
                let disconnect = self.action(panel, &feedback, "Disconnect", "disconnect", id);
                disconnect.set_sensitive(self.wired || !active);
                line.append(&disconnect)
            } else if self.wired {
                line.append(&self.action(panel, &feedback, "Connect Ethernet", "ethernet", id))
            }
            panel.append(&line)
        }
        if self.wired {
            if !found {
                panel.append(&label("No Ethernet interface detected.", "muted"))
            }
            return;
        }
        panel.append(&label("Saved connections", "cn-strong"));
        if items(&net["saved"]).is_empty() {
            panel.append(&label("No saved connections.", "muted"))
        }
        for profile in items(&net["saved"]) {
            let id = text(&profile[0]);
            let title = text(&profile[1]);
            let line = row(8);
            line.add_css_class("cn-control");
            let model = self.clone();
            if forget == Some(id) {
                let question = description(&format!("Forget {title}?"), "");
                question.set_hexpand(true);
                line.append(&question);
                let cancel = btn("Cancel", "");
                click(panel, &cancel, move |root| model.show(root, None, ""));
                line.append(&cancel);
                line.append(&self.action(panel, &feedback, "Forget", "forget", id))
            } else {
                line.append(&flex(title, ""));
                line.append(&self.action(panel, &feedback, "Connect", "activate", id));
                let select = btn("Forget", "");
                let key = id.to_owned();
                click(panel, &select, move |root| model.show(root, Some(&key), ""));
                line.append(&select)
            }
            panel.append(&line)
        }
    }
}

fn valid_ap(ssid: &str, pass: &str, configured: bool) -> bool {
    !ssid.trim().is_empty()
        && ssid.len() <= 32
        && ((8..=63).contains(&pass.chars().count()) || (pass.is_empty() && configured))
}
fn hotspot(body: &gtk::Box, net: &Value) {
    let ap = &net["hotspot"];
    let active = ap["active"] == true;
    let known = ap.is_object();
    let configured = ap["configured"] == true;
    let card = col(10);
    card.add_css_class("s-card");
    card.append(&label("Robot Wi-Fi Router", "s-card-title"));
    card.append(&description("Broadcast a private Wi-Fi network for nearby controllers. This temporarily replaces the robot's current Wi-Fi connection.","s-muted"));
    let toggle = row(10);
    toggle.add_css_class("cn-control");
    let copy = col(4);
    copy.append(&flex("Broadcast Robot Wi-Fi", "cn-strong"));
    let status = if !known {
        "Status unavailable".into()
    } else if active {
        format!(
            "On — broadcasting {}",
            fallback(text(&ap["ssid"]), "robot Wi-Fi")
        )
    } else {
        "Off — using normal Wi-Fi".into()
    };
    copy.append(&flex(&status, "s-muted"));
    toggle.append(&copy);
    let broadcast = switch("Broadcast Robot Wi-Fi", active);
    toggle.append(&broadcast);
    card.append(&toggle);
    if active {
        card.append(&description(
            &format!(
                "Robot address: {}. Join this network, then use local discovery.",
                address(net)
            ),
            "cn-feedback",
        ))
    }
    let name = entry("Robot Network Name (SSID)", false);
    name.set_max_length(32);
    name.set_text(fallback(text(&ap["savedSSID"]), "Sourccey"));
    card.append(&label("Robot Network Name (SSID)", "cn-caption"));
    card.append(&name);
    card.append(&label("Robot Network Password", "cn-caption"));
    let pass = entry("Robot Network Password", true);
    pass.set_max_length(63);
    pass.set_placeholder_text(Some(if configured {
        "Saved — enter a replacement or show the saved password"
    } else {
        "8–63 characters"
    }));
    let feedback = alert();
    let fields = row(10);
    fields.append(&pass);
    let reveal = btn("Show", "");
    reveal.set_focus_on_click(false);
    secret_visibility(&pass, &reveal, false, "robot network password");
    let (e, button, out) = (pass.clone(), reveal.downgrade(), feedback.clone());
    click(body, &reveal, move |root| {
        let Some(b) = button.upgrade() else { return };
        if configured && e.text().is_empty() && !gtk::prelude::EntryExt::is_visible(&e) {
            let (e, b) = (e.downgrade(), b.downgrade());
            request(root, &out, json!({"op":"hotspotSecret"}), move |_, data| {
                if let (Some(e), Some(b)) = (e.upgrade(), b.upgrade()) {
                    e.set_text(text(&data["password"]));
                    secret_visibility(&e, &b, true, "robot network password");
                }
            });
        } else {
            secret_visibility(
                &e,
                &b,
                !gtk::prelude::EntryExt::is_visible(&e),
                "robot network password",
            );
        }
    });
    fields.append(&reveal);
    card.append(&fields);
    card.append(&feedback);
    let save = btn("Save Credentials", "cn-save");
    save.set_halign(gtk::Align::Start);
    card.append(&save);
    let update = {
        let (n, p, s, b) = (
            name.downgrade(),
            pass.downgrade(),
            save.downgrade(),
            broadcast.downgrade(),
        );
        move |_: &gtk::Entry| {
            if let (Some(n), Some(p), Some(s), Some(b)) =
                (n.upgrade(), p.upgrade(), s.upgrade(), b.upgrade())
            {
                let valid = valid_ap(&n.text(), &p.text(), configured);
                s.set_sensitive(valid);
                b.set_sensitive(known && (active || valid));
            }
        }
    };
    update(&name);
    name.connect_changed(update.clone());
    pass.connect_changed(update);
    let owner = body.downgrade();
    let apply = move |op: &str| {
        let Some(page) = owner.upgrade() else { return };
        let payload = if op == "wifiMode" {
            json!({"op":op})
        } else {
            json!({"op":op,"name":name.text().as_str(),"password":pass.text().as_str()})
        };
        let note = if op == "saveHotspot" {
            "Robot network credentials saved."
        } else {
            "Network settings updated."
        };
        request(&page, &feedback, payload, move |root, n| {
            render(root, Rc::new(n), note)
        })
    };
    let save_action = apply.clone();
    save.connect_clicked(move |_| save_action("saveHotspot"));
    broadcast.connect_state_set(move |s, on| {
        if on == active {
            return glib::Propagation::Stop;
        }
        s.set_active(active);
        apply(if on { "hotspot" } else { "wifiMode" });
        glib::Propagation::Stop
    });
    body.append(&card);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn robot_network_requires_new_or_saved_credentials() {
        assert!(valid_ap("Robot", "", true));
        assert!(!valid_ap("Robot", "", false));
        assert!(!valid_ap("Robot", "1234567", true));
        assert!(valid_ap("Robot", "12345678", false));
        assert!(!valid_ap("Robot", "éééé", false));
        assert!(!valid_ap("   ", "12345678", false));
        assert!(!valid_ap(&"é".repeat(17), "12345678", false));
        assert!(!valid_ap("Robot", &"x".repeat(64), false));
    }
    #[test]
    fn broadcasting_takes_priority_over_a_saved_profile() {
        let mut net = json!({"devices":[["wlan0","wifi","connected","Home"],["eth0","ethernet","connected","Cable"]]});
        assert_eq!(device_status(&net, "wifi"), "Home");
        net["wifiEnabled"] = json!(false);
        assert_eq!(device_status(&net, "wifi"), "Wi-Fi is off");
        net["hotspot"] = json!({"active":true});
        assert_eq!(device_status(&net, "wifi"), "Broadcasting robot Wi-Fi");
        assert_eq!(device_status(&net, "ethernet"), "Cable");
    }
}
