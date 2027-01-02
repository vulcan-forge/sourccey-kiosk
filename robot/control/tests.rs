use super::*;
#[derive(Default)]
struct Fake {
    active: bool,
    fail: bool,
    moves: usize,
    wheels: [f64; 4],
    halts: usize,
}
impl Board for Fake {
    fn arm(&mut self) -> io::Result<()> {
        self.active = true;
        Ok(())
    }
    fn ready(&self) -> [bool; 4] {
        [self.active; 4]
    }
    fn apply(&mut self, action: &Action, parts: [bool; 4]) -> io::Result<()> {
        if self.fail {
            return Err(io::Error::other("lost feedback"));
        }
        if parts[3] {
            let [x, y, t] =
                std::array::from_fn(|i| f64::from(action.values[13 + i].unwrap_or_default()));
            self.wheels =
                crate::drivers::motors::wheels(x, y, t, crate::drivers::motors::INVERT_FORWARD)?;
        }
        self.moves += 1;
        Ok(())
    }
    fn halt(&mut self, _: [bool; 4]) -> io::Result<()> {
        self.halts += 1;
        Ok(())
    }
    fn disable(&mut self) -> io::Result<()> {
        self.active = false;
        self.halts += 1;
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn state(&self) -> [Option<f32>; 16] {
        [Some(0.); 16]
    }
}
const ENABLE: &[u8] = br#"{"actions":true,"request_id":"aa"}"#;
#[test]
fn local_press_fencing() {
    let mut c = Controller::new(Fake::default());
    let cmd = br#"["w",1.30,1,0,true]"#;
    assert!(!c.local(cmd, 1000, 2000));
    assert!(c.local(ENABLE, 1000, 2000));
    assert!(c.local(cmd, 1001, 2001));
    assert_eq!(c.status()["control"]["drivers"], json!({}));
    assert_eq!(c.status()["control"]["owner"], "kiosk");
    assert!(!c.local(cmd, 1010, 2010));
    c.tick(1300, None, true);
    assert_eq!(c.board.halts, 1);
    assert!(!c.local(br#"["w",1.55,1,0,false]"#, 1301, 2301));
    assert!(c.local(br#"["q",1.55,2,1,true]"#, 1302, 2302));
    assert!(!c.local(br#"["",1.55,1,0,false]"#, 1303, 2303));
    assert!(c.local(br#"["",1.55,2,0,false]"#, 1304, 2304));
    assert_eq!(c.board.halts, 2);
    assert_eq!(c.board.moves, 2);
}
#[test]
fn stop_and_fault_require_reenable() {
    let mut c = Controller::new(Fake::default());
    let mut a = Action {
        values: [Some(0.); 16],
        untorque: [None; 2],
        stop: false,
        expires_at_ms: 1200,
        prefer_joint_feedback: false,
    };
    let s = Source::Cloud(1);
    assert!(!c.accept(&a, s, 20, 1000));
    c.local(ENABLE, 20, 1000);
    assert!(!c.accept(&a, s, 21, 1001));
    a.expires_at_ms = 1350;
    assert!(c.accept(&a, s, 70, 1050));
    c.tick(71, Some(2), false);
    assert_eq!(c.board.halts, 1);
    a.stop = true;
    c.accept(&a, s, 80, 1060);
    assert!(!c.enabled());
    c.local(ENABLE, 100, 1080);
    c.board.fail = true;
    a.stop = false;
    a.expires_at_ms = 1390;
    assert!(!c.accept(&a, s, 110, 1090));
    assert!(!c.board.active);
    assert!(!c.enabled());
}
#[test]
fn malformed_frames_never_enable_or_move() {
    let mut c = Controller::new(Fake::default());
    let mut bytes = [0u8; 512];
    let mut x = 7u32;
    for i in 0..20000 {
        x = x.wrapping_mul(1664525).wrapping_add(1013904223);
        bytes[i % 512] = (x >> 24) as u8;
        let p = &bytes[..i % 512];
        assert!(!c.local(p, 1, 1));
        assert!(crate::networking::decode_action(p, 1).is_err());
    }
    assert_eq!(c.board.moves, 0);
    assert!(!c.enabled());
}

#[test]
fn lan_grants_are_per_part_and_cleared_by_stop() {
    let mut c = Controller::new(Fake::default());
    let lan = Source::Lan("127.0.0.1".parse().unwrap());
    let mut a = Action {
        values: [None; 16],
        untorque: [None; 2],
        stop: false,
        expires_at_ms: 1300,
        prefer_joint_feedback: false,
    };
    a.values[13] = Some(0.4);
    c.local(ENABLE, 10, 1000);
    assert!(!c.accept(&a, lan, 11, 1001));
    c.stop();
    c.local(
        br#"{"actions":true,"request_id":"x","studio_parts":["base"]}"#,
        10,
        1000,
    );
    assert_eq!(c.status()["control"]["studio_parts"], json!(["base"]));
    a.values[12] = Some(0.);
    assert!(!c.accept(&a, lan, 11, 1001));
    assert_eq!(c.board.moves, 0);
    a.values[12] = None;
    assert!(c.accept(&a, lan, 12, 1002));
    a.stop = true;
    assert!(c.accept(&a, lan, 13, 1003));
    assert_eq!(c.status()["control"]["studio_parts"], json!([]));
}

#[test]
fn sleep_is_bounded_by_the_earliest_device_lease_and_observation() {
    let mut c = Controller::new(Fake::default());
    let idle = c.snapshot();
    assert_eq!(c.wait_ms(0, 200, 66), 66);
    assert!(c.local(ENABLE, 1000, 2000));
    assert_eq!(c.wait_ms(1000, 1020, 1005), 5);
    assert!(c.local(br#"["wa",1.010,1,0,true]"#, 1000, 2000));
    assert_eq!(c.wait_ms(1000, 1020, 1033), 10);
    assert_eq!(c.wait_ms(1011, 1020, 1033), 0);
    c.tick(1011, None, false);
    assert_eq!(c.board.halts, 1);
    assert_eq!(c.wait_ms(1011, 1020, 1033), 9);
    assert_ne!(idle, c.snapshot());
    assert_eq!(idle.status()["control"]["actions_enabled"], false);
    assert_eq!(c.status()["control"]["request_id"], "aa");
}
#[test]
fn no_input_schedule_preserves_feedback_and_publishing() {
    for armed in [true, false] {
        let mut c = Controller::new(Fake::default());
        if armed {
            assert!(c.local(ENABLE, 0, 0));
        }
        let (mut now, mut tick, mut obs, mut refreshes, mut reports, mut wakes) =
            (0, 0, 0, 0, 0, 0);
        while now < 66000 {
            if now >= tick {
                tick = now + if armed { 20 } else { 200 };
                refreshes += 1;
            }
            if now >= obs {
                obs = now + if armed { 33 } else { 66 };
                reports += 1;
            }
            let delay = c.wait_ms(now, tick, obs);
            assert!(delay > 0);
            now += u64::from(delay);
            wakes += 1;
        }
        assert_eq!(refreshes, if armed { 3300 } else { 330 });
        assert_eq!(reports, if armed { 2000 } else { 1000 });
        assert_eq!(wakes, if armed { 5200 } else { 1320 });
    }
}

#[test]
fn kiosk_and_lan_match_observed_wheel_polarity() {
    for (key, x, expected) in [
        ("w", 1., [-1., 1., -1., 1.]),
        ("s", -1., [1., -1., 1., -1.]),
    ] {
        let mut local = Controller::new(Fake::default());
        assert!(local.local(ENABLE, 1000, 2000));
        assert!(local.local(
            json!([key, 1.30, 1, 2, true]).to_string().as_bytes(),
            1001,
            2001
        ));
        assert_eq!(local.board.wheels, expected);
        let mut remote = Controller::new(Fake::default());
        assert!(remote.local(
            br#"{"actions":true,"request_id":"x","studio_parts":["base"]}"#,
            1000,
            2000
        ));
        let mut command = Action {
            values: [None; 16],
            untorque: [None; 2],
            stop: false,
            expires_at_ms: 2300,
            prefer_joint_feedback: false,
        };
        command.values[13] = Some(x);
        let lan = Source::Lan("127.0.0.1".parse().unwrap());
        assert!(remote.accept(&command, lan, 1001, 2001));
        assert_eq!(remote.board.wheels, expected);
    }
}
