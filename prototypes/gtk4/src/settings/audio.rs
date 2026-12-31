use super::*;
use std::time::Duration;

const MIC: &str = "microphone";
const SPEAKERS: &str = "playback";
fn healthy(v: &Value) -> bool {
    v["executor_available"] == true
        && v["execution_fenced"] != true
        && !value(v, "session_id").is_empty()
}
fn can_set_volume(v: &Value) -> bool {
    healthy(v) && v["volume_supported"] == true && v["volume_pending"] != true
}
fn replay_ready(v: &Value) -> bool {
    v["speaker_connected"] == true
        && v["playback_enabled"] == true
        && v["playback_allowed"] == true
        && v["volume_percent"] != 0
}
struct Direction {
    connected: Option<bool>,
    enabled: bool,
    permitted: Option<bool>,
    toggle: bool,
    test: bool,
}
impl Direction {
    fn read(v: &Value, name: &str) -> Self {
        let mic = name == MIC;
        let connected = v[if mic {
            "microphone_connected"
        } else {
            "speaker_connected"
        }]
        .as_bool();
        let enabled = v[if mic {
            "microphone_enabled"
        } else {
            "playback_enabled"
        }] == true;
        let permitted = v[if mic {
            "microphone_allowed"
        } else {
            "playback_allowed"
        }]
        .as_bool();
        let ready = connected == Some(true) && permitted == Some(true);
        Self {
            connected,
            enabled,
            permitted,
            toggle: healthy(v)
                && v["capabilities"]["independent_switches"] == true
                && (enabled || ready),
            test: healthy(v)
                && ready
                && enabled
                && v["playing"] != true
                && v["capturing"] != true
                && replay_ready(v),
        }
    }
}
fn info(s: &str) -> gtk::Label {
    text(s, "s-audio-info")
}
struct Pane {
    name: &'static str,
    toggle: gtk::Switch,
    summary: gtk::Label,
    info: gtk::Label,
    activity: gtk::Label,
    test: gtk::Button,
    test_hint: gtk::Label,
    report: gtk::Label,
}
impl Pane {
    fn new(panel: &gtk::Box, name: &'static str) -> Self {
        let mic = name == MIC;
        let line = row(8);
        let title = if mic { "Microphone" } else { "Speakers" };
        let labels = column(2);
        let summary = info("Connection not checked");
        labels.append(&text(title, "s-field-title"));
        labels.append(&summary);
        line.append(&badge(
            if mic { "microphone" } else { "speaker" },
            if mic { "#c4b5fd" } else { "#fda4af" },
        ));
        line.append(&labels);
        let toggle = gtk::Switch::new();
        toggle.set_valign(Align::Center);
        toggle.update_property(&[gtk::accessible::Property::Label(title)]);
        line.append(&toggle);
        panel.append(&line);
        panel.append(&gtk::Separator::new(Orientation::Horizontal));
        let hint = info("");
        panel.append(&hint);
        let activity = info("");
        if mic {
            panel.append(&activity);
            panel.append(&info("Turning this on permits capture. Use Listen and Stop in Inkling to record. Turning it off stops capture and audio delivery."));
        }
        let test = button("", "s-test");
        let content = row(6);
        content.set_halign(Align::Center);
        content.append(&glyph(
            if mic { "microphone" } else { "play" },
            15,
            "#e5e7eb",
        ));
        let label = text(
            if mic {
                "Test microphone"
            } else {
                "Test speakers"
            },
            "s-field-title",
        );
        label.set_hexpand(false);
        label.set_wrap(false);
        content.append(&label);
        test.set_child(Some(&content));
        Self {
            name,
            toggle,
            summary,
            info: hint,
            activity,
            test,
            test_hint: info(""),
            report: info(""),
        }
    }
    fn footer(&self, panel: &gtk::Box) {
        if self.name == SPEAKERS {
            panel.append(&self.activity)
        }
        self.test.set_valign(Align::End);
        self.test.set_vexpand(true);
        panel.append(&self.test);
        panel.append(&self.report);
        panel.append(&self.test_hint)
    }
    fn render(&self, v: &Value, pending: bool) {
        let mic = self.name == MIC;
        let d = Direction::read(v, self.name);
        self.toggle.set_active(d.enabled);
        self.toggle.set_sensitive(d.toggle && !pending);
        self.test.set_sensitive(d.test && !pending);
        let connection = match d.connected {
            None => "Connection not checked",
            Some(true) => "Connected",
            _ => "Unavailable",
        };
        let power = if v.is_null() {
            ""
        } else if d.enabled {
            " · On"
        } else {
            " · Off"
        };
        set(&self.summary, &format!("{connection}{power}"));
        let error = value(
            v,
            if mic {
                "microphone_error"
            } else {
                "speaker_error"
            },
        );
        let mut messages = Vec::new();
        if error.contains("Select a stable ALSA") {
            messages.push(if mic{"Multiple inputs detected. Select the microphone in the robot audio profile, then restart the host."}
                else{"Multiple audio outputs detected. Select the USB speaker in the robot audio profile, then restart the host."}.to_owned())
        } else if !error.is_empty() {
            messages.push(error.to_owned())
        } else if d.connected == Some(false) {
            messages.push("Check the USB connection and refresh. If the device is still missing, check the robot audio profile.".into())
        } else if d.connected == Some(true) && d.permitted == Some(true) && !d.enabled {
            messages.push(
                if mic {
                    "Microphone connected. Turn on the switch to allow recording."
                } else {
                    "Speakers connected. Turn on the switch to allow playback."
                }
                .to_owned(),
            );
        }
        if d.permitted == Some(false) {
            messages.push("Disabled by the trusted robot audio profile.".into())
        }
        if mic {
            let listening = &v["listening"];
            if !value(listening, "error").is_empty() {
                messages.push(value(listening, "error").into())
            }
            if let Some(n) = listening["dropped_chunks"].as_u64().filter(|n| *n > 0) {
                messages.push(format!(
                    "{n} audio chunks dropped. Inkling must report these gaps."
                ))
            }
            set(
                &self.activity,
                match v["capturing"].as_bool() {
                    None if v.is_null() => "●  Status unavailable",
                    None => "●  Recording status unavailable",
                    Some(true) => "●  Listening / recording",
                    Some(false) => "●  Not recording",
                },
            );
            if v["capturing"] == true {
                self.activity.add_css_class("s-live")
            } else {
                self.activity.remove_css_class("s-live")
            }
        } else {
            set(
                &self.activity,
                match v["playing"].as_bool() {
                    None => "Playback status unavailable",
                    Some(true) => "Playing audio",
                    Some(false) => "Not playing",
                },
            )
        }
        set(&self.info, &messages.join("\n"));
        self.report.set_visible(!self.report.text().is_empty());
        set(
            &self.test_hint,
            if !self.report.text().is_empty() {
                ""
            } else if mic {
                if replay_ready(v) {
                    "Speak for 3 seconds. You’ll hear it once. No clip is saved."
                } else {
                    "Connect and enable speakers, then turn up the volume."
                }
            } else if v["volume_percent"] == 0 {
                "Turn up the volume to test."
            } else {
                "Listen for two notes."
            },
        );
    }
}

