use super::*;

const SECTIONS: [(&str, &str, &str); 9] = [
    (
        "calibration",
        "Calibration",
        "Standard → full reset → standard. Replaces saved ranges.",
    ),
    (
        "arms",
        "Arms and grippers",
        "Move and verify all 12 joints using saved calibration.",
    ),
    (
        "lift",
        "Lift",
        "Move up and down and check position feedback.",
    ),
    (
        "wheels",
        "Wheels",
        "Send six drive commands. Watch the wheels to confirm rotation.",
    ),
    ("imu", "IMU", "Check acceleration readings."),
    ("battery", "Battery", "Read pack voltage from the gauge."),
    (
        "audio",
        "Audio connections",
        "Detect the microphone and speakers. Use Audio to test sound.",
    ),
    ("lidar", "LiDAR", "Preview the front scanner’s returns."),
    (
        "cameras",
        "Cameras",
        "Preview three front cameras and both wrists.",
    ),
];

pub(super) fn section(key: &str) -> Option<(&'static str, &'static str)> {
    SECTIONS
        .iter()
        .find(|(k, _, _)| *k == key)
        .map(|&(_, name, info)| (name, info))
}

struct Test {
    key: &'static str,
    run: Button,
    result: Label,
    info: Label,
    description: &'static str,
}

pub(super) struct Tests {
    rows: Vec<Test>,
    count: Label,
    hint: Label,
    title: Label,
    history: Label,
    plan: Panel,
}

impl Tests {
    pub(super) fn new(root: &Panel, route: &str) -> Self {
        let card = column(8);
        card.add_css_class("card");
        root.append(&card);
        let header = row(8);
        let body = column(10);
        let open = disclosure("Individual tests", &body);
        open.set_hexpand(true);
        header.append(&open);
        let count = Label::new(Some("0 of 9 passed"));
        count.add_css_class("rk-caption");
        header.append(&count);
        card.append(&header);
        card.append(&body);
        let hint = label("", "rk-caption");
        body.append(&hint);
        let mut rows = Vec::new();
        for (key, title, description) in SECTIONS {
            body.append(&gtk::Separator::new(Orientation::Horizontal));
            let line = row(12);
            let left = column(4);
            let group = row(10);
            group.append(&label(title, "rk-bold"));
            let result = Label::new(Some("?  Not tested"));
            result.add_css_class("rk-caption");
            group.append(&result);
            left.append(&group);
            let info = label(description, "rk-caption");
            left.append(&info);
            line.append(&left);
            let run = Button::with_label("Test");
            run.set_sensitive(false);
            run.set_tooltip_text(Some(&format!("Test {title}")));
            run.set_valign(gtk::Align::Center);
            run.set_width_request(84);
            line.append(&run);
            body.append(&line);
            if route.strip_prefix("qa-") == Some(key) {
                body.set_visible(true);
                line.add_tick_callback(|w, _| {
                    if w.height() == 0 {
                        return glib::ControlFlow::Continue;
                    }
                    scroll_to(w, true);
                    glib::ControlFlow::Break
                });
            }
            rows.push(Test {
                key,
                run,
                result,
                info,
                description,
            });
        }
        let sequence = column(12);
        sequence.add_css_class("card");
        root.append(&sequence);
        let title = label("QA sequence", "rk-title");
        sequence.append(&title);
        let plan = column(12);
        sequence.append(&plan);
        let history = label("", "rk-caption");
        history.set_visible(false);
        sequence.append(&history);
        for (i, (name, description)) in [
            (
                "Calibration",
                "Standard → full reset → standard. Left arm first, then right.",
            ),
            (
                "Arms and lift",
                "Check all 12 joints including grippers, then raise and lower the lift.",
            ),
            (
                "Wheels",
                "Forward and back, strafe both ways, turn both ways.",
            ),
            (
                "Sensors and audio",
                "Check IMU, battery and audio connections. View the live LiDAR scan.",
            ),
            (
                "Cameras",
                "Preview the three front cameras and both wrists.",
            ),
        ]
        .iter()
        .enumerate()
        {
            let content = column(3);
            content.append(&label(name, "rk-bold"));
            content.append(&label(description, "rk-caption"));
            plan.append(&numbered(i + 1, &content));
        }
        Self {
            rows,
            count,
            hint,
            title,
            history,
            plan,
        }
    }

