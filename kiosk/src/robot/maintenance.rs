use super::*;

#[path = "qa.rs"]
mod qa;
use qa::{section, Tests};

pub(super) struct Guide {
    qa: bool,
    status: RefCell<Status>,
    pending: Cell<bool>,
    generation: Cell<u64>,
    started: RefCell<String>,
    lease: RefCell<String>,
    card: gtk::Grid,
    preview: qa::Preview,
    idle: Panel,
    heading: Label,
    result: Label,
    warning: Label,
    start: Button,
    advanced: Button,
    consent: gtk::CheckButton,
    proceed: Button,
    consent_epoch: RefCell<String>,
    live: Panel,
    name: Label,
    stage: Label,
    detail: Label,
    stop: Button,
    error: Label,
    spinner: gtk::Spinner,
    tests: Option<Tests>,
}

impl Guide {
    pub(super) fn mount(root: &Panel, route: &str) -> Rc<Self> {
        let qa = route != "calibrate";
        let top = row(12);
        top.append(&label(
            if qa { "Robot QA" } else { "Calibration" },
            "heading",
        ));
        if !qa {
            let back = Button::with_label("← Robot");
            back.add_css_class("rk-back");
            back.connect_clicked(|_| navigate("robot"));
            top.append(&back);
        }
        root.append(&top);
        let card = gtk::Grid::builder()
            .column_homogeneous(true)
            .hexpand(true)
            .overflow(gtk::Overflow::Hidden)
            .build();
        card.add_css_class("rk-pose-card");
        root.append(&card);
        let preview = qa::Preview::new(&card);
        let body = column(10);
        body.add_css_class("rk-body");
        if qa {
            body.add_css_class("rk-narrow");
        }
        body.set_valign(gtk::Align::Center);
        card.attach(&body, 12, 0, 13, 1);
        let idle = column(if qa { 9 } else { 12 });
        body.append(&idle);

        let heading = label("Match this pose", "rk-pose-title");
        idle.append(&heading);
        let result = result_label("rk-small");
        result.set_visible(false);
        idle.append(&result);
        let shoulder = label("", "rk-step");
        shoulder
            .set_markup("Align each shoulder pan with the <a href=\"shoulder\">arm insert</a>.");
        shoulder.connect_activate_link(|_,_|{
            let view=column(12);
            let picture=picture(include_bytes!("../../assets/shoulder-alignment.png"));
            picture.set_size_request(-1,250);
            picture.add_css_class("rk-visual");
            picture.set_alternative_text(Some("Top view. Both shoulder pans align with the arm inserts at 45° on each side."));
            view.append(&picture);
            view.append(&label("Face Sourccey and look down. Line up each shoulder pan with the arm insert along the dashed line. Keep the grippers in line with the arms.","rk-step"));
            modal("Shoulder alignment from above",700,view.upcast());
            glib::Propagation::Stop
        });
        for (i, step) in [
            shoulder,
            label("Let both arms hang straight down.", "rk-step"),
            label("Align each gripper with its arm.", "rk-step"),
        ]
        .iter()
        .enumerate()
        {
            idle.append(&numbered(i + 1, step));
        }
        if !qa {
            idle.append(&label(
                "Support both arms. With torque off, hold still and tap Calibrate.",
                "rk-caption",
            ));
        }
        let warning = label("", "rk-warn");
        warning.set_visible(false);
        idle.append(&warning);
        let start = if qa {
            icon_button("play", "Run QA", "#ffffff")
        } else {
            icon_button("tools", "Calibrate", "#160d05")
        };
        start.add_css_class(if qa { "rk-qa-run" } else { "primary" });
        start.set_sensitive(false);
        idle.append(&start);
        let advanced = Button::with_label("Advanced");
        advanced.add_css_class("rk-options");
        advanced.set_sensitive(false);
        if !qa {
            idle.append(&advanced);
        }
        let consent = gtk::CheckButton::new();
        consent.add_css_class("rk-consent");
        let proceed = Button::new();
        proceed.add_css_class("rk-stop");
        proceed.set_sensitive(false);
        consent.set_visible(false);
        proceed.set_visible(false);
        if !qa {
            idle.append(&consent);
            idle.append(&proceed);
        }
        let live = column(12);
        live.set_visible(false);
        body.append(&live);
        let name = label("", "rk-warn");
        let stage = label("", "rk-pose-title");
        let detail = label("", "rk-caption");
        let spinner = gtk::Spinner::new();
        spinner.set_size_request(32, 32);
        spinner.set_halign(gtk::Align::Center);
        live.append(&spinner);
        live.append(&name);
        live.append(&stage);
        live.append(&detail);
        live.append(&label(
            "Stay on this screen. Keep clear until all motion stops.",
            "rk-step",
        ));
        let stop = icon_button("stop", "Stop now", "#ffffff");
        stop.add_css_class("rk-stop");
        live.append(&stop);
        let error = result_label("rk-error");
        error.set_visible(false);
        body.append(&error);

        let tests = qa.then(|| Tests::new(root, route));
        let guide = Rc::new(Self {
            qa,
            status: RefCell::default(),
            pending: Cell::new(false),
            generation: Cell::new(0),
            started: RefCell::default(),
            lease: RefCell::default(),
            card,
            preview,
            idle,
            heading,
            result,
            warning,
            start,
            advanced,
            consent,
            proceed,
            consent_epoch: RefCell::default(),
            live,
            name,
            stage,
            detail,
            stop,
            error,
            spinner,
            tests,
        });
        guide.bind(&guide.start, if qa { Job::Qa } else { Job::Standard });
        let weak = Rc::downgrade(&guide);
        guide.advanced.connect_clicked(move |_| {
            if let Some(g) = weak.upgrade().filter(|g| g.ready()) {
                g.advanced_dialog();
            }
        });
        let weak = Rc::downgrade(&guide);
        guide.proceed.connect_clicked(move |button| {
            let Some(g) = weak.upgrade() else { return };
            if !button.is_mapped() || !g.consent.is_active() || !g.ready() {
                return;
            }
            let state = g.status.borrow();
            let s = state.fresh();
            let Some(job) = measured_job(s) else { return };
            let epoch = g.consent_epoch.borrow().clone();
            if epoch != text(&s["epoch"]) {
                return;
            }
            drop(state);
            g.consent.set_active(false);
            g.run(job, &epoch, true);
        });
        let weak = Rc::downgrade(&guide);
        guide.stop.connect_clicked(move |_| {
            if let Some(g) = weak.upgrade() {
                g.stop();
            }
        });
        if let Some(tests) = &guide.tests {
            tests.bind(&guide);
        }
        let weak = Rc::downgrade(&guide);
        bridge::poll(root, 350, json!({"op":"status"}), move |result| {
            let Some(g) = weak.upgrade() else { return };
            g.status.borrow_mut().set(result);
            let state = g.status.borrow();
            let s = state.fresh();
            if s.is_null() {
                g.interrupt();
            } else if !s["maintenance"].is_null()
                && !running(s)
                && s["epoch"] != *g.started.borrow()
                && available(s)
                && g.active()
            {
                g.invalidate();
            }
            g.render();
        });
        guide
    }

