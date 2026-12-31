//! Shared Wi-Fi picker for the header, Home and Network settings.
use super::*;
use std::{cmp::Reverse, collections::BTreeMap};
type Notify = Option<network::Owner>;

struct Scan<'a> {
    current: &'a str,
    active: Option<&'a Value>,
    nearby: Vec<&'a Value>,
}
fn signal(row: &Value) -> Option<u8> {
    text(&row[1]).parse().ok()
}
fn security(row: &Value) -> &str {
    match text(&row[2]) {
        "" | "--" => "Open",
        other => other,
    }
}
fn info(row: &Value) -> String {
    let name = security(row);
    signal(row)
        .map(|v| format!("{name} · {v}% signal"))
        .unwrap_or_else(|| name.into())
}
fn scan(net: &Value) -> Scan<'_> {
    let profile = items(&net["devices"])
        .iter()
        .find(|d| d[1] == "wifi" && d[2] == "connected")
        .map(|d| text(&d[3]))
        .unwrap_or("");
    let list = items(&net["wifi"]);
    // IN-USE is authoritative. Only legacy three-field rows need the
    // fallback: the saved profile need not have the same name as its SSID.
    let active = list.iter().find(|d| d[3] == "*").or_else(|| {
        list.iter()
            .find(|d| items(d).len() == 3 && !profile.is_empty() && d[0] == profile)
    });
    let current = active
        .map(|d| text(&d[0]))
        .filter(|s| !s.is_empty())
        .unwrap_or(profile);
    let mut strongest = BTreeMap::new();
    for row in list {
        let ssid = text(&row[0]);
        if ssid.is_empty() || ssid == current {
            continue;
        }
        let cached = strongest.entry(ssid).or_insert(row);
        if signal(row) > signal(cached) {
            *cached = row
        }
    }
    let mut nearby = strongest.into_values().collect::<Vec<_>>();
    nearby.sort_by_key(|v| Reverse(signal(v)));
    Scan {
        current,
        active,
        nearby,
    }
}

pub(super) fn picker(notify: Notify) -> gtk::Box {
    let root = col(8);
    root.add_css_class("cn-picker");
    root.connect_map(move |root| refresh(root, notify.clone(), ScanRequest::Initial));
    root.connect_unmap(clear);
    root
}

#[derive(Clone, Copy)]
enum ScanRequest {
    Initial,
    Refresh,
    Enable,
}
fn refresh(root: &gtk::Box, notify: Notify, request: ScanRequest) {
    clear(root);
    root.set_sensitive(true);
    let spinner = gtk::Spinner::new();
    spinner.start();
    let loading = row(10);
    loading.set_height_request(120);
    loading.set_halign(gtk::Align::Center);
    loading.append(&spinner);
    loading.append(&label("Scanning for Wi-Fi…", "cn-loading"));
    root.append(&loading);
    let weak = root.downgrade();
    let pending = loading.downgrade();
    let input = if matches!(request, ScanRequest::Enable) {
        json!({"op":"radio","name":"on"})
    } else {
        json!({"op":"network"})
    };
    // Merely opening the picker must not discard hotspot edits on Settings.
    let page = if matches!(request, ScanRequest::Initial) {
        None
    } else {
        notify.clone()
    };
    network::dispatch(page, input, move |result| {
        let Some(root) = weak
            .upgrade()
            .filter(|w| w.is_mapped() && pending.upgrade().is_some())
        else {
            return;
        };
        match result {
            Ok(net) => {
                list(&root, Rc::new(net), notify);
            }
            Err(error) => {
                clear(&root);
                root.append(&description(&error, "cn-feedback"));
                let b = btn("Try again", "");
                click(&root, &b, move |root| {
                    refresh(root, notify.clone(), request)
                });
                root.append(&b);
            }
        }
    })
}

