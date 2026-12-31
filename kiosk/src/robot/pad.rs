use super::*;

const KEYS: [(&str, &str); 13] = [
    ("wa", "↖ NW"),
    ("w", "↑ Forward"),
    ("wd", "↗ NE"),
    ("a", "← Left"),
    ("", "Stop movement"),
    ("d", "→ Right"),
    ("sa", "↙ SW"),
    ("s", "↓ Back"),
    ("sd", "↘ SE"),
    ("q", "Lift up"),
    ("e", "Lift down"),
    ("z", "↶ Turn left"),
    ("x", "↷ Turn right"),
];
const SPEED: [&str; 3] = ["Slow", "Medium", "Fast"];
const MODES: [&str; 2] = ["Hold to drive", "Tap to latch"];

#[derive(Default)]
struct Session {
    token: String,
    profile: Option<Value>,
    epoch: String,
}

#[derive(Default)]
struct Input {
    seq: u64,
    press: u64,
    key: &'static str,
    in_flight: bool,
}

impl Input {
    // Releases use the same press and a newer sequence. A late renewal
    // cannot restart a released command, even across worker threads.
    fn packet(&mut self, session: &str, speed: usize, begin: bool) -> Value {
        self.seq += 1;
        if begin {
            self.press += 1;
        }
        self.in_flight = !self.key.is_empty();
        let time = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap_or_default()
            .as_millis();
        json!({"op":"drive","session":session,"seq":self.seq,"press":self.press,
            "key":self.key,"speed":speed,"begin":begin,"time":time})
    }
}

pub(super) struct Pad {
    status: Rc<RefCell<Status>>,
    session: RefCell<Session>,
    input: RefCell<Input>,
    // Keep physical presses separate from the active chord. When focus
    // changes, a keyboard repeat must not count as a fresh press.
    down: RefCell<Vec<gdk::Key>>,
    keys: RefCell<Vec<&'static str>>,
    latched: Cell<bool>,
    speed: Cell<usize>,
    card: Panel,
    hint: Label,
    blocked: Label,
    manual: Panel,
    buttons: Vec<Button>,
    modes: Vec<Button>,
    speeds: Vec<Button>,
    options: Button,
    error: Label,
}