    pub(super) fn active(&self) -> bool {
        self.card.is_mapped() && !self.lease.borrow().is_empty()
    }

    pub(super) fn interrupt(&self) {
        self.started.borrow_mut().clear();
        // Never cancel someone else's work on a passive page. On focus loss
        // cancel only this screen's local job and also stop lease renewal.
        let token = self.lease.take();
        self.invalidate();
        if !token.is_empty() {
            let epoch = self.status.borrow().value["epoch"].clone();
            release(
                json!({"op":"stop","session":token,"confirmed":true,"epoch":epoch}),
                |_| {},
            );
        }
    }

    fn invalidate(&self) {
        self.generation.set(self.generation.get() + 1);
        self.pending.set(false);
        self.lease.borrow_mut().clear();
        self.consent.set_active(false);
        self.consent_epoch.borrow_mut().clear();
        self.preview.clear();
    }

    fn advanced_dialog(self: &Rc<Self>) {
        let state = self.status.borrow();
        let s = state.fresh();
        if !Job::Full.allowed(s) {
            notice(
                &self.error,
                "Advanced calibration needs an idle robot and configured lift.",
            );
            return;
        }
        let epoch = text(&s["epoch"]).to_owned();
        drop(state);
        self.confirm(Job::Full, epoch);
    }

    fn bind(self: &Rc<Self>, button: &Button, job: Job) {
        let weak = Rc::downgrade(self);
        button.connect_clicked(move |_| {
            if let Some(g) = weak.upgrade() {
                let status = g.status.borrow();
                let s = status.fresh();
                if !g.qa && g.ready() {
                    if let Some(request) = capture_request(job, s) {
                        g.started.replace(text(&s["epoch"]).to_owned());
                        drop(status);
                        scroll_to(&g.card, false);
                        g.dispatch(request, false);
                        return;
                    }
                }
                if !g.ready() || !job.allowed(s) {
                    return;
                }
                let epoch = text(&s["epoch"]).to_owned();
                drop(status);
                if job.moving() || job == Job::Standard || job == Job::Section("audio") {
                    g.confirm(job, epoch);
                } else {
                    g.run(job, &epoch, false);
                }
            }
        });
    }

