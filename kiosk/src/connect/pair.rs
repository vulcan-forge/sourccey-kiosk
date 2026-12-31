//! Robot-originated pairing. The proof stays in station.py. Only the public
//! code is ever displayed, and poll and confirm calls never overlap.
use super::*;
use std::{
    cell::Cell,
    time::{Duration, Instant},
};

type Root = glib::WeakRef<gtk::Box>;

pub(super) fn panel(quick: bool) -> gtk::Box {
    let root = col(12);
    root.add_css_class("card");
    root.add_css_class("cn-pair");
    if !quick {
        let title = row(10);
        title.append(&glyph("cloud", 20, "#fb923c"));
        title.append(&label("Pair robot", "cn-title"));
        root.append(&title);
    }
    let content = col(10);
    root.append(&content);
    let initial = Cell::new(quick);
    content.connect_map(move |w| load(w, initial.replace(false)));
    content.connect_unmap(clear);
    root
}
fn load(root: &gtk::Box, quick: bool) {
    clear(root);
    root.set_sensitive(true);
    let status = label("Checking registration…", "muted");
    root.append(&status);
    let active = status.downgrade();
    let owner = root.downgrade();
    bridge::call(json!({"op":"pairStatus"}), move |result| {
        let Some(root) = owner.upgrade() else { return };
        if !root.is_mapped() || active.upgrade().is_none() {
            return;
        }
        match result {
            Ok(info) if quick && info["status"] != "claimed" => start(&root, info),
            Ok(info) => summary(&root, info, ""),
            Err(e) => {
                clear(&root);
                root.append(&description(&e, "cn-feedback"));
                let retry = btn("Try again", "");
                click(&root, &retry, move |root| load(root, quick));
                root.append(&retry);
            }
        }
    });
}

fn summary(root: &gtk::Box, info: Value, error: &str) {
    clear(root);
    let feedback = alert();
    say(&feedback, error);
    root.append(&feedback);
    let claimed = info["status"] == "claimed";
    if claimed {
        root.append(&description(
            &format!("Paired with {}", text(&info["portal"])),
            "muted",
        ));
    } else {
        root.append(&description(
            "Show a code to connect this robot to Vulcan.",
            "muted",
        ));
    }
    let issue = btn(
        if claimed {
            "Show new code"
        } else {
            "Show pairing code"
        },
        "primary",
    );
    issue.set_halign(gtk::Align::Start);
    click(root, &issue, move |root| start(root, info.clone()));
    root.append(&issue);
    if claimed {
        root.append(&description(
            "Entering a new code in Studio replaces the current registration.",
            "muted",
        ));
        let check = btn("Check connection", "");
        check.set_halign(gtk::Align::Start);
        click(root, &check, move |root| {
            request(root, &feedback, json!({"op":"pair"}), |root, status| {
                summary(root, status, "")
            })
        });
        root.append(&check);
    }
}
fn valid_hex(s: &str, len: usize) -> bool {
    s.len() == len
        && s.bytes()
            .all(|c| c.is_ascii_digit() || matches!(c, b'A'..=b'F'))
}
fn challenge(value: &Value) -> Option<(String, Duration)> {
    let code = text(&value["code"]);
    let duration = value["expiresIn"].as_u64()?;
    (valid_hex(code, 12) && (1..=300).contains(&duration))
        .then(|| (code.into(), Duration::from_secs(duration)))
}
fn cancel_code(code: &str) {
    bridge::call(
        json!({"op":"robotCode","name":"cancel","code":code}),
        |_| {},
    );
}
fn start(root: &gtk::Box, info: Value) {
    clear(root);
    let loading = label("Please wait…", "muted");
    root.append(&loading);
    let active = loading.downgrade();
    let owner = root.downgrade();
    bridge::call(json!({"op":"robotCode","name":"start"}), move |response| {
        let attempt = response.ok().as_ref().and_then(challenge);
        let Some(root) = owner
            .upgrade()
            .filter(|r| r.is_mapped() && active.upgrade().is_some())
        else {
            if let Some((code, _)) = attempt {
                cancel_code(&code)
            }
            return;
        };
        match attempt {
            Some((code, lifetime)) => Attempt::show(&root, info, code, lifetime),
            None => summary(
                &root,
                info,
                "Could not get a code. Check the network and pairing server, then try again.",
            ),
        }
    })
}

