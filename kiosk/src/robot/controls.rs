use super::*;
use std::time::{SystemTime, UNIX_EPOCH};

#[path = "pad.rs"]
mod pad;
use pad::Pad;

pub(super) struct Controls {
    status: Rc<RefCell<Status>>,
    busy: Cell<bool>,
    target: Cell<Option<(bool, Instant)>>,
    gen: Cell<u64>,
    update: Button,
    start: Panel,
    stop: Panel,
    start_text: Label,
    progress: Label,
    message: Label,
    error: Label,
    studio: Panel,
    chooser: Panel,
    studio_toggle: Button,
    limits: Label,
    grants: Vec<gtk::CheckButton>,
    summary: Label,
    check: Label,
    incomplete: Cell<bool>,
    pad: Rc<Pad>,
}

impl Controls {
    pub(super) fn mount(root: &Panel) -> Rc<Self> {
        let card = column(12);
        card.add_css_class("card");
        card.add_css_class("rk-controls");
        root.append(&card);
        let bar = row(12);
        let update = Button::new();
        update.set_sensitive(false);
        update.set_hexpand(true);
        let start = row(10);
        let start_text = Label::new(Some("Start Robot"));
        start.append(&glyph("play", 20, "#ffffff"));
        start.append(&start_text);
        let stop = row(10);
        stop.append(&glyph("stop", 20, "#ffffff"));
        stop.append(&Label::new(Some("Stop Robot")));
        stop.set_visible(false);
        let action = row(0);
        action.set_halign(gtk::Align::Center);
        action.append(&start);
        action.append(&stop);
        update.set_child(Some(&action));
        update.add_css_class("rk-start");
        bar.append(&update);
        let calibrate = Button::new();
        let link = row(8);
        link.append(&glyph("tools", 20, "#fb923c"));
        let labels = column(1);
        labels.set_valign(gtk::Align::Center);
        labels.append(&Label::new(Some("Calibrate")));
        let check = Label::new(Some("Check calibration"));
        check.add_css_class("rk-check");
        let link_button = calibrate.downgrade();
        check.connect_visible_notify(move |l| {
            if let Some(b) = link_button.upgrade() {
                style(&b, "rk-check-link", l.get_visible());
            }
        });
        check.set_visible(false);
        labels.append(&check);
        link.append(&labels);
        calibrate.set_child(Some(&link));
        calibrate.connect_clicked(|_| navigate("calibrate"));
        bar.append(&calibrate);
        card.append(&bar);

        let progress = label("", "muted");
        let message = label("", "");
        let error = label("", "rk-error");
        for l in [&progress, &message, &error] {
            l.set_visible(false);
            card.append(l);
        }

        let limits = label("", "rk-warn");
        limits.set_visible(false);
        card.append(&limits);

        let status = Rc::new(RefCell::new(Status::default()));
        let pad = Pad::new(root, status.clone());
        let details = column(8);
        details.add_css_class("card");
        details.add_css_class("rk-controls");
        root.append(&details);
        let studio = column(6);
        let studio_toggle = disclosure("Studio access", &studio);
        studio_toggle.set_visible(false);
        details.append(&studio_toggle);
        let chooser = column(4);
        chooser.append(&label("Allow Studio control on next start", "rk-small"));
        let checks = row(12);
        let grants = PARTS
            .iter()
            .map(|&(_, name)| {
                let box_ = gtk::CheckButton::with_label(name);
                checks.append(&box_);
                box_
            })
            .collect();
        chooser.append(&checks);
        studio.append(&chooser);
        let summary = label("", "rk-caption");
        studio.append(&summary);
        details.append(&studio);
        logs(&details);
        let c = Rc::new(Self {
            status,
            busy: Cell::new(false),
            target: Cell::new(None),
            gen: Cell::new(0),
            update,
            start,
            stop,
            start_text,
            progress,
            message,
            error,
            studio,
            chooser,
            studio_toggle,
            limits,
            grants,
            summary,
            check,
            incomplete: Cell::new(false),
            pad,
        });
        let weak = Rc::downgrade(&c);
        c.studio.connect_visible_notify(move |panel| {
            if !panel.get_visible() {
                if let Some(c) = weak.upgrade() {
                    c.clear_parts();
                }
            }
        });
        let weak = Rc::downgrade(&c);
        c.update.connect_clicked(move |_| {
            if let Some(c) = weak.upgrade() {
                c.change();
            }
        });
        let weak = Rc::downgrade(&c);
        bridge::poll(root, 10000, json!({"op":"calibration"}), move |result| {
            if let Some(c) = weak.upgrade() {
                c.incomplete.set(result.is_ok_and(|saved| {
                    ["left", "right"]
                        .iter()
                        .any(|side| saved[*side]["saved"] == false)
                }));
                c.render();
            }
        });
        let weak = Rc::downgrade(&c);
        c.update.connect_map(move |_| {
            if let Some(c) = weak.upgrade() {
                c.refresh();
            }
        });
        c
    }