    fn ready(&self) -> bool {
        bridge::interactive()
            && self.card.is_mapped()
            && !crate::idle::sleeping()
            && !self.pending.get()
            && !self.active()
    }

    fn confirm(self: &Rc<Self>, job: Job, epoch: String) {
        let view = column(12);
        let (headline, warning, action) = match job {
            Job::Full => (
                "Advanced calibration".to_owned(),
                "Torque off. Both arms may move together. Replaces motor settings.",
                "Calibrate",
            ),
            Job::Qa => (
                "Run QA?".to_owned(),
                "Arms, lift and wheels move. Full calibration if no profile exists.",
                "Run QA",
            ),
            Job::Section("audio") => (
                "Test audio?".to_owned(),
                "Test the speaker and microphone.",
                "Test audio",
            ),
            Job::Section("calibration") => (
                "Check calibration?".to_owned(),
                "Without a profile, the lift and arms move to their limits.",
                "Start test",
            ),
            Job::Section(key) => {
                let Some((title, description)) = section(key) else {
                    return;
                };
                (format!("Test {title}?"), description, "Start test")
            }
            Job::Standard => (
                "Standard calibration".to_owned(),
                "Torque may release. Hold the pictured pose.",
                "Calibrate",
            ),
        };
        view.append(&label(warning, "rk-warn"));
        if matches!(job, Job::Qa | Job::Section("audio")) {
            view.append(&label(
                "Mic listens for tones for 3 seconds. Nothing saved.",
                "rk-step",
            ));
        }
        if job != Job::Section("audio") {
            view.append(&label(
                "Support arms. Stay clear. Keep cutoff in reach.",
                "rk-step",
            ));
        }
        let check = gtk::CheckButton::new();
        check.add_css_class("rk-consent");
        let consent = match job {
            Job::Section("audio") => "Allow sound test.",
            Job::Standard => "Arms supported in position.",
            Job::Full => "Robot secure. Arm paths clear of each other.",
            Job::Qa | Job::Section("calibration") => {
                "Posed on stand, wheels raised. Calibrate if needed."
            }
            _ => "Robot secured on stand, wheels raised.",
        };
        check.set_child(Some(&label(consent, "rk-step")));
        view.append(&check);
        let line = row(10);
        line.set_homogeneous(true);
        view.append(&line);
        let cancel = Button::with_label("Cancel");
        cancel.connect_clicked(|_| navigate("close"));
        line.append(&cancel);
        let start = Button::with_label(action);
        start.add_css_class(if job == Job::Qa {
            "rk-qa-run"
        } else if job == Job::Full {
            "primary"
        } else {
            "rk-stop"
        });
        start.set_sensitive(false);
        line.append(&start);
        modal(&headline, 565, view.upcast());
        let generation = self.generation.get();
        let target = start.downgrade();
        let consent = check.downgrade();
        let original = epoch.clone();
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(100), move || {
            let (Some(g), Some(b), Some(c)) = (weak.upgrade(), target.upgrade(), consent.upgrade())
            else {
                return glib::ControlFlow::Break;
            };
            let status = g.status.borrow();
            let s = status.fresh();
            if g.generation.get() != generation
                || !g.ready()
                || s["epoch"] != original
                || !job.allowed(s)
            {
                b.set_sensitive(false);
                c.set_sensitive(false);
                b.set_label("State changed");
                return glib::ControlFlow::Break;
            }
            b.set_sensitive(c.is_active());
            glib::ControlFlow::Continue
        });
        let weak = Rc::downgrade(self);
        start.connect_clicked(move |b| {
            if !check.is_active() || !b.is_mapped() {
                return;
            }
            b.set_sensitive(false);
            navigate("close");
            if let Some(g) = weak.upgrade().filter(|g| g.generation.get() == generation) {
                g.run(job, &epoch, true);
            }
        });
    }

    fn run(self: &Rc<Self>, job: Job, epoch: &str, confirmed: bool) {
        let request = job.request(self.status.borrow().fresh(), epoch, confirmed);
        let Some(request) = request.filter(|_| self.ready()) else {
            notice(
                &self.error,
                "Robot state changed. Review the current pose and confirm again.",
            );
            return;
        };
        self.started.replace(epoch.to_owned());
        scroll_to(&self.card, false);
        self.dispatch(request, false);
    }

    fn stop(self: &Rc<Self>) {
        let status = self.status.borrow();
        let s = status.fresh();
        if !bridge::interactive() || !self.card.is_mapped() || (!running(s) && !self.active()) {
            return;
        }
        let mut request = json!({"op":"stop","confirmed":true,"epoch":s["epoch"]});
        if self.active() {
            request["session"] = json!(*self.lease.borrow());
        }
        drop(status);
        self.dispatch(request, true);
    }

    fn dispatch(self: &Rc<Self>, request: Value, stopping: bool) {
        self.invalidate();
        let generation = self.generation.get();
        self.pending.set(true);
        notice(&self.error, "");
        self.render();
        let weak = Rc::downgrade(self);
        let done = move |result: Result<Value, String>| {
            let Some(g) = weak
                .upgrade()
                .filter(|g| g.generation.get() == generation && g.card.is_mapped())
            else {
                return;
            };
            g.pending.set(false);
            match result {
                Ok(reply) if !stopping => {
                    let token = text(&reply["session"]);
                    if token.is_empty() {
                        failure_notice(&g.error, "Maintenance session unavailable.");
                    } else {
                        g.lease.replace(token.to_owned());
                        g.pulse(generation);
                    }
                }
                Ok(_) => (),
                Err(e) => {
                    g.started.borrow_mut().clear();
                    failure_notice(
                        &g.error,
                        if g.qa {
                            &e
                        } else if stopping {
                            "Stop unconfirmed. Keep clear and use the power cutoff."
                        } else {
                            "Couldn’t start calibration. Check the robot and try again."
                        },
                    );
                }
            }
            g.render();
        };
        if stopping && request.get("session").is_some() {
            release(request, done);
        } else {
            bridge::call(request, done);
        }
    }

    // A pulse belongs to exactly one local, uninterrupted view. A late reply
    // must never renew a job after leaving and reopening this page.
    fn pulse(self: &Rc<Self>, generation: u64) {
        if self.generation.get() != generation || !self.active() {
            return;
        }
        if self.status.borrow().fresh().is_null() || crate::idle::sleeping() {
            self.interrupt();
            self.render();
            return;
        }
        let weak = Rc::downgrade(self);
        bridge::call(
            json!({"op":"maintenancePulse","session":*self.lease.borrow()}),
            move |result| {
                let Some(g) = weak
                    .upgrade()
                    .filter(|g| g.generation.get() == generation && g.active())
                else {
                    return;
                };
                let Ok(reply) = result else {
                    g.invalidate();
                    g.render();
                    return;
                };
                if g.qa && running(g.status.borrow().fresh()) {
                    g.preview.frame(&reply);
                    if !text(&reply["stage"]).is_empty() {
                        g.stage.set_text(text(&reply["stage"]));
                    }
                }
                glib::timeout_add_local_once(Duration::from_millis(250), move || {
                    if let Some(g) = weak.upgrade() {
                        g.pulse(generation);
                    }
                });
            },
        );
    }

    fn render(&self) {
        let status = self.status.borrow();
        let s = status.fresh();
        let report = &s["maintenance"];
        let busy = self.pending.get() || running(s) || self.active();
        self.spinner.set_spinning(busy);
        self.idle.set_visible(!busy);
        self.live.set_visible(busy);
        let title = match text(&report["job"]) {
            "inspectCalibration" => "Advanced measurement",
            "homeCalibration" => "Calibration",
            "homeFull" | "full" => "Full calibration",
            "untorque" => "Arm torque release",
            "qa" => "Robot QA",
            _ => "Calibration",
        };
        let key = text(&report["section"]);
        let part = section(key).map(|(name, _)| name);
        let name = part.unwrap_or(title);
        if busy {
            let title = if !self.qa && !running(s) {
                "Calibration"
            } else {
                name
            };
            self.name.set_text(&title.to_uppercase());
            self.stage
                .set_text(if s["stopping"] == true && s["mode"] != "observe" {
                    "Stopping…"
                } else if !self.qa && (!running(s) || report["job"] == "homeCalibration") {
                    "Calibrating…"
                } else if running(s) {
                    text(&report["stage"])
                } else {
                    "Preparing hardware…"
                });
            notice(
                &self.detail,
                if self.qa { text(&report["detail"]) } else { "" },
            );
            self.stop
                .set_sensitive(bridge::interactive() && !self.pending.get());
        } else {
            let relevant = (self.qa
                || (!self.started.borrow().is_empty() && s["epoch"] != *self.started.borrow()))
                && report["result"].is_string()
                && report["job"] != "untorque"
                && self.qa == (report["job"] == "qa");
            let passed = relevant && report["result"] == "passed";
            style(&self.heading, "rk-good", passed);
            let measured = relevant && report["result"] == "measured";
            let inspected = relevant && report["result"] == "inspected";
            let heading = if inspected {
                "Inspection complete".to_owned()
            } else if measured {
                "Pose measured".to_owned()
            } else if passed {
                if let Some(name) = part {
                    format!("{name} test complete")
                } else if self.qa {
                    "QA checks complete".to_owned()
                } else {
                    format!("{title} complete")
                }
            } else {
                "Match this pose".to_owned()
            };
            self.heading.set_text(&heading);
            let result = if inspected {
                "Inspection complete. Align both arms and tap Calibrate.".to_owned()
            } else if !self.qa && relevant && !passed && !measured {
                calibration_message(report).to_owned()
            } else if measured {
                "Measurement only. Calibration has not been saved.".to_owned()
            } else if passed && self.qa && key == "wheels" {
                "Commands sent. Verify wheel rotation visually.".to_owned()
            } else if passed && self.qa && key.is_empty() {
                "Verify wheel rotation and camera views visually.".to_owned()
            } else if relevant && !passed {
                let error = report["error"]
                    .as_str()
                    .filter(|e| !e.is_empty())
                    .unwrap_or("Test stopped.");
                format!("{name}: {error}")
            } else {
                String::new()
            };
            if relevant && report["result"] == "failed" {
                failure_notice(&self.result, &result);
            } else {
                notice(&self.result, &result);
            }
            style(
                &self.result,
                "rk-error",
                relevant && !passed && !measured && !inspected,
            );
            let next = measured_job(s).filter(|_| relevant && !self.qa && self.ready());
            self.consent.set_visible(next.is_some());
            self.proceed.set_visible(next.is_some());
            let epoch = text(&s["epoch"]);
            if next.is_none() || self.consent_epoch.borrow().as_str() != epoch {
                self.consent.set_active(false);
                self.consent_epoch.borrow_mut().clear();
                if let Some(job) = next {
                    self.consent_epoch.replace(epoch.to_owned());
                    let (notice, action) = if job == Job::Full {
                        ("Pose and servo writes confirmed. Both arms supported, paths clear, base secure, cutoff nearby.", "Calibrate")
                    } else {
                        ("Both arms are supported for torque release. The area is clear and cutoff within reach.", "Release torque & calibrate")
                    };
                    self.consent.set_child(Some(&label(notice, "rk-step")));
                    self.proceed.set_label(action);
                }
            }
            self.proceed
                .set_sensitive(next.is_some() && self.consent.is_active());
            let blocked = if s.is_null() {
                "Robot service unavailable."
            } else if !supported(s) {
                "Update the robot runtime to use this screen."
            } else if !available(s) {
                "Stop the active robot session first."
            } else if !self.qa && s["lift_configured"] == false {
                "Advanced requires lift setup."
            } else if motion_allowed(s) && s["lift_configured"] == false {
                "Advanced calibration and lift or wheel tests require verified GPIO setup."
            } else if !motion_allowed(s) && self.qa {
                "Motor maintenance is disabled on this robot. Individual sensor tests are available below."
            } else if !motion_allowed(s) {
                "Motor maintenance is disabled on this robot."
            } else {
                ""
            };
            notice(&self.warning, blocked);
            let job = if self.qa { Job::Qa } else { Job::Standard };
            self.start.set_sensitive(self.ready() && job.allowed(s));
            self.advanced
                .set_sensitive(self.ready() && current(s) && available(s) && s["stopping"] != true);
        }
        if let Some(tests) = &self.tests {
            tests.render(s, self.ready());
        }
    }
}