impl Pad {
    pub(super) fn new(root: &Panel, status: Rc<RefCell<Status>>) -> Rc<Self> {
        let card = column(12);
        card.add_css_class("card");
        card.set_visible(false);
        root.append(&card);
        card.append(&label("Steering", "rk-title"));
        let blocked = label("", "rk-caption");
        card.append(&blocked);
        let manual = column(10);
        manual.set_focusable(true);
        card.append(&manual);
        let hint = label("", "rk-caption");
        manual.append(&hint);
        let grid = gtk::Grid::builder()
            .column_spacing(8)
            .row_spacing(4)
            .column_homogeneous(true)
            .row_homogeneous(true)
            .build();
        grid.add_css_class("rk-pad");
        let buttons = KEYS
            .iter()
            .enumerate()
            .map(|(i, &(key, name))| {
                let b = Button::with_label(name);
                if key.is_empty() {
                    b.add_css_class("rk-stop");
                }
                let i = i as i32;
                if i < 9 {
                    grid.attach(&b, i % 3, 2 * (i / 3), 1, 2);
                } else {
                    grid.attach(&b, 3 + (i - 9) % 2, 3 * ((i - 9) / 2), 1, 3);
                }
                b
            })
            .collect::<Vec<_>>();
        manual.append(&grid);
        let options = Button::new();
        options.add_css_class("rk-options");
        manual.append(&options);
        let details = column(8);
        details.set_visible(false);
        details.append(&label("Use arrow keys or WASD to drive, Z / X to turn and Page Up / Page Down or Q / E for the linear actuator. Leaving this screen or losing focus stops movement.","rk-caption"));
        let group = |items: &[&str]| {
            let line = row(8);
            line.set_homogeneous(true);
            details.append(&line);
            items
                .iter()
                .map(|name| {
                    let b = Button::with_label(name);
                    line.append(&b);
                    b
                })
                .collect::<Vec<_>>()
        };
        let modes = group(&MODES);
        details.append(&label("Speed", "rk-bold"));
        let speeds = group(&SPEED);
        manual.append(&details);
        let error = label("", "rk-error");
        error.set_visible(false);
        card.append(&error);
        let pad = Rc::new(Self {
            status,
            session: RefCell::default(),
            input: RefCell::default(),
            down: RefCell::default(),
            keys: RefCell::default(),
            latched: Cell::new(false),
            speed: Cell::new(1),
            card,
            hint,
            blocked,
            manual,
            buttons,
            modes,
            speeds,
            options,
            error,
        });
        pad.options
            .connect_clicked(move |_| details.set_visible(!details.is_visible()));
        for (i, b) in pad.modes.iter().enumerate() {
            let weak = Rc::downgrade(&pad);
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.stop_input();
                    p.latched.set(i == 1);
                    p.paint();
                }
            });
        }
        for (i, b) in pad.speeds.iter().enumerate() {
            let weak = Rc::downgrade(&pad);
            b.connect_clicked(move |_| {
                if let Some(p) = weak.upgrade() {
                    p.stop_input();
                    p.speed.set(i);
                    p.paint();
                }
            });
        }
        let focus = gtk::EventControllerFocus::new();
        let weak = Rc::downgrade(&pad);
        focus.connect_leave(move |_| {
            if let Some(p) = weak.upgrade() {
                p.stop_input();
            }
        });
        pad.manual.add_controller(focus);
        for (&(key, _), b) in KEYS.iter().zip(&pad.buttons) {
            pad.bind_button(b, key);
        }
        pad.paint();
        pad
    }

    fn bind_button(self: &Rc<Self>, b: &Button, key: &'static str) {
        let gesture = gtk::GestureClick::new();
        gesture.set_button(1);
        gesture.set_propagation_phase(gtk::PropagationPhase::Capture);
        let weak = Rc::downgrade(self);
        gesture.connect_pressed(move |g, _, _, _| {
            if let Some(p) = weak.upgrade() {
                if key.is_empty() {
                    p.stop_input();
                    return;
                }
                if !p.latched.get() {
                    g.set_state(gtk::EventSequenceState::Claimed);
                    if let Some(w) = g.widget() {
                        w.grab_focus();
                    }
                    p.keys.borrow_mut().clear();
                    p.hold(key);
                }
            }
        });
        let weak = Rc::downgrade(self);
        gesture.connect_released(move |_, _, _, _| {
            if let Some(p) = weak.upgrade() {
                p.lift(key);
            }
        });
        let weak = Rc::downgrade(self);
        gesture.connect_cancel(move |_, _| {
            if let Some(p) = weak.upgrade() {
                p.lift(key);
            }
        });
        let weak = Rc::downgrade(self);
        gesture.connect_unpaired_release(move |_, _, _, _, _| {
            if let Some(p) = weak.upgrade() {
                p.lift(key);
            }
        });
        b.add_controller(gesture);
        let weak = Rc::downgrade(self);
        b.connect_has_focus_notify(move |b| {
            if !b.has_focus() {
                if let Some(p) = weak.upgrade() {
                    p.lift(key);
                }
            }
        });
        let weak = Rc::downgrade(self);
        b.connect_clicked(move |b| {
            if let Some(p) = weak.upgrade() {
                if key.is_empty() {
                    p.stop_input();
                } else if p.latched.get() {
                    b.grab_focus();
                    if p.input.borrow().key == key {
                        p.stop_input();
                    } else {
                        p.keys.borrow_mut().clear();
                        p.hold(key);
                    }
                }
            }
        });
    }

    fn lift(&self, key: &str) {
        if !self.latched.get() && self.input.borrow().key == key {
            self.stop_input();
        }
    }

    pub(super) fn issue(&self, token: &str, profile: Option<Value>) {
        self.disconnect();
        self.session.replace(Session {
            token: token.to_owned(),
            profile,
            epoch: String::new(),
        });
        self.latched.set(false);
        self.speed.set(1);
        notice(&self.error, "");
        self.paint();
    }

    pub(super) fn disconnect(&self) {
        self.stop_input();
        self.session.replace(Session::default());
    }

    pub(super) fn render(&self, s: &Value) {
        let valid = parts(s).is_some() && current(s);
        {
            let mut session = self.session.borrow_mut();
            if valid && actions(s) && !session.token.is_empty() && session.epoch.is_empty() {
                session.epoch = text(&s["epoch"]).to_owned();
            }
        }
        let lost = {
            let session = self.session.borrow();
            !valid
                || matches!(text(&control(s)["owner"]), "lan" | "cloud")
                || (!session.epoch.is_empty() && (s["epoch"] != session.epoch || !actions(s)))
                || session.profile.as_ref() != caps(s).get("connector")
        };
        if lost {
            self.disconnect();
        }
        let key = self.input.borrow().key;
        let session = self.session.borrow();
        if !key.is_empty() && !can_drive(s, &session.epoch, key) {
            self.stop_input();
        }
        // Keep the layout stable while starting. Never give the preview input
        // focus or accept a direction until the host confirms this session.
        let live = actions(s);
        self.card
            .set_visible(live || (valid && s["mode"] == "observe"));
        let message = if !live {
            ""
        } else if matches!(text(&control(s)["owner"]), "lan" | "cloud") {
            "The workstation owns this session. Stop and start actions to switch to touchscreen control."
        } else if drivers(s) {
            "Remote driver active. Wait for release."
        } else if session.token.is_empty() || !caps(s).is_object() || !valid {
            "Stop and start actions to use touchscreen controls after reopening this screen."
        } else {
            ""
        };
        notice(&self.blocked, message);
        self.manual.set_visible(message.is_empty());
        self.manual.set_sensitive(live && message.is_empty());
        for (&(key, _), b) in KEYS.iter().zip(&self.buttons) {
            b.set_sensitive(key.is_empty() || can_drive(s, &session.epoch, key));
        }
    }

    fn paint(&self) {
        let key = self.input.borrow().key;
        let speed = self.speed.get();
        let mode = usize::from(self.latched.get());
        for (&(dir, _), b) in KEYS.iter().zip(&self.buttons) {
            style(b, "rk-selected", !key.is_empty() && dir == key);
        }
        self.hint.set_text(if mode == 0 {
            "Hold to move. Release to stop."
        } else {
            "Tap to move. Tap again or Stop movement to stop."
        });
        self.options.set_label(&format!(
            "Drive options · {} · {}  ›",
            SPEED[speed], MODES[mode]
        ));
        for (i, b) in self.speeds.iter().enumerate() {
            b.set_sensitive(key.is_empty());
            style(b, "rk-selected", i == speed);
        }
        for (i, b) in self.modes.iter().enumerate() {
            style(b, "rk-selected", i == mode);
        }
    }

    fn allowed(&self, key: &str) -> bool {
        let session = self.session.borrow();
        self.manual.is_mapped()
            && self.manual.is_sensitive()
            && !crate::idle::sleeping()
            && !session.token.is_empty()
            && can_drive(self.status.borrow().fresh(), &session.epoch, key)
    }

    pub(super) fn is_held(&self) -> bool {
        !self.input.borrow().key.is_empty()
            && (!self.latched.get() || !self.keys.borrow().is_empty())
    }

    pub(super) fn key(self: &Rc<Self>, key: gdk::Key, down: bool) -> bool {
        let key = key.to_lower();
        if !down {
            self.down.borrow_mut().retain(|k| *k != key);
        }
        if !self.manual.is_mapped() || !self.manual.is_sensitive() {
            return false;
        }
        if key == gdk::Key::Escape {
            let active = !self.input.borrow().key.is_empty();
            self.stop_input();
            return active;
        }
        let enter = matches!(key, gdk::Key::Return | gdk::Key::KP_Enter | gdk::Key::space);
        let dir = if enter {
            let Some((&(k, _), _)) = KEYS.iter().zip(&self.buttons).find(|(_, b)| b.has_focus())
            else {
                return false;
            };
            if k.is_empty() {
                self.stop_input();
                return true;
            }
            k
        } else {
            match key {
                gdk::Key::w | gdk::Key::Up => "w",
                gdk::Key::a | gdk::Key::Left => "a",
                gdk::Key::s | gdk::Key::Down => "s",
                gdk::Key::d | gdk::Key::Right => "d",
                gdk::Key::q | gdk::Key::Page_Up => "q",
                gdk::Key::e | gdk::Key::Page_Down => "e",
                gdk::Key::z => "z",
                gdk::Key::x => "x",
                _ => return false,
            }
        };
        if down {
            if self.down.borrow().contains(&key) {
                return true;
            }
            self.down.borrow_mut().push(key);
            if !self.allowed(dir) {
                return false;
            }
            if enter && self.latched.get() {
                if self.input.borrow().key == dir {
                    self.stop_input();
                } else {
                    self.keys.borrow_mut().clear();
                    self.hold(dir);
                }
                return true;
            }
            // Drive initiated from the window's key controller must also
            // stop if keyboard focus subsequently leaves the controls.
            if !enter && self.keys.borrow().is_empty() && !self.manual.grab_focus() {
                self.stop_input();
                return true;
            }
            let mut keys = self.keys.borrow_mut();
            if !keys.contains(&dir) {
                keys.push(dir);
            }
        } else {
            let mut keys = self.keys.borrow_mut();
            if !keys.contains(&dir) {
                return false;
            }
            keys.retain(|k| *k != dir);
        }
        let next = chord(&self.keys.borrow());
        if next.is_empty() {
            self.release();
        } else {
            self.hold(next);
        }
        true
    }

    pub(super) fn stop_input(&self) {
        self.keys.borrow_mut().clear();
        self.release();
    }

    fn release(&self) {
        let mut input = self.input.borrow_mut();
        if input.key.is_empty() {
            return;
        }
        input.key = "";
        let packet = input.packet(&self.session.borrow().token, 0, false);
        drop(input);
        self.paint();
        let error = self.error.downgrade();
        release(packet, move |result| {
            if result.is_err() {
                if let Some(l) = error.upgrade() {
                    notice(&l, "Input interrupted. Stop the session.");
                }
            }
        });
    }

    fn hold(self: &Rc<Self>, key: &'static str) {
        if !self.allowed(key) {
            self.stop_input();
            return;
        }
        if self.input.borrow().key == key {
            return;
        }
        self.input.borrow_mut().key = key;
        self.paint();
        notice(&self.error, "");
        self.send(true);
        let press = self.input.borrow().press;
        let weak = Rc::downgrade(self);
        glib::timeout_add_local(Duration::from_millis(90), move || {
            let Some(p) = weak.upgrade() else {
                return glib::ControlFlow::Break;
            };
            let input = p.input.borrow();
            if input.press != press || input.key != key {
                return glib::ControlFlow::Break;
            }
            let busy = input.in_flight;
            drop(input);
            if !p.allowed(key) {
                p.stop_input();
                return glib::ControlFlow::Break;
            }
            if !busy {
                p.send(false);
            }
            glib::ControlFlow::Continue
        });
    }

    fn send(self: &Rc<Self>, begin: bool) {
        let mut input = self.input.borrow_mut();
        let packet = input.packet(&self.session.borrow().token, self.speed.get(), begin);
        let seq = input.seq;
        drop(input);
        let weak = Rc::downgrade(self);
        bridge::call(packet, move |result| {
            let Some(p) = weak.upgrade() else { return };
            if p.input.borrow().seq != seq {
                return;
            }
            p.input.borrow_mut().in_flight = false;
            if result.is_err() {
                p.stop_input();
                notice(
                    &p.error,
                    "Drive interrupted. Release and press again, or restart the session.",
                );
            }
        });
    }
}

#[test]
fn only_a_new_press_can_restart_after_release() {
    let mut input = Input {
        key: "w",
        ..Default::default()
    };
    let begin = input.packet("session", 1, true);
    let renew = input.packet("session", 1, false);
    input.key = "";
    let release = input.packet("session", 0, false);
    input.key = "w";
    let next = input.packet("session", 1, true);
    assert_eq!(begin["press"], renew["press"]);
    assert_eq!(release["press"], renew["press"]);
    assert_eq!(release["key"], "");
    assert_eq!(release["seq"], 3);
    assert_eq!(next["press"], 2);
    assert_eq!(next["seq"], 4);
}