    pub(super) fn is_held(&self) -> bool {
        self.pad.is_held()
    }
    pub(super) fn key(&self, key: gdk::Key, down: bool) -> bool {
        self.pad.key(key, down)
    }
    pub(super) fn stop_input(&self) {
        self.pad.stop_input();
    }

    pub(super) fn disconnect(&self) {
        self.pad.disconnect();
        self.gen.set(self.gen.get() + 1);
        self.target.set(None);
        self.busy.set(false);
        self.status.replace(Status::default());
        self.clear_parts();
    }

    fn clear_parts(&self) {
        for check in &self.grants {
            check.set_active(false);
        }
    }

    fn refresh(self: &Rc<Self>) {
        if !self.update.is_mapped() {
            return;
        }
        let weak = Rc::downgrade(self);
        let generation = self.gen.get();
        if crate::idle::sleeping() {
            glib::timeout_add_local_once(Duration::from_millis(500), move || {
                if let Some(c) = weak.upgrade().filter(|c| c.gen.get() == generation) {
                    c.refresh();
                }
            });
            return;
        }
        bridge::call(json!({"op":"status"}), move |result| {
            let Some(c) = weak
                .upgrade()
                .filter(|c| c.gen.get() == generation && c.update.is_mapped())
            else {
                return;
            };
            let mut state = c.status.borrow_mut();
            let old = state.fresh();
            if result.as_ref().map_or(true, |next| {
                old["epoch"] != next["epoch"]
                    || caps(old).get("connector") != caps(next).get("connector")
                    || control(next)["studio_enabled"] == false
                    || !current(next)
            }) {
                c.clear_parts();
            }
            state.set(result);
            let s = state.fresh();
            if let Some((target, deadline)) = c.target.get() {
                let refused = target && s["mode"] == "observe" && !text(&s["message"]).is_empty();
                let finished = if target {
                    actions(s)
                } else {
                    s["mode"] == "observe" && control(s)["actions_enabled"] == false
                };
                if finished || refused || Instant::now() >= deadline {
                    if !finished {
                        c.pad.disconnect();
                        if !refused {
                            notice(&c.error, "State unconfirmed. Check Logs.");
                        }
                    }
                    c.target.set(None);
                }
            }
            let delay = if c.target.get().is_some() { 120 } else { 500 };
            drop(state);
            c.render();
            glib::timeout_add_local_once(Duration::from_millis(delay), move || {
                if c.gen.get() == generation {
                    c.refresh();
                }
            });
        });
    }

    fn allowed(&self, s: &Value) -> bool {
        if !bridge::interactive() || !current(s) || self.busy.get() || s["stopping"] == true {
            return false;
        }
        let remote = s["mode"] == "remote";
        match self.target.get() {
            Some((false, _)) => false,
            Some((true, _)) => remote,
            None => remote || can_start(s) || calibration_needed(s),
        }
    }

    fn change(self: &Rc<Self>) {
        let status = self.status.borrow();
        let s = status.fresh();
        if !self.update.is_mapped() || !self.allowed(s) {
            return;
        }
        if calibration_needed(s) {
            drop(status);
            navigate("calibrate");
            return;
        }
        let enable = s["mode"] != "remote";
        let request = if enable {
            let selected: Vec<_> = PARTS
                .iter()
                .zip(&self.grants)
                .filter_map(|(&(key, _), check)| check.is_active().then_some(key))
                .collect();
            let Some(req) = arm(s, &selected) else { return };
            req
        } else {
            json!({"op":"disarm","confirmed":true,"epoch":s["epoch"]})
        };
        let profile = caps(s).get("connector").cloned();
        drop(status);
        self.pad.disconnect();
        self.target.set(None);
        self.busy.set(true);
        notice(&self.error, "");
        self.render();
        let generation = self.gen.get() + 1;
        self.gen.set(generation);
        let weak = Rc::downgrade(self);
        bridge::call(request, move |result| {
            let Some(c) = weak
                .upgrade()
                .filter(|c| c.gen.get() == generation && c.update.is_mapped())
            else {
                return;
            };
            c.busy.set(false);
            match result {
                Err(e) => notice(&c.error, &e),
                Ok(reply) => {
                    if enable {
                        c.clear_parts();
                        c.pad.issue(text(&reply["session"]), profile);
                    }
                    c.target
                        .set(Some((enable, Instant::now() + Duration::from_secs(20))));
                }
            }
            c.render();
            c.refresh();
        });
    }