fn summary(net: &Value, scan: &Scan) -> gtk::Button {
    let wired = items(&net["devices"])
        .iter()
        .any(|d| d[1] == "ethernet" && d[2] == "connected");
    let hotspot = net["hotspot"]["active"] == true;
    let title = if hotspot {
        fallback(text(&net["hotspot"]["ssid"]), "Robot hotspot")
    } else if !scan.current.is_empty() {
        scan.current
    } else if wired {
        "Ethernet"
    } else if net["wifiEnabled"] == false {
        "Wi-Fi is off"
    } else {
        "Wi-Fi disconnected"
    };
    let wrap = row(12);
    wrap.append(&glyph(
        if wired && scan.current.is_empty() && !hotspot {
            "ethernet"
        } else {
            "network"
        },
        20,
        "#f3ecdf",
    ));
    let lines = col(3);
    lines.append(&flex(title, "cn-strong"));
    let details = [
        scan.active.map(info).unwrap_or_default(),
        compact(text(&net["ip"])).into(),
    ]
    .into_iter()
    .filter(|v| !v.is_empty())
    .collect::<Vec<_>>()
    .join(" · ");
    if !details.is_empty() {
        lines.append(&flex(&details, "cn-detail"))
    }
    wrap.append(&lines);
    if hotspot {
        wrap.append(&label("Broadcasting", "cn-online"))
    } else if !scan.current.is_empty() || wired {
        wrap.append(&glyph("check", 18, "#34d399"));
        wrap.append(&label("Connected", "cn-online"));
    }
    wrap.append(&glyph("arrow", 20, "#f3ecdf"));
    let button = with_child(&wrap, "cn-current");
    button.update_property(&[gtk::accessible::Property::Label("View network details")]);
    button
}

fn list(root: &gtk::Box, net: Rc<Value>, notify: Notify) {
    clear(root);
    let scan = scan(&net);
    let current = summary(&net, &scan);
    {
        let n = net.clone();
        let notify = notify.clone();
        click(root, &current, move |root| {
            clear(root);
            let heading = row(12);
            let back = btn("Back", "");
            let (n2, cb) = (n.clone(), notify.clone());
            click(root, &back, move |root| list(root, n2.clone(), cb.clone()));
            heading.append(&back);
            heading.append(&label("Network details", "cn-subtitle"));
            root.append(&heading);
            root.append(&network::details(&n));
        })
    }
    root.append(&current);
    let hotspot = net["hotspot"]["active"] == true;
    let off = net["wifiEnabled"] == false;
    if hotspot {
        root.append(&description(
            "Turn off the robot hotspot in network settings to join Wi-Fi.",
            "muted",
        ))
    } else if off {
        let turn = btn("Turn on Wi-Fi", "");
        let cb = notify.clone();
        click(root, &turn, move |root| {
            refresh(root, cb.clone(), ScanRequest::Enable)
        });
        root.append(&turn)
    } else {
        let heading = row(12);
        heading.append(&flex(
            &format!("Available networks ({})", scan.nearby.len()),
            "cn-subtitle",
        ));
        let action = row(8);
        action.append(&glyph("refresh", 20, SOFT));
        action.append(&label("Refresh", ""));
        let reload = with_child(&action, "cn-link");
        let cb = notify.clone();
        click(root, &reload, move |root| {
            refresh(root, cb.clone(), ScanRequest::Refresh)
        });
        heading.append(&reload);
        root.append(&heading);
        let stack = col(0);
        let viewport = gtk::ScrolledWindow::builder()
            .accessible_role(gtk::AccessibleRole::Region)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::Automatic)
            .propagate_natural_height(true)
            .max_content_height(if crate::compact() { 125 } else { 225 })
            .child(&stack)
            .build();
        viewport.add_css_class("cn-list");
        viewport.update_property(&[gtk::accessible::Property::Label("Available networks")]);
        if scan.nearby.is_empty() {
            stack.append(&label("No other networks found.", "muted"))
        }
        for ap in scan.nearby {
            let item = row(12);
            item.append(&glyph("network", 20, MUTED));
            item.append(&flex(text(&ap[0]), "cn-ssid"));
            item.append(&label(&info(ap), "cn-detail"));
            item.append(&glyph("arrow", 20, MUTED));
            let button = with_child(&item, "cn-ap");
            let (n, cb, ap) = (net.clone(), notify.clone(), ap.clone());
            click(root, &button, move |root| {
                join(root, n.clone(), cb.clone(), Some(&ap))
            });
            stack.append(&button)
        }
        root.append(&viewport);
    }
    let footer = row(8);
    if !hotspot && !off {
        let other = btn("Other network", "cn-link");
        let cb = notify.clone();
        click(root, &other, move |root| {
            join(root, net.clone(), cb.clone(), None)
        });
        footer.append(&other)
    }
    if notify.is_none() {
        let gap = col(0);
        gap.set_hexpand(true);
        footer.append(&gap);
        let link = row(6);
        link.append(&label("All network settings", "muted"));
        link.append(&glyph("arrow", 18, MUTED));
        let all = with_child(&link, "cn-link");
        all.connect_clicked(|_| navigate("network"));
        footer.append(&all)
    }
    if footer.first_child().is_some() {
        root.append(&footer)
    }
}