fn picture(bytes: &'static [u8]) -> gtk::Picture {
    let image = gtk::Picture::new();
    image.set_can_shrink(true);
    image.set_content_fit(gtk::ContentFit::Contain);
    if let Ok(texture) = gdk::Texture::from_bytes(&glib::Bytes::from_static(bytes)) {
        image.set_paintable(Some(&texture));
    }
    image
}

fn numbered(i: usize, child: &impl IsA<gtk::Widget>) -> Panel {
    let line = row(8);
    let n = Label::new(Some(&i.to_string()));
    n.set_valign(gtk::Align::Start);
    n.add_css_class("rk-number");
    line.append(&n);
    line.append(child);
    line
}

fn result_label(style: &str) -> Label {
    let result = label("", style);
    result.connect_activate_link(|_, uri| {
        if uri == "logs" {
            navigate("logs");
        }
        glib::Propagation::Stop
    });
    result
}

fn failure_markup(message: &str) -> String {
    format!(
        "{}  <a href=\"logs\">View robot logs</a>",
        glib::markup_escape_text(message)
    )
}

fn failure_notice(result: &Label, message: &str) {
    let markup = failure_markup(message);
    if result.label() != markup.as_str() {
        result.set_markup(&markup);
    }
    result.set_visible(true);
}

