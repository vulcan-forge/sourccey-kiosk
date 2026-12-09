//! Display-only power control. This code never accesses robot devices.
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
use std::path::{Component, Path, PathBuf};
use std::sync::{Arc, Mutex};

#[derive(Clone)]
pub struct DisplayPower(Arc<Mutex<Backlight>>);

impl Default for DisplayPower {
    fn default() -> Self {
        Self(Arc::new(Mutex::new(Backlight {
            root: PathBuf::from("/sys/class/backlight"),
            runtime: std::env::var_os("XDG_RUNTIME_DIR")
                .map(|path| PathBuf::from(path).join("sourccey-kiosk")),
        })))
    }
}

impl DisplayPower {
    pub fn set(&self, idle: bool) -> Result<Value, String> {
        let display = self.0.lock().map_err(|_| "Display control interrupted")?;
        if idle {
            display.dim()
        } else {
            display.restore()?;
            Ok(json!({"restored": true}))
        }
    }
}

struct Backlight {
    root: PathBuf,
    runtime: Option<PathBuf>,
}

fn number(path: &Path) -> Result<u32, String> {
    fs::read_to_string(path)
        .map_err(|_| "Backlight is unavailable")?
        .trim()
        .parse()
        .map_err(|_| "Invalid backlight value".into())
}

fn device_name(name: &str) -> bool {
    let mut parts = Path::new(name).components();
    matches!(parts.next(), Some(Component::Normal(_))) && parts.next().is_none()
}

impl Backlight {
    fn state_path(&self) -> Result<PathBuf, String> {
        self.runtime
            .as_ref()
            .map(|path| path.join("backlight.json"))
            .ok_or_else(|| "No private display runtime directory".into())
    }

    fn saved(&self) -> Result<BTreeMap<String, u32>, String> {
        let path = self.state_path()?;
        if !path.exists() {
            return Ok(BTreeMap::new());
        }
        let meta = fs::symlink_metadata(&path).map_err(|_| "Brightness backup unavailable")?;
        if !meta.is_file() || meta.len() > 16384 {
            return Err("Invalid brightness backup".into());
        }
        let saved: BTreeMap<String, u32> =
            serde_json::from_slice(&fs::read(path).map_err(|_| "Cannot read brightness backup")?)
                .map_err(|_| "Invalid brightness backup")?;
        if saved.len() > 16 || saved.keys().any(|name| !device_name(name)) {
            return Err("Invalid backlight name".into());
        }
        Ok(saved)
    }

    fn save(&self, values: &BTreeMap<String, u32>) -> Result<(), String> {
        let path = self.state_path()?;
        let dir = path.parent().ok_or("Invalid display runtime directory")?;
        fs::create_dir_all(dir).map_err(|_| "Cannot create brightness backup directory")?;
        fs::set_permissions(dir, fs::Permissions::from_mode(0o700))
            .map_err(|_| "Cannot protect brightness backup directory")?;
        let temp = dir.join(format!("backlight.{}.tmp", std::process::id()));
        let mut file = OpenOptions::new()
            .write(true)
            .create_new(true)
            .mode(0o600)
            .open(&temp)
            .map_err(|_| "Cannot create brightness backup")?;
        let result = (|| {
            file.write_all(&serde_json::to_vec(values).map_err(|_| "Invalid brightness backup")?)
                .map_err(|_| "Cannot save brightness backup")?;
            file.sync_all()
                .map_err(|_| "Cannot persist brightness backup")?;
            fs::rename(&temp, path).map_err(|_| "Cannot commit brightness backup")
        })();
        if result.is_err() {
            let _ = fs::remove_file(temp);
        }
        result.map_err(str::to_owned)
    }