struct Audio {
    state: RefCell<Value>,
    pending: Cell<bool>,
    reading: Cell<bool>,
    revision: Cell<u64>,
    drawing: Cell<bool>,
    volume: Cell<Option<u32>>,
    panes: [Pane; 2],
    refresh: gtk::Button,
    error: gtk::Label,
    notice: gtk::Label,
    alerts: gtk::Label,
    slider: gtk::Scale,
    percent: gtk::Label,
    apply: gtk::Button,
    mixer: gtk::Label,
}
impl Audio {
    fn render(&self) {
        self.drawing.set(true);
        let pending = self.pending.get();
        let v = self.state.borrow();
        let mut alerts = Vec::new();
        if !v.is_null() && v["capabilities"]["independent_switches"] != true {
            alerts.push("Update the robot runtime to use independent audio controls.")
        }
        if !value(&v, "last_error").is_empty() {
            alerts.push(value(&v, "last_error"))
        }
        if v["execution_fenced"] == true {
            alerts.push("Audio could not be stopped safely. Controls are unavailable. Check the robot service.")
        }
        set(&self.alerts, &alerts.join("\n"));
        self.refresh.set_sensitive(!pending);
        for pane in &self.panes {
            pane.render(&v, pending)
        }
        let volume = self.volume.get().or_else(|| {
            v["volume_percent"]
                .as_u64()
                .filter(|n| *n <= 100)
                .map(|n| n as u32)
        });
        self.slider.set_value(volume.unwrap_or_default() as f64);
        self.percent.set_text(
            &volume
                .map(|n| format!("{n}%"))
                .unwrap_or_else(|| "—".into()),
        );
        self.slider.set_sensitive(!pending && can_set_volume(&v));
        self.apply
            .set_sensitive(!pending && can_set_volume(&v) && self.volume.get().is_some());
        set(
            &self.mixer,
            if v["volume_supported"] == true {
                "Actual speaker output. Microphone gain stays separate."
            } else {
                v["volume_error"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or("Speaker volume control unavailable.")
            },
        );
        self.drawing.set(false)
    }
    fn accept(&self, result: Result<Value, String>) {
        match result {
            Ok(v) => {
                if self.state.borrow()["session_id"] != v["session_id"] {
                    self.volume.set(None);
                    for p in &self.panes {
                        set(&p.report, "")
                    }
                }
                self.state.replace(v);
                set(&self.error, "")
            }
            Err(e) => {
                self.state.replace(Value::Null);
                self.volume.set(None);
                set(&self.error, &e);
                set(&self.notice, "")
            }
        }
        self.render()
    }
    fn refresh(self: Rc<Self>) {
        if self.pending.get() || self.reading.replace(true) {
            return;
        }
        let revision = self.revision.get();
        let weak = Rc::downgrade(&self);
        call(json!({"op":"audioStatus"}), move |result| {
            let Some(m) = weak.upgrade() else { return };
            m.reading.set(false);
            if m.revision.get() == revision {
                m.accept(result)
            }
        });
    }
    fn request(self: Rc<Self>, mut input: Value, test: Option<usize>) {
        if self.pending.get() || !healthy(&self.state.borrow()) {
            return;
        }
        self.pending.set(true);
        self.revision.set(self.revision.get().wrapping_add(1));
        input["session_id"] = self.state.borrow()["session_id"].clone();
        set(&self.notice, "");
        set(&self.error, "");
        for p in &self.panes {
            set(&p.report, "")
        }
        if let Some(i) = test {
            set(
                &self.panes[i].report,
                if i == 0 {
                    "Speak for 3 seconds, then listen…"
                } else {
                    "Playing two notes…"
                },
            )
        }
        self.render();
        let weak = Rc::downgrade(&self);
        call(input, move |reply| {
            let Some(m) = weak.upgrade() else { return };
            m.pending.set(false);
            if let Some(i) = test {
                let report = match reply {
                    Err(e) => e,
                    Ok(v) if i == 0 => match v["level"].as_f64() {
                        Some(n) => format!(
                            "{} ({n} dBFS)",
                            if n > -48. {
                                "Sound detected and played back"
                            } else {
                                "Very quiet · try speaking closer"
                            }
                        ),
                        None => "No level returned".into(),
                    },
                    Ok(v) if v["played"] == true => "Two notes played. Did you hear them?".into(),
                    Ok(_) => "Playback not confirmed.".into(),
                };
                set(&m.panes[i].report, &report);
                m.render();
                m.refresh()
            } else {
                if reply.is_ok() {
                    set(&m.notice, "Audio settings saved.")
                }
                m.volume.set(None);
                m.accept(reply)
            }
        });
    }
}
pub(super) fn build(page: &gtk::Box, head: &gtk::Box) {
    let refresh = button("", "");
    refresh.set_valign(Align::Start);
    refresh.set_child(Some(&glyph("refresh", 18, "#c1cbd6")));
    refresh.update_property(&[gtk::accessible::Property::Label("Refresh audio status")]);
    head.append(&refresh);
    let columns = row(12);
    columns.set_homogeneous(true);
    let panels = [card("", ""), card("", "")];
    for panel in &panels {
        panel.add_css_class("s-audio");
        panel.set_valign(Align::Fill);
        panel.set_spacing(12);
        columns.append(panel)
    }
    let panes = [Pane::new(&panels[0], MIC), Pane::new(&panels[1], SPEAKERS)];
    let m = Rc::new(Audio {
        state: RefCell::new(Value::Null),
        pending: Cell::new(false),
        reading: Cell::new(false),
        revision: Cell::new(0),
        drawing: Cell::new(false),
        volume: Cell::new(None),
        panes,
        refresh,
        error: text("Connecting to robot audio…", "s-muted"),
        notice: feedback(),
        alerts: feedback(),
        slider: gtk::Scale::with_range(Orientation::Horizontal, 0., 100., 1.),
        percent: text("—", "s-field-title"),
        apply: button("Apply volume", ""),
        mixer: info(""),
    });
    m.slider.set_draw_value(false);
    m.error.add_css_class("audio-notice");
    m.refresh.add_css_class("audio-refresh");
    m.slider
        .update_property(&[gtk::accessible::Property::Label("Speaker volume")]);
    m.percent.set_xalign(1.);
    m.percent.set_hexpand(false);
    let header = row(8);
    header.append(&text("Speaker volume", "s-small"));
    header.append(&m.percent);
    let output = &panels[1];
    output.append(&header);
    output.append(&m.slider);
    let footer = column(8);
    footer.append(&m.mixer);
    footer.append(&m.apply);
    output.append(&footer);
    for (i, pane) in m.panes.iter().enumerate() {
        pane.footer(&panels[i]);
        let weak = Rc::downgrade(&m);
        let name = pane.name;
        pane.toggle.connect_active_notify(move |toggle| {
            let Some(m) = weak.upgrade() else { return };
            if m.drawing.get() || m.pending.get() {
                return;
            }
            let d = Direction::read(&m.state.borrow(), name);
            if d.toggle && d.enabled != toggle.is_active() {
                m.request(
                    json!({"op":"audioDirection","direction":name,"enabled":toggle.is_active()}),
                    None,
                )
            }
        });
        click(&pane.test, &m, move |m| {
            if Direction::read(&m.state.borrow(), name).test {
                m.clone()
                    .request(json!({"op":"audioTest","direction":name}), Some(i));
            }
        });
    }
    click(&m.refresh, &m, Audio::refresh);
    let weak = Rc::downgrade(&m);
    m.slider.connect_value_changed(move |s| {
        let Some(m) = weak.upgrade() else { return };
        if m.drawing.get() {
            return;
        }
        let n = s.value().round() as u32;
        m.volume.set(Some(n));
        m.percent.set_text(&format!("{n}%"));
        m.apply
            .set_sensitive(!m.pending.get() && can_set_volume(&m.state.borrow()))
    });
    click(&m.apply, &m, |m| {
        if let Some(n) = m.volume.get().filter(|_| can_set_volume(&m.state.borrow())) {
            m.request(json!({"op":"audioVolume","volume_percent":n}), None)
        }
    });
    page.append(&m.error);
    page.append(&m.alerts);
    page.append(&columns);
    page.append(&m.notice);
    page.append(&info("Preferences are saved on the robot. A restart never resumes recording. Audio works with motor actions off."));
    // Status reads begun before a mutation must never replace the command's reply.
    let weak = Rc::downgrade(&m);
    page.connect_map(move |_| {
        if let Some(m) = weak.upgrade() {
            m.refresh()
        }
    });
    let weak = Rc::downgrade(&m);
    glib::timeout_add_local(Duration::from_millis(1500), move || {
        let Some(m) = weak.upgrade() else {
            return glib::ControlFlow::Break;
        };
        if m.refresh.is_mapped() && !crate::idle::sleeping() {
            m.refresh()
        }
        glib::ControlFlow::Continue
    });
    m.render();
    retain(page, m);
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn disconnect_can_disable_but_never_enable() {
        let mut v = json!({"session_id":"x","executor_available":true,"capabilities":{"independent_switches":true},
            "microphone_enabled":true,"microphone_connected":false,"microphone_allowed":false});
        assert!(Direction::read(&v, MIC).toggle);
        v["microphone_enabled"] = json!(false);
        assert!(!Direction::read(&v, MIC).toggle);
    }
    #[test]
    fn tests_need_idle_output() {
        let mut v = json!({"session_id":"x","executor_available":true,"speaker_connected":true,"playback_allowed":true,
            "playback_enabled":true,"volume_percent":25,"volume_supported":true,"microphone_allowed":true,"microphone_enabled":true,"microphone_connected":true});
        assert!(Direction::read(&v, MIC).test);
        assert!(Direction::read(&v, SPEAKERS).test);
        v["volume_percent"] = json!(0);
        assert!(!Direction::read(&v, MIC).test);
        assert!(!Direction::read(&v, SPEAKERS).test);
        v["volume_percent"] = json!(25);
        v["capturing"] = json!(true);
        assert!(!Direction::read(&v, SPEAKERS).test);
        v["execution_fenced"] = json!(true);
        assert!(!can_set_volume(&v));
    }
}