fn join(root: &gtk::Box, net: Rc<Value>, notify: Notify, chosen: Option<&Value>) {
    clear(root);
    let header = row(12);
    let back = btn("Back", "");
    let cb = notify.clone();
    click(root, &back, move |root| list(root, net.clone(), cb.clone()));
    header.append(&back);
    header.append(&flex(
        chosen.map(|v| text(&v[0])).unwrap_or("Other network"),
        "cn-strong",
    ));
    if let Some(ap) = chosen {
        header.append(&label(security(ap), "cn-detail"))
    }
    root.append(&header);
    let name = entry("Network name", false);
    if let Some(ap) = chosen {
        name.set_text(text(&ap[0]))
    } else {
        name.set_max_length(32);
        root.append(&label("Network name", "cn-caption"));
        root.append(&name)
    }
    let secret = entry("Network password", true);
    let show_password = chosen.is_none_or(|v| security(v) != "Open");
    if show_password {
        root.append(&label("Network password", "cn-caption"));
        let actions = row(8);
        actions.append(&secret);
        let show = btn("Show", "");
        show.set_focus_on_click(false);
        secret_visibility(&secret, &show, false, "network password");
        let password = secret.clone();
        show.connect_clicked(move |b| {
            secret_visibility(
                &password,
                b,
                !gtk::prelude::EntryExt::is_visible(&password),
                "network password",
            )
        });
        actions.append(&show);
        root.append(&actions);
    }
    let feedback = alert();
    root.append(&feedback);
    let submit = btn("Join network", "primary");
    submit.set_sensitive(!name.text().is_empty() && name.text().len() <= 32);
    let button = submit.downgrade();
    name.connect_changed(move |e| {
        if let Some(b) = button.upgrade() {
            b.set_sensitive(!e.text().is_empty() && e.text().len() <= 32)
        }
    });
    let button = submit.downgrade();
    secret.connect_activate(move |_| {
        if let Some(b) = button.upgrade().filter(|b| b.is_sensitive()) {
            b.emit_clicked()
        }
    });
    click(root, &submit, move |root| {
        if !root.is_sensitive() {
            return;
        }
        let payload =
            json!({"op":"join","name":name.text().as_str(),"password":secret.text().as_str()});
        say(&feedback, "Connecting…");
        root.set_sensitive(false);
        let owner = root.downgrade();
        let cb = notify.clone();
        let feedback = feedback.downgrade();
        let password = secret.downgrade();
        network::dispatch(cb.clone(), payload, move |result| {
            let Some(root) = owner
                .upgrade()
                .filter(|w| w.is_mapped() && feedback.upgrade().is_some())
            else {
                return;
            };
            root.set_sensitive(true);
            match result {
                Ok(net) => {
                    if let Some(e) = password.upgrade() {
                        e.set_text("")
                    }
                    list(&root, Rc::new(net), cb);
                }
                Err(error) => {
                    if let Some(f) = feedback.upgrade() {
                        say(&f, &error)
                    }
                }
            }
        })
    });
    root.append(&submit);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn active_is_in_use_not_strongest_or_profile_name() {
        let net = json!({"devices":[["wlan0","wifi","connected","Auto home"]],
            "wifi":[["Home","78","WPA2","*"],["Home","90","WPA2",""],["Workshop","15","WPA2",""],["Workshop","82","WPA2",""],["Guest","85","",""],["","92","WPA2",""]]});
        let scan = scan(&net);
        assert_eq!(scan.current, "Home");
        assert_eq!(info(scan.active.unwrap()), "WPA2 · 78% signal");
        assert_eq!(scan.nearby.len(), 2);
        assert_eq!(scan.nearby[0][0], "Guest");
        assert_eq!(security(scan.nearby[0]), "Open");
        assert_eq!(signal(scan.nearby[1]), Some(82))
    }
    #[test]
    fn only_legacy_scans_use_saved_name_for_active_info() {
        let mut net = json!({"devices":[["wlan0","wifi","connected","Workshop"]],"wifi":[["Workshop","17","--"]]});
        assert!(scan(&net).active.is_some());
        net["wifi"][0] = json!(["Workshop", "17", "--", ""]);
        assert!(scan(&net).active.is_none())
    }
}