    fn dim(&self) -> Result<Value, String> {
        let mut saved = self.saved()?;
        if saved.is_empty() {
            let entries =
                fs::read_dir(&self.root).map_err(|_| "Hardware backlight control unavailable")?;
            for entry in entries.flatten().take(16) {
                let name = entry.file_name().to_string_lossy().into_owned();
                if !device_name(&name) {
                    continue;
                }
                let path = self.root.join(&name);
                if let (Ok(current), Ok(max)) = (
                    number(&path.join("brightness")),
                    number(&path.join("max_brightness")),
                ) {
                    if current > 0 && current <= max {
                        saved.insert(name, current);
                    }
                }
            }
            if saved.is_empty() {
                return Err("Hardware backlight control unavailable".into());
            }
            // Persist the original values before changing any physical backlight.
            self.save(&saved)?;
        }
        let mut changed = 0;
        for (name, original) in &saved {
            let path = self.root.join(name);
            if let Ok(max) = number(&path.join("max_brightness")) {
                // Never brighten a screen already below 5%, or turn it fully off.
                let target =
                    ((*original).min(((u64::from(max) * 5 + 50) / 100).max(1) as u32)).max(1);
                if fs::write(path.join("brightness"), target.to_string()).is_ok() {
                    changed += 1;
                }
            }
        }
        Ok(json!({"hardware_dimmed": changed > 0,
            "message": if changed > 0 { "" } else { "Hardware brightness control unavailable. Screen cover only." }}))
    }

    fn restore(&self) -> Result<(), String> {
        if self.runtime.is_none() {
            return Ok(());
        }
        let saved = self.saved()?;
        if saved.is_empty() {
            return Ok(());
        }
        let mut remaining = BTreeMap::new();
        for (name, original) in saved {
            let path = self.root.join(&name);
            let result = (|| {
                let max = number(&path.join("max_brightness"))?;
                let target = original.min(max);
                if number(&path.join("brightness"))? != target {
                    fs::write(path.join("brightness"), target.to_string())
                        .map_err(|_| "Cannot restore screen brightness")?;
                }
                Ok::<(), String>(())
            })();
            if result.is_err() {
                remaining.insert(name, original);
            }
        }
        if remaining.is_empty() {
            fs::remove_file(self.state_path()?).map_err(|_| "Cannot remove brightness backup")?;
            Ok(())
        } else {
            self.save(&remaining)?;
            Err("Cannot restore screen brightness. Touch to retry.".into())
        }
    }
}

#[tauri::command]
pub async fn set_screen_idle(
    idle: bool,
    state: tauri::State<'_, DisplayPower>,
) -> Result<Value, String> {
    let display = state.inner().clone();
    tauri::async_runtime::spawn_blocking(move || display.set(idle))
        .await
        .map_err(|_| "Display request interrupted".to_string())?
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::{SystemTime, UNIX_EPOCH};

    fn fixture() -> (PathBuf, Backlight) {
        let unique = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .unwrap()
            .as_nanos();
        let root =
            std::env::temp_dir().join(format!("kiosk-display-{}-{unique}", std::process::id()));
        let backlight = root.join("backlight/panel");
        fs::create_dir_all(&backlight).unwrap();
        fs::write(backlight.join("max_brightness"), "255").unwrap();
        fs::write(backlight.join("brightness"), "180").unwrap();
        let display = Backlight {
            root: root.join("backlight"),
            runtime: Some(root.join("runtime")),
        };
        (root, display)
    }

    #[test]
    fn dim_restore_and_restart_preserve_original_brightness() {
        let (root, display) = fixture();
        assert_eq!(display.dim().unwrap()["hardware_dimmed"], true);
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 13);
        display.dim().unwrap(); // A repeated request cannot overwrite the original.
        let restarted = Backlight {
            root: display.root.clone(),
            runtime: display.runtime.clone(),
        };
        restarted.restore().unwrap();
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 180);
        assert!(!display.state_path().unwrap().exists());
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn dim_never_brightens_an_already_dim_screen() {
        let (root, display) = fixture();
        fs::write(display.root.join("panel/brightness"), "3").unwrap();
        display.dim().unwrap();
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 3);
        display.restore().unwrap();
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn unsupported_and_malformed_devices_do_not_write_other_files() {
        let (root, display) = fixture();
        fs::write(display.root.join("panel/max_brightness"), "invalid").unwrap();
        assert!(display.dim().is_err());
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 180);
        display
            .save(&BTreeMap::from([("../../escape".into(), 255)]))
            .unwrap();
        assert!(display.restore().is_err());
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 180);
        fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn failed_restore_retains_backup_for_retry() {
        let (root, display) = fixture();
        display.dim().unwrap();
        fs::remove_file(display.root.join("panel/brightness")).unwrap();
        assert!(display.restore().is_err());
        assert_eq!(display.saved().unwrap()["panel"], 180);
        fs::write(display.root.join("panel/brightness"), "13").unwrap();
        display.restore().unwrap();
        assert_eq!(number(&display.root.join("panel/brightness")).unwrap(), 180);
        fs::remove_dir_all(root).unwrap();
    }
}