    pub(super) fn bind(&self, guide: &Rc<Guide>) {
        for row in &self.rows {
            guide.bind(&row.run, Job::Section(row.key));
        }
    }

    pub(super) fn render(&self, s: &Value, ready: bool) {
        let mut passed = 0;
        for row in &self.rows {
            let item = &s["qa_results"][row.key];
            let result = text(&item["result"]);
            if result == "passed" {
                passed += 1;
            }
            notice(
                &row.result,
                match result {
                    "passed" if row.key == "wheels" => "✓  Commands sent",
                    "passed" => "✓  Passed",
                    "failed" => "×  Failed",
                    "running" => "…  Running",
                    "cancelled" => "■  Stopped",
                    _ => "?  Not tested",
                },
            );
            style(&row.result, "rk-good", result == "passed");
            style(&row.result, "rk-error", result == "failed");
            notice(
                &row.info,
                item["reason"]
                    .as_str()
                    .filter(|s| !s.is_empty())
                    .unwrap_or(row.description),
            );
            row.run
                .set_sensitive(ready && Job::Section(row.key).allowed(s));
        }
        notice(
            &self.count,
            &format!("{passed} of {} passed", self.rows.len()),
        );
        notice(
            &self.hint,
            if s["qa_sections"].is_array() {
                "Results reset when the host restarts or a new full QA begins."
            } else {
                "Update the robot runtime to run individual tests."
            },
        );
        let report = &s["maintenance"];
        let history = report["history"]
            .as_array()
            .filter(|list| !list.is_empty() && report["job"] == "qa");
        self.plan.set_visible(history.is_none());
        notice(
            &self.title,
            if history.is_some() {
                "QA activity"
            } else {
                "QA sequence"
            },
        );
        if let Some(list) = history {
            let lines = list
                .iter()
                .enumerate()
                .rev()
                .map(|(i, v)| format!("{}.  {}", i + 1, text(v)))
                .collect::<Vec<_>>()
                .join("\n\n");
            notice(&self.history, &lines);
        } else {
            self.history.set_visible(false);
        }
    }
}

type Points = Vec<(f64, f64)>;

pub(super) struct Preview {
    pose: gtk::Picture,
    camera: gtk::Picture,
    scanner: Panel,
    scan: gtk::DrawingArea,
    points: Rc<RefCell<Points>>,
    last: RefCell<String>,
}

