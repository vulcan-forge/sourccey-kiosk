use super::*;
use std::time::{Duration, Instant};

pub fn busy(state: &str) -> bool {
    matches!(
        state,
        "preparing"
            | "checking"
            | "building"
            | "downloading"
            | "verifying"
            | "installing"
            | "repairing_runtime"
            | "restarting"
    )
}
pub fn stage_label(state: &str) -> &'static str {
    match state {
        "preparing" => "Preparing setup",
        "checking" => "Checking releases",
        "building" => "Building from source",
        "downloading" => "Downloading release",
        "verifying" => "Verifying package",
        "installing" => "Installing kiosk",
        "repairing_runtime" => "Installing robot runtime",
        "restarting" => "Restarting kiosk",
        "ready" => "Ready to install",
        "installed" => "Update installed",
        "runtime_installed" => "Runtime installed",
        "up_to_date" => "Up to date",
        "error" => "Update needs attention",
        "interrupted" => "Update interrupted",
        "rolled_back" => "Previous version restored",
        "preview" => "Robot updates",
        "unavailable" => "No release available",
        "unconfigured" => "Updates not configured",
        _ => "Software updates",
    }
}
fn ready(v: &Value) -> &str {
    match value(v, "state") {
        "ready" => value(v, "version"),
        "runtime_installed" => value(v, "ready_version"),
        _ => "",
    }
}
pub fn stable_update(v: &Value) -> bool {
    let mut parts = ready(v).split('.');
    (0..3).all(|_| {
        parts
            .next()
            .is_some_and(|s| !s.is_empty() && s.bytes().all(|n| n.is_ascii_digit()))
    }) && parts.next().is_none()
}
fn latest(v: &Value) -> String {
    match v["stable_check"].get("version") {
        Some(Value::String(s)) if !s.is_empty() => format!("v{s}"),
        Some(Value::Null) => "No stable release yet".into(),
        _ if v["state"] == "unavailable" => "No stable release yet".into(),
        _ if stable_update(v) => format!("v{}", ready(v)),
        _ if v["state"] == "checking" => "Checking…".into(),
        _ => "Not checked".into(),
    }
}
fn progress(v: &Value) -> gtk::Box {
    let panel = card("", "");
    panel.add_css_class("progress-card");
    panel.set_spacing(18);
    let state = value(v, "state");
    let failed = matches!(state, "error" | "interrupted" | "rolled_back");
    let complete = matches!(state, "installed" | "runtime_installed" | "up_to_date");
    let runtime = v["source"] == "runtime";
    let build = v["source"] == "build";
    let head = row(12);
    if busy(state) {
        let spinner = gtk::Spinner::new();
        spinner.start();
        spinner.set_size_request(26, 26);
        head.append(&spinner);
    } else {
        head.append(&badge(
            if failed {
                "tools"
            } else if complete {
                "check"
            } else {
                "refresh"
            },
            if complete { "#6ee7b7" } else { "#fdba74" },
        ))
    }
    let name = column(5);
    name.append(&text(
        if runtime {
            "ROBOT RUNTIME"
        } else if build {
            "SOURCE BUILD"
        } else {
            "RELEASE DOWNLOAD"
        },
        "s-eyebrow",
    ));
    name.append(&text(
        if v["restart_required"] == true {
            "Restart to finish"
        } else {
            stage_label(state)
        },
        "s-card-title",
    ));
    head.append(&name);
    if let Some(version) = v["version"].as_str() {
        let label = text(&format!("v{version}"), "s-readout");
        label.set_hexpand(false);
        head.append(&label);
    }
    panel.append(&head);
    if let Some(s) = v["message"].as_str() {
        panel.append(&text(s, "s-muted"))
    }
    if busy(state) {
        let bar = gtk::ProgressBar::new();
        if let Some((count, total)) = v["completed_bytes"]
            .as_f64()
            .zip(v["total_bytes"].as_f64())
            .filter(|(_, n)| state == "downloading" && *n > 0.)
        {
            let ratio = (count / total).clamp(0., 1.);
            bar.set_fraction(ratio);
            bar.set_show_text(true);
            bar.set_text(Some(&format!(
                "{:.1} of {:.1} MB    {:.0}%",
                count / 1048576.,
                total / 1048576.,
                ratio * 100.
            )));
        } else {
            bar.pulse();
            let weak = bar.downgrade();
            glib::timeout_add_local(Duration::from_millis(120), move || {
                let Some(b) = weak.upgrade() else {
                    return glib::ControlFlow::Break;
                };
                if b.is_mapped() {
                    b.pulse()
                }
                glib::ControlFlow::Continue
            });
        }
        panel.append(&bar);
    }
    if busy(state) || failed || (complete && state != "up_to_date") || state == "ready" {
        let mut steps = if runtime {
            vec![
                ("repairing_runtime", "Robot runtime"),
                ("runtime_installed", "Ready"),
            ]
        } else {
            vec![
                ("preparing", "Prepare"),
                if build {
                    ("building", "Build")
                } else {
                    ("downloading", "Download")
                },
                ("verifying", "Verify"),
                ("installing", "Install"),
            ]
        };
        if !runtime {
            if v["runtime_enabled"] == true {
                steps.push(("repairing_runtime", "Runtime"))
            }
            steps.push(("restarting", "Restart"))
        }
        let phase = v["failed_stage"].as_str().unwrap_or(state);
        let pos = if complete {
            Some(steps.len() - usize::from(v["restart_required"] == true))
        } else {
            match phase {
                "ready" => Some(3),
                "checking" => Some(0),
                _ => steps.iter().position(|(k, _)| *k == phase),
            }
        };
        let line = row(3);
        line.set_homogeneous(true);
        for (i, (_, name)) in steps.iter().enumerate() {
            let done = pos.is_some_and(|p| p > i);
            let mark = if done {
                "✓".into()
            } else {
                (i + 1).to_string()
            };
            let label = text(
                &format!("{mark}\n{name}"),
                if done {
                    "s-step s-done"
                } else if pos == Some(i) {
                    "s-step s-current"
                } else {
                    "s-step"
                },
            );
            label.set_xalign(0.5);
            label.set_justify(gtk::Justification::Center);
            line.append(&label);
        }
        panel.append(&line)
    }
    if busy(state) {
        panel.append(&text(
            if state == "building" {
                "Build time depends on the robot. Progress reflects actual build stages."
            } else {
                "Keep the robot powered on. The screen may briefly close during restart."
            },
            "s-small",
        ))
    }
    if let Some(s) = v["hardware_warning"].as_str() {
        panel.append(&text(s, "s-feedback"))
    }
    if failed {
        panel.append(&jump("View update logs →", "logs"))
    }
    panel
}
fn signature(v: &Value) -> Value {
    json!([v["operation_id"], v["state"], v["updated_at"]])
}
fn allowed(v: &Value, op: &str) -> bool {
    if v["development"] == true || busy(value(v, "state")) {
        return false;
    }
    let configured = v["configured"] == true;
    let maintenance = v["maintenance_ready"] == true;
    match op {
        "check_for_update" => configured,
        "install_update" => configured && stable_update(v),
        "reinstall_kiosk" => configured && maintenance,
        "repair_robot_runtime" => maintenance && v["runtime_target"].is_object(),
        _ => false,
    }
}
fn revision(s: &Value) -> String {
    if let Some(s) = s.as_str() {
        s.into()
    } else if s.is_number() {
        s.to_string()
    } else {
        "unavailable".into()
    }
}
fn revisions(panel: &gtk::Box, v: &Value) {
    clear(panel);
    let target = v["runtime_target"].as_object();
    let installed = &v["runtime_installed"];
    let same =
        target.is_some_and(|map| !map.is_empty() && map.iter().all(|(k, n)| installed[k] == *n));
    if let Some(map) = target {
        for (key, n) in map {
            let name = match key.as_str() {
                "protocol_version" => "Studio protocol",
                "version" => "Service version",
                _ => "Service",
            };
            let versions = column(4);
            versions.append(&text(
                &format!("Installed  {}", revision(&installed[key])),
                "s-small",
            ));
            versions.append(&text(&format!("Bundled  {}", revision(n)), "s-small"));
            panel.append(&pair(name, &versions));
        }
    }
    panel.append(&text(if same{"Drivers match this release. Motor actions stay off after installation."}else{"Install the bundled runtime to use this release’s drivers. Motor actions stay off after installation."},"s-small"));
}
struct Center {
    status: RefCell<Value>,
    pending: Cell<bool>,
    queued: RefCell<Option<(Instant, Value)>>,
    notice: gtk::Label,
    error: gtk::Label,
    action_error: gtk::Label,
    development: gtk::Label,
    locked: gtk::Label,
    progress: gtk::Box,
    details: gtk::Expander,
    failure: gtk::Label,
    hint: gtk::Label,
    installed: gtk::Label,
    latest: gtk::Label,
    runtime: gtk::Box,
    actions: [(&'static str, gtk::Button); 4],
}
impl Center {
    fn refresh(&self) {
        let v = self.status.borrow();
        let mut queued = self.queued.borrow_mut();
        if let Some((start, prev)) = &*queued {
            if *prev != signature(&v) {
                *queued = None
            } else if start.elapsed() >= Duration::from_secs(15) {
                *queued = None;
                set(
                    &self.action_error,
                    "The update service has not reported progress. Check the logs before retrying.",
                );
            }
        }
        set(
            &self.notice,
            if queued.is_some() {
                "Your update request has been queued."
            } else {
                ""
            },
        );
        let ok = !self.pending.get() && queued.is_none() && self.error.text().is_empty();
        for (op, b) in &self.actions {
            b.set_sensitive(ok && allowed(&v, op));
            if *op == "install_update" {
                b.set_visible(!ready(&v).is_empty())
            }
        }
    }
    fn request(self: Rc<Self>, op: &'static str) {
        if !self
            .actions
            .iter()
            .any(|(cmd, b)| *cmd == op && b.is_sensitive())
        {
            return;
        }
        let previous = signature(&self.status.borrow());
        self.pending.set(true);
        self.refresh();
        set(&self.action_error, "");
        let weak = Rc::downgrade(&self);
        call(json!({"op":op}), move |result| {
            let Some(m) = weak.upgrade() else { return };
            m.pending.set(false);
            match result {
                Ok(_) => *m.queued.borrow_mut() = Some((Instant::now(), previous)),
                Err(e) => set(&m.action_error, &format!("{e} Check the update logs.")),
            }
            m.refresh();
        })
    }
    fn render(&self, result: Result<Value, String>) {
        match result {
            Err(e) => {
                self.status.replace(Value::Null);
                clear(&self.progress);
                self.progress.append(&progress(
                    &json!({"state":"preview","message":"Update status unavailable."}),
                ));
                set(&self.error, &e);
            }
            Ok(v) => {
                set(&self.error, "");
                if *self.status.borrow() != v {
                    clear(&self.progress);
                    self.progress.append(&progress(&v));
                    self.failure.set_text(value(&v, "failure"));
                    self.details.set_visible(!value(&v, "failure").is_empty());
                    self.development.set_visible(v["development"] == true);
                    self.locked
                        .set_visible(v["development"] != true && v["maintenance_ready"] != true);
                    self.hint.set_text(if ready(&v).is_empty(){"Check for a signed touchscreen update. Robot drivers stay on their current versions."}
                        else if stable_update(&v){"Finish driving or maintenance first. Active observations pause during installation and resume with motor actions off."}
                        else{"Preview releases require administrator installation."});
                    self.installed.set_text(
                        &v["current_version"]
                            .as_str()
                            .map(|s| format!("v{s}"))
                            .unwrap_or_else(|| "Unavailable".into()),
                    );
                    self.latest.set_text(&latest(&v));
                    let prev = self.status.borrow();
                    if prev.is_null()
                        || prev["runtime_target"] != v["runtime_target"]
                        || prev["runtime_installed"] != v["runtime_installed"]
                    {
                        revisions(&self.runtime, &v)
                    }
                    drop(prev);
                    self.status.replace(v);
                }
            }
        }
        self.refresh()
    }
}
// The shell already reads updates every two seconds for its banner.
// Keep only a weak reference so navigation releases the settings page.
thread_local! {
    static CENTER: RefCell<std::rc::Weak<Center>> = const { RefCell::new(std::rc::Weak::new()) };
}
pub fn on_update_status(reply: &Result<Value, String>) {
    if let Some(center) = CENTER.with_borrow(std::rc::Weak::upgrade) {
        if center.progress.is_mapped() {
            center.render(reply.clone());
        }
    }
}
pub(super) fn build(page: &gtk::Box) {
    let app = card("", "");
    let title = row(10);
    title.append(&glyph("refresh", 18, "#fb923c"));
    title.append(&text("Kiosk app", "s-card-title"));
    app.append(&title);
    let hint = text("", "s-muted");
    app.append(&hint);
    let versions = row(10);
    versions.set_homogeneous(true);
    let version = |title: &str| {
        let cell = column(5);
        cell.add_css_class("s-pair");
        cell.append(&text(title, "s-small"));
        let label = text("Unavailable", "s-item-title");
        cell.append(&label);
        versions.append(&cell);
        label
    };
    let m=Rc::new(Center{
        status:RefCell::new(Value::Null),pending:Cell::new(false),queued:RefCell::new(None),
        notice:feedback(),error:feedback(),action_error:feedback(),
        development:text("Development preview uses the installed robot host. Exit dev mode to install updates or repair its runtime.","s-feedback"),
        locked:text("Reinstalling the app or repairing the runtime requires administrator maintenance mode.","s-feedback"),
        progress:column(0),details:gtk::Expander::new(Some("Failure details")),failure:text("","s-small"),
        hint,installed:version("Installed"),latest:version("Latest stable"),runtime:column(8),
        actions:[("check_for_update",button("Check for updates","")),("install_update",button("Install and restart kiosk","primary")),
                 ("reinstall_kiosk",button("Reinstall current kiosk","")),("repair_robot_runtime",button("Install / repair robot runtime","primary"))]
    });
    m.progress
        .append(&text("Loading update status…", "s-muted"));
    page.append(&m.progress);
    m.failure.set_selectable(true);
    m.details.set_child(Some(&m.failure));
    m.details.set_visible(false);
    page.append(&m.details);
    m.development.set_visible(false);
    m.locked.set_visible(false);
    for n in [&m.development, &m.notice, &m.error, &m.action_error] {
        page.append(n)
    }
    app.append(&versions);
    let line = column(8);
    line.append(&m.actions[0].1);
    line.append(&m.actions[1].1);
    app.append(&line);
    let expand = gtk::Expander::new(Some("Recovery options"));
    let recovery = column(10);
    recovery.append(&text(
        "Reinstall the verified current package without changing the robot runtime.",
        "s-muted",
    ));
    recovery.append(&m.actions[2].1);
    expand.set_child(Some(&recovery));
    app.append(&expand);
    let cards = if crate::compact() {
        column(16)
    } else {
        row(16)
    };
    cards.set_homogeneous(!crate::compact());
    cards.append(&app);
    page.append(&cards);
    let runtime = card("", "");
    let title = row(10);
    title.append(&glyph("robot", 18, "#fb923c"));
    title.append(&text("Robot runtime", "s-card-title"));
    runtime.append(&title);
    runtime.append(&text("Drivers for the motors, cameras and sensors. Compare the installed versions with this release.","s-muted"));
    runtime.append(&m.runtime);
    runtime.append(&m.actions[3].1);
    cards.append(&runtime);
    page.append(&m.locked);
    page.append(&text(
        "Source builds started in the terminal appear here automatically.",
        "s-small",
    ));
    page.append(&jump("View update logs →", "logs"));
    for &(op, ref b) in &m.actions {
        click(b, &m, move |m| m.request(op))
    }
    m.refresh();
    CENTER.with_borrow_mut(|slot| *slot = Rc::downgrade(&m));
    retain(page, m);
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn stable_packages_only() {
        let mut v = json!({"state":"ready","configured":true,"version":"1.0.5"});
        assert!(allowed(&v, "install_update"));
        for s in ["1.0.5-rc.1", "1.2.3.4", "1..2", "1.2", "v1.2.3", "1.2.٣"] {
            v["version"] = json!(s);
            assert!(!stable_update(&v))
        }
        v["state"] = json!("runtime_installed");
        v["ready_version"] = json!("1.0.6");
        assert_eq!(latest(&v), "v1.0.6");
        v["stable_check"] = json!({"version":null});
        assert_eq!(latest(&v), "No stable release yet");
    }
    #[test]
    fn repairs_require_maintenance() {
        let mut v = json!({"state":"idle","configured":true,"runtime_target":{"version":"1"}});
        assert!(!allowed(&v, "repair_robot_runtime"));
        assert!(!allowed(&v, "reinstall_kiosk"));
        v["maintenance_ready"] = json!(true);
        assert!(allowed(&v, "repair_robot_runtime"));
        v["state"] = json!("verifying");
        assert!(!allowed(&v, "repair_robot_runtime"));
        v["state"] = json!("ready");
        v["development"] = json!(true);
        assert!(!allowed(&v, "check_for_update"));
    }
}