struct Attempt {
    root: Root,
    code: String,
    deadline: Instant,
    remaining: gtk::Label,
    feedback: gtk::Label,
    stopped: Cell<bool>,
    confirming: Cell<bool>,
}
impl Attempt {
    fn show(root: &gtk::Box, info: Value, code: String, lifetime: Duration) {
        clear(root);
        let area = col(10);
        let title = description("Enter this code in Vulcan Studio to grant access.", "muted");
        let pretty = format!("{}-{}-{}", &code[..4], &code[4..8], &code[8..]);
        let display = label(&pretty, "cn-code");
        let remaining = label("", "muted");
        let feedback = alert();
        let cancel = btn("Cancel", "");
        cancel.set_halign(gtk::Align::Start);
        area.append(&title);
        area.append(&display);
        area.append(&remaining);
        area.append(&feedback);
        area.append(&cancel);
        let attempt = Rc::new(Self {
            root: root.downgrade(),
            code,
            deadline: Instant::now() + lifetime,
            remaining,
            feedback,
            stopped: Cell::new(false),
            confirming: Cell::new(false),
        });
        let a = attempt.clone();
        area.connect_unmap(move |_| a.stop());
        let a = attempt.clone();
        click(root, &cancel, move |root| {
            if !a.confirming.get() {
                a.stop();
                summary(root, info.clone(), "")
            }
        });
        root.append(&area);
        let a = attempt.clone();
        let previous = Cell::new(None);
        let update = move || {
            if !a.stopped.get() && a.confirming.get() {
                if cancel.get_sensitive() {
                    title.set_text("Connecting…");
                    cancel.set_sensitive(false);
                }
                return glib::ControlFlow::Continue;
            }
            if a.stopped.get() || Instant::now() >= a.deadline {
                a.stop();
                title.set_text("Code expired. Show a new code to try again.");
                display.set_visible(false);
                a.remaining.set_visible(false);
                cancel.set_label("Back");
                cancel.set_sensitive(true);
                return glib::ControlFlow::Break;
            }
            if !cancel.get_sensitive() {
                title.set_text("Enter this code in Vulcan Studio to grant access.");
                cancel.set_sensitive(true);
            }
            let time = a
                .deadline
                .saturating_duration_since(Instant::now())
                .as_secs_f64()
                .ceil() as u64;
            if previous.replace(Some(time)) != Some(time) {
                a.remaining
                    .set_text(&format!("Expires in {}:{:02}", time / 60, time % 60));
            }
            glib::ControlFlow::Continue
        };
        if update().is_continue() {
            glib::timeout_add_local(Duration::from_millis(250), update);
        }
        attempt.schedule(500);
    }
    fn stop(&self) {
        if !self.stopped.replace(true) && !self.confirming.get() {
            cancel_code(&self.code)
        }
    }
    fn live(&self) -> bool {
        !self.stopped.get()
            && self.root.upgrade().is_some_and(|w| w.is_mapped())
            && Instant::now() < self.deadline
    }
    fn schedule(self: Rc<Self>, ms: u64) {
        glib::timeout_add_local_once(Duration::from_millis(ms), move || {
            if !self.live() {
                return;
            }
            bridge::call(
                json!({"op":"robotCode","name":"poll","code":self.code}),
                move |response| {
                    if !self.live() {
                        return;
                    }
                    match response {
                        Ok(data) if data["expired"] == true => {
                            self.stopped.set(true);
                            return;
                        }
                        Ok(data) if valid_hex(text(&data["check"]), 6) => {
                            self.confirming.set(true);
                            let request = json!({"op":"robotCode","name":"confirm","code":self.code,"check":data["check"]});
                            bridge::call(request, move |result| {
                                if self.stopped.get() {
                                    return;
                                }
                                self.confirming.set(false);
                                let Some(root) = self.root.upgrade().filter(|r| r.is_mapped())
                                else {
                                    return;
                                };
                                match result {
                                    Ok(value) if value["status"] == "claimed" => {
                                        self.stopped.set(true);
                                        summary(&root, value, "")
                                    }
                                    _ => say(
                                        &self.feedback,
                                        "Could not pair. Cancel and show a new code.",
                                    ),
                                }
                            });
                            return;
                        }
                        Ok(data) if data["check"].is_null() => say(&self.feedback, ""),
                        _ => say(
                            &self.feedback,
                            "Waiting for the pairing server. Check the network.",
                        ),
                    }
                    self.schedule(750);
                },
            )
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn only_bounded_public_challenges_and_checked_redemptions() {
        assert!(challenge(&json!({"code":"ABCD1234EF56","expiresIn":300})).is_some());
        for code in ["", "ABCD", "ABCD1234EF5Q", "abcd1234ef56", "1234-5678-90AB"] {
            assert!(challenge(&json!({"code":code,"expiresIn":1})).is_none())
        }
        for secs in [0, 301] {
            assert!(challenge(&json!({"code":"ABCD1234EF56","expiresIn":secs})).is_none())
        }
        assert!(valid_hex("00AF19", 6));
        assert!(!valid_hex("00af19", 6));
    }
}