impl Preview {
    pub(super) fn new(card: &gtk::Grid) -> Self {
        let visual = gtk::Overlay::builder()
            .height_request(300)
            .hexpand(true)
            .build();
        visual.add_css_class("rk-visual");
        card.attach(&visual, 0, 0, 12, 1);
        let background = gtk::DrawingArea::new();
        background.set_draw_func(|_, cr, w, h| {
            let (w, h) = (w as f64, h as f64);
            let glow = gtk::cairo::RadialGradient::new(
                w / 2.,
                h / 2.,
                0.,
                w / 2.,
                h / 2.,
                w.max(h) * 0.67,
            );
            glow.add_color_stop_rgb(0., 0.31, 0.42, 0.55);
            glow.add_color_stop_rgb(0.57, 0.16, 0.27, 0.38);
            glow.add_color_stop_rgb(1., 0.09, 0.16, 0.25);
            let _ = cr.set_source(&glow);
            let _ = cr.paint();
            cr.set_source_rgba(0.64, 0.76, 0.94, 0.07);
            cr.set_line_width(1.);
            for x in (0..w as i32).step_by(24) {
                let x = x as f64 + 0.5;
                cr.move_to(x, 0.);
                cr.line_to(x, h);
            }
            for y in (0..h as i32).step_by(24) {
                let y = y as f64 + 0.5;
                cr.move_to(0., y);
                cr.line_to(w, y);
            }
            let _ = cr.stroke();
        });
        visual.set_child(Some(&background));
        let pose = picture(include_bytes!(concat!(
            env!("OUT_DIR"),
            "/calibration-pose.png"
        )));
        pose.set_alternative_text(Some("Front view with shoulder pans aligned with the arm inserts, arms straight down and grippers in line with each arm."));
        let camera = gtk::Picture::new();
        camera.set_can_shrink(true);
        camera.set_content_fit(gtk::ContentFit::Contain);
        camera.set_visible(false);
        for p in [&pose, &camera] {
            p.set_margin_top(16);
            p.set_margin_bottom(16);
            p.set_margin_start(16);
            p.set_margin_end(16);
            visual.add_overlay(p);
        }

        let scanner = column(6);
        scanner.set_visible(false);
        visual.add_overlay(&scanner);
        let scan = gtk::DrawingArea::builder()
            .vexpand(true)
            .hexpand(true)
            .build();
        scanner.append(&scan);
        let note = Label::new(Some("1 metre per ring"));
        note.add_css_class("rk-small");
        note.set_margin_bottom(12);
        scanner.append(&note);
        let points = Rc::new(RefCell::new(Points::new()));
        let returns = points.clone();
        scan.set_draw_func(move |_, cr, w, h| {
            let scale = w.min(h) as f64 / 220.;
            if scale <= 0. {
                return;
            }
            cr.translate(w as f64 / 2., h as f64 / 2.);
            cr.scale(scale, scale);
            cr.set_source_rgba(1., 1., 1., 0.22);
            cr.set_line_width(1.);
            for r in 1..=5 {
                cr.new_sub_path();
                cr.arc(0., 0., 20. * r as f64, 0., std::f64::consts::TAU);
            }
            cr.move_to(0., -100.);
            cr.line_to(0., 100.);
            cr.move_to(-100., 0.);
            cr.line_to(100., 0.);
            let _ = cr.stroke();
            cr.set_source_rgb(0.98, 0.57, 0.24);
            cr.move_to(0., -6.);
            cr.line_to(4., 3.);
            cr.line_to(0., 1.);
            cr.line_to(-4., 3.);
            cr.close_path();
            let _ = cr.fill();
            cr.set_source_rgb(0.37, 0.90, 0.71);
            for &(x, y) in returns.borrow().iter() {
                cr.new_sub_path();
                cr.arc(x, y, 1.7, 0., std::f64::consts::TAU);
            }
            let _ = cr.fill();
        });
        Self {
            pose,
            camera,
            scanner,
            scan,
            points,
            last: RefCell::default(),
        }
    }

    pub(super) fn clear(&self) {
        self.pose.set_visible(true);
        self.scanner.set_visible(false);
        self.camera.set_visible(false);
        self.camera.set_paintable(None::<&gdk::Texture>);
        self.last.borrow_mut().clear();
        self.points.borrow_mut().clear();
    }

    pub(super) fn frame(&self, frame: &Value) {
        let image = text(&frame["image"]);
        if !image.is_empty() && image.len() <= 96 * 1024 && !image.contains('\0') {
            if image == *self.last.borrow() {
                return;
            }
            let bytes = glib::Bytes::from_owned(glib::base64_decode(image));
            if let Ok(texture) = gdk::Texture::from_bytes(&bytes) {
                self.camera.set_paintable(Some(&texture));
                self.camera
                    .set_alternative_text(Some(text(&frame["stage"])));
                self.last.replace(image.to_owned());
                self.camera.set_visible(true);
                self.pose.set_visible(false);
                self.scanner.set_visible(false);
                return;
            }
        }
        self.clear();
        if let Some(points) = frame["points"].as_array() {
            self.points.replace(scan_points(points));
            self.pose.set_visible(false);
            self.scanner.set_visible(true);
            self.scan.queue_draw();
        }
    }
}

fn scan_points(points: &[Value]) -> Points {
    points
        .iter()
        .take(1024)
        .filter_map(|p| {
            let a = p[0].as_f64()?.to_radians();
            let m = p[1].as_f64()?;
            (a.is_finite() && m > 0. && m <= 5.).then(|| (20. * m * a.sin(), -20. * m * a.cos()))
        })
        .collect()
}

#[test]
fn lidar_is_local_bounded_and_forward_is_up() {
    let scan = json!([[0, 5], [90, 1], [0, 5.1], [0, -1], [90, null], []]);
    let points = scan_points(scan.as_array().unwrap());
    assert_eq!(points.len(), 2);
    assert_eq!(points[0], (0., -100.));
    assert!((points[1].0 - 20.).abs() < 0.001);
    assert_eq!(scan_points(&vec![json!([90, 1]); 1030]).len(), 1024);
}