    fn render(&self) {
        let status = self.status.borrow();
        let s = status.fresh();
        let remote = s["mode"] == "remote";
        self.start.set_visible(!remote);
        self.stop.set_visible(remote);
        let locked = !control(s)["start_blocker"].is_null() && !remote;
        self.start_text.set_text(if s["mode"] == "disarming" {
            "Stopping Robot…"
        } else if calibration_needed(s) {
            "Start Robot · Check pose"
        } else if locked {
            "Steering locked"
        } else if self.busy.get() || matches!(self.target.get(), Some((true, _))) {
            "Starting…"
        } else {
            "Start Robot"
        });
        style(
            &self.update,
            "rk-start",
            !remote && (!locked || calibration_needed(s)),
        );
        style(&self.update, "rk-stop", remote);
        self.update.set_sensitive(self.allowed(s));
        notice(
            &self.progress,
            match self.target.get() {
                Some((true, _)) if remote => "Waiting for steering controls…",
                Some((false, _)) => "Stopping…",
                _ => "",
            },
        );
        notice(
            &self.message,
            if s.is_null() {
                "Robot service unavailable."
            } else if calibration_needed(s) {
                "Start opens calibration. After saving a valid pose, return here to start the robot."
            } else if locked && text(&s["message"]).is_empty() {
                text(&control(s)["start_blocker"])
            } else if parts(s).is_none() {
                "Unsupported robot profile."
            } else {
                text(&s["message"])
            },
        );
        let cap = caps(s);
        self.check.set_visible(
            self.incomplete.get()
                || actions(s)
                    && ["left", "right"]
                        .iter()
                        .any(|side| cap["arms"][*side]["ready"] == false),
        );
        let faults = s["sample"]["motors"]
            .as_object()
            .into_iter()
            .flatten()
            .filter(|(_, motor)| motor["outside_travel"].is_object())
            .map(|(name, _)| name.replace('_', " "))
            .collect::<Vec<_>>();
        notice(
            &self.limits,
            &if faults.is_empty() {
                String::new()
            } else {
                format!(
                    "Outside saved range · {}. Calibration is available with steering off.",
                    faults.join(", ")
                )
            },
        );
        let list = parts(s);
        let studio = control(s)["studio_enabled"] == true
            && list.is_some()
            && cap.get("connector").is_some();
        self.studio_toggle.set_visible(studio);
        if !studio {
            self.studio.set_visible(false);
        }
        self.chooser.set_visible(s["mode"] == "observe");
        self.chooser.set_sensitive(self.allowed(s) && !remote);
        self.summary.set_visible(remote);
        if let Some(list) = list.filter(|_| studio) {
            let summary = PARTS
                .iter()
                .zip(&self.grants)
                .filter_map(|(&(key, name), check)| {
                    check.set_visible(list.contains(&key));
                    list.contains(&key)
                        .then(|| format!("{name} · {}", studio_state(s, key)))
                })
                .collect::<Vec<_>>()
                .join("  /  ");
            self.summary.set_text(&summary);
        }
        self.pad.render(s);
    }
}

fn logs(card: &Panel) {
    let panel = column(8);
    let open = disclosure("Logs", &panel);
    card.append(&open);
    card.append(&panel);
    let clear = Button::with_label("Clear logs");
    clear.set_halign(gtk::Align::End);
    clear.set_sensitive(false);
    panel.append(&clear);
    let tail = label("No logs yet", "rk-log");
    tail.set_selectable(true);
    tail.set_valign(gtk::Align::Start);
    let scroll = gtk::ScrolledWindow::builder()
        .child(&tail)
        .min_content_height(160)
        .max_content_height(288)
        .propagate_natural_height(true)
        .hscrollbar_policy(gtk::PolicyType::Never)
        .build();
    panel.append(&scroll);
    let lines = Rc::new(RefCell::new(String::new()));
    let marker = Rc::new(RefCell::new(String::new()));
    let (last, cut, view) = (lines.clone(), marker.clone(), tail.clone());
    clear.connect_clicked(move |btn| {
        let saved = last.borrow();
        let mut last_three: Vec<_> = saved.lines().rev().take(3).collect();
        last_three.reverse();
        cut.replace(last_three.join("\n"));
        view.set_text("No new logs");
        btn.set_sensitive(false);
    });
    bridge::poll(&panel, 2500, json!({"op":"logs"}), move |result| {
        let Ok(data) = result else {
            tail.set_text("Could not read logs.");
            clear.set_sensitive(false);
            return;
        };
        let raw = text(&data).trim();
        let marker = marker.borrow();
        let visible = if marker.is_empty() {
            raw
        } else {
            raw.rsplit_once(&*marker)
                .map_or(raw, |(_, after)| after.trim())
        };
        clear.set_sensitive(!visible.is_empty());
        let next = if visible.is_empty() {
            if marker.is_empty() {
                "No logs yet".to_owned()
            } else {
                "No new logs".to_owned()
            }
        } else {
            visible.lines().rev().collect::<Vec<_>>().join("\n")
        };
        if tail.text() != next.as_str() {
            tail.set_text(&next);
        }
        lines.replace(raw.to_owned());
    });
}
