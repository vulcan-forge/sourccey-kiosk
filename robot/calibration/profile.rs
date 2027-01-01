//! A single verified file covers both arms and the lift. Leave the previous
//! generation readable on power loss or cancellation before the final rename.
use super::{invalid, ArmCalibration, LiftCalibration, Motor, Side, JOINTS};
use serde_json::{json, Value};
use std::{
    fs::{self, File},
    io::{self, Write},
    path::Path,
};
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Profile {
    pub arms: [ArmCalibration; 2],
    pub lift: LiftCalibration,
}

const FILE: &str = "profile.json";
impl Profile {
    pub fn read(root: &Path) -> io::Result<Self> {
        let bytes = fs::read(root.join(FILE))?;
        Self::parse(&bytes)
    }
    pub fn inspect(root: &Path, include_values: bool) -> Value {
        let mut result = json!({});
        let native = !matches!(root.join(FILE).try_exists(), Ok(false));
        let saved = Self::read(root).ok();
        for (i, (key, side)) in [("left", Side::Left), ("right", Side::Right)]
            .into_iter()
            .enumerate()
        {
            let arm = if native {
                saved.as_ref().map(|p| p.arms[i].clone())
            } else {
                ArmCalibration::load(
                    &root.join(format!("sourccey_follower/sourccey_{key}.json")),
                    side,
                )
                .ok()
            };
            result[key] = json!({"saved":arm.is_some()});
            if let Some(a) = arm.filter(|_| include_values) {
                for (name, m) in JOINTS.iter().zip(a.motors) {
                    result[key]["joints"][*name] = json!(m);
                }
            }
        }
        result
    }
    pub(crate) fn previous_lift(root: &Path) -> io::Result<LiftCalibration> {
        if root.join(FILE).try_exists()? {
            return Ok(Self::read(root)?.lift);
        }
        let file = root.join("sourccey_z_actuator/sourccey_z_actuator.json");
        if file.try_exists()? {
            LiftCalibration::load(&file)
        } else {
            Ok(LiftCalibration::factory())
        }
    }
    fn parse(bytes: &[u8]) -> io::Result<Self> {
        if bytes.len() > 65536 {
            return Err(invalid());
        }
        let doc: Value = serde_json::from_slice(bytes)?;
        if doc["schema"] != 1 {
            return Err(invalid());
        }
        let arm = |key: &str, side| ArmCalibration::parse(&serde_json::to_vec(&doc[key])?, side);
        Ok(Self {
            arms: [arm("left", Side::Left)?, arm("right", Side::Right)?],
            lift: LiftCalibration::parse(bytes)?,
        })
    }
    fn serialize(&self) -> io::Result<Vec<u8>> {
        let mut doc = json!({"schema":1,"z_actuator":self.lift,"left":{},"right":{}});
        for (name, arm) in ["left", "right"].into_iter().zip(&self.arms) {
            for (key, m) in JOINTS.iter().zip(arm.motors) {
                doc[name][*key] = json!(m)
            }
        }
        Ok(serde_json::to_vec_pretty(&doc)?)
    }
    pub fn save(&self, root: &Path, check: &mut dyn FnMut() -> io::Result<()>) -> io::Result<()> {
        let bytes = self.serialize()?;
        if Self::parse(&bytes)? != *self {
            return Err(invalid());
        }
        fs::create_dir_all(root)?;
        let temp = root.join(format!(
            ".profile-{}-{}.tmp",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap_or_default()
                .as_nanos()
        ));
        let mut f = File::options().create_new(true).write(true).open(&temp)?;
        let result = (|| {
            f.write_all(&bytes)?;
            f.sync_all()?;
            drop(f);
            if Self::parse(&fs::read(&temp)?)? != *self {
                return Err(invalid());
            }
            check()?;
            fs::rename(&temp, root.join(FILE))?;
            #[cfg(unix)]
            File::open(root)?.sync_all()?;
            Ok(())
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result
    }
}
impl ArmCalibration {
    // Fixture displacement limits in native ticks for the two production
    // mountings. Never widen EEPROM limits or wrap an encoder during setup.
    pub(crate) fn from_fixture(
        side: Side,
        pose: [u16; 6],
        limits: [(u16, u16, i16); 6],
    ) -> io::Result<Self> {
        let left = side == Side::Left;
        let nominal = if left {
            [
                (988, 3103),
                (53, 3800),
                (517, 3658),
                (866, 3233),
                (850, 3229),
                (2017, 3572),
            ]
        } else {
            [
                (980, 3108),
                (296, 4044),
                (476, 3556),
                (893, 3229),
                (854, 3234),
                (533, 2077),
            ]
        };
        let mut doc = json!({});
        for i in 0..6 {
            let anchor = if i == 1 {
                if left {
                    3800
                } else {
                    296
                }
            } else {
                2047
            };
            let (lo, hi, offset) = limits[i];
            // Present position and limits use the same servo coordinates.
            // This comparison cannot detect physical contact with a stop.
            if !(lo..=hi).contains(&pose[i]) {
                let (edge, delta) = if pose[i] < lo {
                    ("below minimum", lo - pose[i])
                } else {
                    ("above maximum", pose[i] - hi)
                };
                return Err(io::Error::other(format!(
                    "{side:?} {} (ID {}): {} ticks, {delta} {edge} (servo range {lo}..{hi})",
                    JOINTS[i].replace('_', " "),
                    side.first() + i as u8,
                    pose[i]
                )));
            }
            let base = i32::from(pose[i]) - anchor;
            let low = (nominal[i].0 + base).max(i32::from(lo)).max(1);
            let high = (nominal[i].1 + base).min(i32::from(hi)).min(4094);
            let needed = (nominal[i].1 - nominal[i].0) * 9 / 10;
            if !(low..=high).contains(&i32::from(pose[i])) || high - low < needed {
                // Invert the overlap check to show the operator the usable pose
                // interval. Never move the servo or change its programmed limits.
                let min = i32::from(lo).max(1);
                let max = i32::from(hi).min(4094);
                let from = min.max(min + needed - nominal[i].1 + anchor);
                let to = max.min(max - needed - nominal[i].0 + anchor);
                let why = if max - min < needed || from > to {
                    "insufficient programmed travel. Check servo setup".to_owned()
                } else {
                    format!("check alignment (fixture window {from}..{to})")
                };
                return Err(io::Error::other(format!(
                    "{side:?} {} (ID {}): {} ticks, {why}",
                    JOINTS[i].replace('_', " "),
                    side.first() + i as u8,
                    pose[i]
                )));
            }
            doc[JOINTS[i]] = json!(Motor {
                id: side.first() + i as u8,
                drive_mode: u8::from((!left && i == 5) || (left && i == 1)),
                homing_offset: offset,
                range_min: low as u16,
                range_max: high as u16
            });
        }
        Self::parse(&serde_json::to_vec(&doc)?, side)
    }
}
impl LiftCalibration {
    pub(crate) fn factory() -> Self {
        Self {
            raw_min: 0,
            raw_max: 1023,
            invert: true,
        }
    }
    pub(crate) fn from_stops(bottom: u16, top: u16) -> io::Result<Self> {
        if bottom.abs_diff(top) < 100 || bottom.max(top) >= 1023 || bottom.min(top) == 0 {
            return Err(invalid());
        }
        Ok(Self {
            raw_min: bottom.min(top),
            raw_max: bottom.max(top),
            invert: bottom > top,
        })
    }
}
#[cfg(test)]
mod tests {
    use super::*;
    fn arm(side: Side) -> ArmCalibration {
        let mut pose = [2047; 6];
        pose[1] = if side == Side::Left { 3800 } else { 296 };
        ArmCalibration::from_fixture(side, pose, [(1, 4094, 0); 6]).unwrap()
    }
    #[test]
    fn misaligned_pan_reports_the_window_without_extending_travel() {
        let mut pose = [2047; 6];
        pose[1] = 296;
        pose[0] = 1024;
        let mut limits = [(1, 4094, 0); 6];
        limits[0] = (980, 3108, 0);
        let why = ArmCalibration::from_fixture(Side::Right, pose, limits)
            .unwrap_err()
            .to_string();
        assert!(
            why.contains("Right shoulder pan") && why.contains("fixture window 1834..2260"),
            "{why}"
        );
        for ticks in [1833, 1834, 2260, 2261] {
            pose[0] = ticks;
            assert_eq!(
                ArmCalibration::from_fixture(Side::Right, pose, limits).is_ok(),
                (1834..=2260).contains(&ticks)
            );
        }
    }

    #[test]
    fn fixture_does_not_cross_seams() {
        assert!(ArmCalibration::from_fixture(Side::Right, [1024; 6], [(1, 4094, 0); 6]).is_err());
        assert!(LiftCalibration::from_stops(2, 50).is_err());
        for side in [Side::Left, Side::Right] {
            let a = arm(side);
            let m = a.motors[5];
            let (closed, open) = if side == Side::Left {
                (m.range_min, m.range_max)
            } else {
                (m.range_max, m.range_min)
            };
            assert_eq!(a.ticks(5, 0.).unwrap(), closed);
            assert_eq!(a.ticks(5, 100.).unwrap(), open);
        }
        assert_eq!(arm(Side::Left).position(1, 3800).unwrap(), -100.);
        assert_eq!(arm(Side::Right).position(1, 296).unwrap(), -100.);
    }
    #[test]
    fn inspection_rejects_incomplete_or_damaged_profiles() {
        let root = std::env::temp_dir().join(format!("sourccey-{}-inspect", std::process::id()));
        let folder = root.join("sourccey_follower");
        fs::create_dir_all(&folder).unwrap();
        let p = Profile {
            arms: [arm(Side::Left), arm(Side::Right)],
            lift: LiftCalibration::from_stops(995, 22).unwrap(),
        };
        let doc: Value = serde_json::from_slice(&p.serialize().unwrap()).unwrap();
        fs::write(folder.join("sourccey_left.json"), doc["left"].to_string()).unwrap();
        assert_eq!(
            Profile::inspect(&root, false),
            json!({"left":{"saved":true},"right":{"saved":false}})
        );
        p.save(&root, &mut || Ok(())).unwrap();
        assert_eq!(Profile::previous_lift(&root).unwrap(), p.lift);
        assert_eq!(
            Profile::inspect(&root, true)["right"]["joints"],
            doc["right"]
        );
        fs::write(root.join(FILE), b"{}").unwrap();
        assert_eq!(Profile::inspect(&root, false)["left"]["saved"], false);
        assert!(Profile::previous_lift(&root).is_err());
        fs::remove_dir_all(root).unwrap();
    }
    #[test]
    fn cancelled_profile_preserves_previous_file() {
        let root = std::env::temp_dir().join(format!("sourccey-{}-profile", std::process::id()));
        let mut profile = Profile {
            arms: [arm(Side::Left), arm(Side::Right)],
            lift: LiftCalibration::factory(),
        };
        profile.save(&root, &mut || Ok(())).unwrap();
        let previous = Profile::read(&root).unwrap();
        assert_eq!(previous, profile);
        profile.lift = LiftCalibration::from_stops(1000, 15).unwrap();
        assert!(profile.save(&root, &mut || Err(invalid())).is_err());
        assert_eq!(Profile::read(&root).unwrap(), previous);
        fs::remove_file(root.join(FILE)).unwrap();
        fs::remove_dir(root).unwrap();
    }
}