#[cfg(test)]
#[test]
fn error_text_cannot_inject_links() {
    let markup = failure_markup("Motor <3> & <a href='bad'>test</a>");
    assert_eq!(markup.matches("<a ").count(), 1);
    assert!(markup.contains("Motor &lt;3&gt; &amp;"));
    assert!(markup.ends_with("<a href=\"logs\">View robot logs</a>"));
}

fn calibration_message(report: &Value) -> &'static str {
    if report["result"] == "cancelled" {
        return "Calibration stopped.";
    }
    let error = text(&report["error"]).to_lowercase();
    if error.contains("recovery") || error.contains("pending") {
        "Recovery needed. Keep motors off."
    } else if error.contains("torque") {
        "Support both arms and check that torque is off."
    } else if error.contains("timed out") || error.contains("timeout") {
        "A motor didn’t respond. Check connections and retry."
    } else if error.contains("pose") || error.contains("fixture") || error.contains("alignment") {
        "Match the picture and hold both arms still."
    } else {
        "Calibration stopped."
    }
}

pub(super) fn saved_values(root: &Panel) -> Panel {
    let wrapper = column(8);
    wrapper.add_css_class("card");
    let table = column(10);
    wrapper.append(&disclosure("Saved calibration values", &table));
    wrapper.append(&table);
    root.append(&wrapper);
    let generation = Rc::new(Cell::new(0_u64));
    let token = generation.clone();
    table.connect_unmap(move |_| token.set(token.get() + 1));
    table.connect_map(move |w| {
        while let Some(child) = w.first_child() {
            w.remove(&child);
        }
        w.append(&label("Loading…", "rk-caption"));
        let weak = w.downgrade();
        let generation = generation.clone();
        let current = generation.get();
        bridge::call(
            json!({"op":"calibration","include_values":true}),
            move |result| {
                let Some(table) = weak.upgrade().filter(|_| generation.get() == current) else {
                    return;
                };
                while let Some(child) = table.first_child() {
                    table.remove(&child);
                }
                let Ok(values) = result else {
                    table.append(&label("Could not read saved calibration.", "rk-error"));
                    return;
                };
                table.append(&label(
                    "Saved encoder values in ticks. These are not live positions.",
                    "rk-caption",
                ));
                for (side, name) in [("left", "Left arm"), ("right", "Right arm")] {
                    table.append(&label(name, "rk-bold"));
                    let Some(joints) = values[side]["joints"].as_object() else {
                        table.append(&label("No complete calibration saved.", "rk-caption"));
                        continue;
                    };
                    let grid = gtk::Grid::builder()
                        .column_spacing(12)
                        .row_spacing(7)
                        .build();
                    for (i, heading) in ["Joint", "ID", "Mode", "Offset", "Min", "Max"]
                        .iter()
                        .enumerate()
                    {
                        grid.attach(&label(heading, "rk-bold"), i as i32, 0, 1, 1);
                    }
                    for (i, (joint, values)) in joints.iter().enumerate() {
                        let j = i as i32 + 1;
                        let title = Label::new(Some(&joint.replace('_', " ")));
                        title.set_xalign(0.);
                        title.add_css_class("rk-step");
                        grid.attach(&title, 0, j, 1, 1);
                        for (k, key) in [
                            "id",
                            "drive_mode",
                            "homing_offset",
                            "range_min",
                            "range_max",
                        ]
                        .iter()
                        .enumerate()
                        {
                            let cell = Label::new(Some(&values[*key].to_string()));
                            cell.set_xalign(0.);
                            cell.add_css_class("rk-caption");
                            grid.attach(&cell, k as i32 + 1, j, 1, 1);
                        }
                    }
                    table.append(&grid);
                }
            },
        );
    });
    wrapper
}
