use super::*;

pub(super) fn build(page: &gtk::Box, expanded: bool) {
    if expanded {
        maintenance(page, true)
    }
    environment(page);
    if !expanded {
        maintenance(page, false)
    }
}

struct Environment {
    choices: gtk::Box,
    local: gtk::Box,
    api: gtk::Entry,
    portal: gtk::Entry,
    api_url: gtk::Label,
    portal_url: gtk::Label,
    save: gtk::Button,
    notice: gtk::Label,
    current: RefCell<String>,
    options: Vec<(&'static str, gtk::Button)>,
}
impl Environment {
    fn select(&self, selected: &str) {
        self.local.set_visible(selected == "local");
        for (key, b) in &self.options {
            if *key == selected {
                b.add_css_class("s-selected")
            } else {
                b.remove_css_class("s-selected")
            }
        }
    }
    fn request(self: Rc<Self>, name: &str) {
        let initial = name.is_empty();
        self.choices.set_sensitive(false);
        self.local.set_sensitive(false);
        set(&self.notice, "");
        let request = match name {
            "" => json!({"op":"environmentStatus"}),
            "local" => {
                json!({"op":"environment","name":"local","api":self.api.text().as_str(),"portal":self.portal.text().as_str()})
            }
            _ => json!({"op":"environment","name":name}),
        };
        let weak = Rc::downgrade(&self);
        call(request, move |reply| {
            let Some(m) = weak.upgrade() else { return };
            match reply {
                Ok(v) => {
                    m.current.replace(value(&v, "environment").into());
                    m.select(&m.current.borrow());
                    if initial {
                        m.api.set_text(value(&v, "customApi"));
                        m.portal.set_text(value(&v, "customPortal"));
                    } else {
                        set(
                            &m.notice,
                            "Environment saved. Restart observations to use the new environment.",
                        )
                    }
                    m.api_url
                        .set_text(v["api"].as_str().unwrap_or("Unavailable"));
                    m.portal_url
                        .set_text(v["portal"].as_str().unwrap_or("Unavailable"));
                }
                Err(e) => set(&m.notice, &e),
            }
            m.choices.set_sensitive(!m.current.borrow().is_empty());
            m.local.set_sensitive(true)
        })
    }
}
fn environment(page: &gtk::Box) {
    let panel=card("Environment","The selected environment controls cloud registration, API calls and WebSocket connections.");
    let choices = row(8);
    choices.set_homogeneous(true);
    panel.append(&choices);
    let local = column(8);
    panel.append(&local);
    local.set_visible(false);
    let mut options = Vec::new();
    for (key, name, help) in [
        (
            "production",
            "Production",
            "Connect this kiosk to the live Vulcan environment.",
        ),
        (
            "staging",
            "Staging",
            "Use staging for pre-release validation.",
        ),
        (
            "local",
            "Local / Custom",
            "Use your own development or custom host.",
        ),
    ] {
        let b = button("", "s-choice");
        let body = column(5);
        body.set_valign(Align::Start);
        body.append(&text(name, "s-item-title"));
        body.append(&text(help, "s-small"));
        b.set_child(Some(&body));
        choices.append(&b);
        options.push((key, b))
    }
    let m = Rc::new(Environment {
        choices,
        local,
        options,
        api: field("Local API URL", false),
        portal: field("Local Portal URL", false),
        api_url: readout(&panel, "API URL"),
        portal_url: readout(&panel, "Portal URL"),
        notice: feedback(),
        save: button("Save environment", "primary"),
        current: RefCell::new(String::new()),
    });
    for (title, entry) in [("Local Portal URL", &m.portal), ("Local API URL", &m.api)] {
        m.local.append(&text(title, "s-field-title"));
        m.local.append(entry);
        entry.set_placeholder_text(Some("https://your-vulcan-host"));
        let weak = Rc::downgrade(&m);
        entry.connect_changed(move |_| {
            if let Some(m) = weak.upgrade() {
                m.save
                    .set_sensitive(!m.api.text().is_empty() && !m.portal.text().is_empty())
            }
        });
    }
    m.local.append(&text("Use HTTPS for hosted servers, or HTTP on a private LAN for local development. The API host must serve the matching actions, observations and events routes.","s-small"));
    m.local.append(&m.save);
    m.save.set_sensitive(false);
    panel.append(&m.notice);
    page.append(&panel);
    for &(key, ref b) in &m.options {
        click(b, &m, move |m| {
            if key == "local" {
                m.select(key)
            } else {
                m.request(key)
            }
        })
    }
    click(&m.save, &m, |m| m.request("local"));
    m.clone().request("");
    retain(&panel, m);
}

fn native(v: &Value) -> bool {
    v["runtime"]["implementation"] == "native"
}
fn available(v: &Value, op: &str) -> bool {
    if v["protocol"] != 1 || value(v, "epoch").is_empty() || v["stopping"] == true {
        return false;
    }
    let idle = v["mode"] == "idle";
    let running = v["maintenance"]["result"] == "running";
    let c = &v["sample"]["control"];
    match op {
        "disarm" => native(v) && v["mode"] == "remote",
        "observe" => !native(v) && idle && !running,
        "stop" => !native(v) && !idle && !running,
        "untorque" if native(v) => {
            v["mode"] == "observe"
                && c["actions_enabled"] == false
                && (c["owner"].is_null() || c["owner"] == "")
                && (c["drivers"].is_null()
                    || c["drivers"].as_object().is_some_and(|d| d.is_empty()))
                && !running
                && v["untorque_available"] == true
        }
        "untorque" => idle && !running,
        _ => false,
    }
}
fn status(v: &Value) -> &str {
    let actions = &v["sample"]["control"]["actions_enabled"];
    if v.is_null() {
        "Runtime not connected"
    } else if v["protocol"] != 1 {
        "Runtime update required"
    } else if v["stopping"] == true {
        v["message"].as_str().unwrap_or("Stopping")
    } else if v["maintenance"]["result"] == "running" {
        value(&v["maintenance"], "stage")
    } else {
        match value(v, "mode") {
            "idle" => "Standing by",
            "observe" if native(v) && *actions != false => "Waiting for observations",
            "observe" => "Observations only · actions disabled",
            "disarming" => "Disabling actions",
            "remote" if native(v) && *actions != true => "Waiting for action confirmation",
            "local" => "Local drive ready",
            "remote" => "Workstation ready",
            _ => value(v, "message"),
        }
    }
}
struct Maintenance {
    snapshot: RefCell<Value>,
    pending: Cell<bool>,
    state: gtk::Label,
    host: gtk::Label,
    arms: gtk::Label,
    job: gtk::Label,
    notice: gtk::Label,
    error: gtk::Label,
    actions: [(&'static str, gtk::Button); 4],
    confirm: RefCell<Option<(String, glib::WeakRef<gtk::Button>)>>,
}
impl Maintenance {
    fn render(&self, v: Value) {
        let native = native(&v);
        set(&self.state, status(&v));
        set(
            &self.host,
            if native {
                "The native host keeps cameras and sensors available while actions are off."
            } else if v.is_null() {
                ""
            } else {
                "Start observations to monitor hardware with motor actions off. Stop the host before releasing torque or repairing the runtime."
            },
        );
        set(
            &self.arms,
            if native {
                "Disable actions and support both arms before releasing torque."
            } else {
                "Stop the host and support both arms before releasing torque."
            },
        );
        let job = &v["maintenance"];
        set(
            &self.job,
            if native && job["job"] == "untorque" {
                if job["result"] == "passed" {
                    "Arm torque released."
                } else {
                    job["error"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .unwrap_or(value(job, "stage"))
                }
            } else {
                ""
            },
        );
        set(
            &self.notice,
            if native
                && v["mode"] == "observe"
                && v["sample"]["control"]["actions_enabled"] == false
                && !available(&v, "untorque")
            {
                "Motor maintenance is unavailable. Check the host settings and hardware."
            } else {
                ""
            },
        );
        for &(op, ref b) in &self.actions {
            b.set_visible(match op {
                "untorque" => true,
                "disarm" => native,
                "observe" | "stop" => !v.is_null() && !native,
                _ => false,
            });
            b.set_sensitive(!self.pending.get() && available(&v, op))
        }
        if let Some((epoch, confirm)) = &*self.confirm.borrow() {
            if let Some(b) = confirm.upgrade() {
                if value(&v, "epoch") != epoch || !available(&v, "untorque") {
                    b.set_sensitive(false)
                }
            }
        }
        self.snapshot.replace(v);
    }
    fn run(self: Rc<Self>, op: &'static str, epoch: String) {
        if self.pending.get()
            || !available(&self.snapshot.borrow(), op)
            || value(&self.snapshot.borrow(), "epoch") != epoch
        {
            return;
        }
        self.pending.set(true);
        set(&self.error, "");
        for (_, b) in &self.actions {
            b.set_sensitive(false)
        }
        let weak = Rc::downgrade(&self);
        call(json!({"op":op,"confirmed":true,"epoch":epoch}), move |r| {
            let Some(m) = weak.upgrade() else { return };
            m.pending.set(false);
            m.render(Value::Null);
            if let Err(e) = r {
                set(&m.error, &e)
            }
        });
    }
    fn select(self: Rc<Self>, op: &'static str) {
        if !available(&self.snapshot.borrow(), op) || self.pending.get() {
            return;
        }
        let epoch = value(&self.snapshot.borrow(), "epoch").to_owned();
        if op != "untorque" {
            self.run(op, epoch);
            return;
        }
        let panel = column(14);
        panel.append(&text(
            "Support both arms before releasing torque. They may drop.",
            "s-muted",
        ));
        let actions = row(8);
        actions.append(&jump("Cancel", "close"));
        let confirm = button("Confirm", "primary");
        actions.append(&confirm);
        panel.append(&actions);
        self.confirm
            .replace(Some((epoch.clone(), confirm.downgrade())));
        click(&confirm, &self, move |m| {
            let valid = m.confirm.borrow().as_ref().is_some_and(|(old, b)| {
                old == &epoch && b.upgrade().is_some_and(|b| b.is_sensitive())
            });
            if valid {
                m.confirm.replace(None);
                navigate("close");
                m.run(op, epoch.clone())
            }
        });
        modal("Release arm torque", 480, panel.upcast())
    }
}
fn maintenance(page: &gtk::Box, expanded: bool) {
    let panel = card("", "");
    let expand = gtk::Expander::new(Some("Robot maintenance"));
    let body = column(12);
    expand.set_child(Some(&body));
    panel.append(&expand);
    page.append(&panel);
    let m = Rc::new(Maintenance {
        snapshot: RefCell::new(Value::Null),
        pending: Cell::new(false),
        state: text("Checking robot…", "s-feedback"),
        host: text("", "s-muted"),
        arms: text("", "s-muted"),
        job: feedback(),
        notice: feedback(),
        error: feedback(),
        actions: [
            ("disarm", button("Stop Robot", "")),
            ("observe", button("Start observations only", "")),
            ("stop", button("Stop robot host", "")),
            ("untorque", button("Release arm torque", "")),
        ],
        confirm: RefCell::new(None),
    });
    body.append(&text("Cameras and sensors", "s-card-title"));
    body.append(&m.state);
    body.append(&m.host);
    let line = row(8);
    for &(op, ref b) in &m.actions {
        if op != "untorque" {
            line.append(b)
        }
        b.set_sensitive(false);
        click(b, &m, move |m| m.select(op));
    }
    body.append(&line);
    body.append(&text("Arm calibration and torque", "s-card-title"));
    body.append(&m.arms);
    let saved = gtk::Expander::new(Some("Saved calibration status"));
    let details = column(8);
    details.append(&text(
        "These results check saved files. The robot checks motors when you enable actions.",
        "s-small",
    ));
    let left = readout(&details, "Left arm");
    let right = readout(&details, "Right arm");
    saved.set_child(Some(&details));
    body.append(&saved);
    let guide = row(8);
    guide.append(&jump("Calibration guide", "calibrate"));
    guide.append(&m.actions[3].1);
    body.append(&guide);
    body.append(&m.job);
    body.append(&m.notice);
    body.append(&m.error);
    expand.set_expanded(expanded);
    // A new poll per expansion avoids carrying stale state through a collapse.
    let weak = Rc::downgrade(&m);
    body.connect_unmap(move |_| {
        if let Some(m) = weak.upgrade() {
            m.render(Value::Null)
        }
    });
    let weak = Rc::downgrade(&m);
    poll(&body, 500, json!({"op":"status"}), move |r| {
        if let Some(m) = weak.upgrade() {
            m.render(r.unwrap_or_default())
        }
    });
    poll(&body, 15000, json!({"op":"calibration"}), move |r| {
        let v = r.unwrap_or_default();
        for (key, label) in [("left", &left), ("right", &right)] {
            set(
                label,
                match v[key]["saved"].as_bool() {
                    Some(true) => "Calibration saved",
                    Some(false) => "Missing or incomplete calibration",
                    _ => "Unavailable",
                },
            )
        }
    });
    retain(&panel, m)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn torque_interlocks() {
        let v = json!({"protocol":1,"epoch":"test","runtime":{"implementation":"native"},"mode":"observe","untorque_available":true,"sample":{"control":{"actions_enabled":false}}});
        assert!(available(&v, "untorque"));
        for (key, unsafe_value) in [
            ("epoch", json!("")),
            ("stopping", json!(true)),
            ("untorque_available", json!(false)),
            ("mode", json!("remote")),
            ("maintenance", json!({"result":"running"})),
        ] {
            let mut changed = v.clone();
            changed[key] = unsafe_value;
            assert!(!available(&changed, "untorque"))
        }
        for (key, unsafe_value) in [
            ("owner", json!("operator")),
            ("drivers", json!({"a":1})),
            ("actions_enabled", Value::Null),
        ] {
            let mut changed = v.clone();
            changed["sample"]["control"][key] = unsafe_value;
            assert!(!available(&changed, "untorque"))
        }
    }
}
