//! Only the touchscreen status poll opts in. The host is still queried on every tick.
//! A revision is valid only while the JS poller retains its matching full response.
use serde_json::{json, Value};
use std::sync::Mutex;

#[derive(Default)]
struct Display {
    revision: u64,
    last: Value,
}

pub(super) fn reply(data: Value, previous: u64) -> Value {
    static DISPLAY: Mutex<Display> = Mutex::new(Display {
        revision: 0,
        last: Value::Null,
    });
    match DISPLAY.lock() {
        Ok(mut display) => display.update(data, previous),
        Err(_) => data,
    }
}

impl Display {
    fn update(&mut self, mut data: Value, previous: u64) -> Value {
        // Never cache pairing prompts. The dialog can become available between polls.
        if !data.is_object() || !data["pair_prompt"].is_null() {
            self.last = Value::Null;
            return data;
        }
        if previous != 0 && previous == self.revision && same(&self.last, &data) {
            return json!({"unchanged":previous});
        }
        self.revision += 1;
        self.last = data.clone();
        data["displayRevision"] = json!(self.revision);
        data
    }
}

// Match displayField in station.tsx. Check every other field, including grants,
// epochs, errors and any future fields. Avoid formatting and hashing whole replies.
fn same(left: &Value, right: &Value) -> bool {
    let (Some(a), Some(b)) = (left.as_object(), right.as_object()) else {
        return left == right;
    };
    a.len() == b.len()
        && a.iter().all(|(key, x)| {
            let Some(y) = b.get(key) else { return false };
            match key.as_str() {
                "at" | "sampled_at" if x.is_number() && y.is_number() => true,
                "age_s" if x.is_number() && y.is_number() => age(x) == age(y),
                _ => same(x, y),
            }
        })
}

fn age(value: &Value) -> i8 {
    match value.as_f64() {
        Some(n) if n >= 15.0 => 15,
        Some(n) if n >= 10.0 => 10,
        Some(n) if n >= 0.0 => 0,
        _ => -1,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn poll_requires_a_matching_revision_and_unchanged_display() {
        let mut ui = Display::default();
        let mut frame = json!({"epoch":"a","sample":{"at":0,"battery":{"age_s":0,"sampled_at":1},
            "control":{"actions_enabled":false},"motors":{"lift":{"age_s":1}}}});
        let first = ui.update(frame.clone(), 0);
        let rev = first["displayRevision"].as_u64().unwrap();
        frame["sample"]["at"] = json!(2);
        frame["sample"]["battery"]["sampled_at"] = json!(2);
        frame["sample"]["motors"]["lift"]["age_s"] = json!(9.9);
        assert_eq!(ui.update(frame.clone(), rev), json!({"unchanged":rev}));
        assert!(ui.update(frame.clone(), 0)["sample"].is_object());
        assert!(ui.update(frame.clone(), rev)["sample"].is_object());
        for (path, value) in [
            ("/sample/motors/lift/age_s", json!(10)),
            ("/sample/battery/age_s", json!(15)),
            ("/sample/battery/age_s", json!(-1)),
            ("/sample/battery/age_s", Value::Null),
            ("/sample/control/actions_enabled", json!(true)),
            ("/epoch", json!("b")),
            ("/sample", json!({})),
        ] {
            *frame.pointer_mut(path).unwrap() = value;
            let reply = ui.update(frame.clone(), ui.revision);
            assert_eq!(reply.pointer(path), frame.pointer(path));
        }
        frame["pair_prompt"] = json!("confirm");
        for _ in 0..2 {
            assert_eq!(ui.update(frame.clone(), ui.revision), frame);
        }
        assert_eq!(ui.last, Value::Null);
    }

    #[test]
    fn stable_status_body_budget() {
        let mut ui = Display::default();
        let mut frame = json!({"protocol":1,"epoch":"test","mode":"observe",
            "sample":{"motors":{},"control":{"actions_enabled":false}}});
        for i in 0..12 {
            frame["sample"]["motors"][format!("joint_{i}")] = json!({"age_s":0.1,"connected":true});
        }
        let bytes = frame.to_string().len();
        let first = ui.update(frame.clone(), 0).to_string().len();
        let repeat = ui.update(frame, ui.revision).to_string().len();
        println!(
            "100 stable polls, JSON body bytes: {} -> {}",
            100 * bytes,
            first + 99 * repeat
        );
        assert!(10 * (first + 99 * repeat) < 100 * bytes);
    }
}
