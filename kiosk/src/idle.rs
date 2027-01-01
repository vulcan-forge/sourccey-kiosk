//! A single input gate consumes the entire wake gesture. Dimming is serialized
//! with restoration and only the UI lease owner may change the backlight.
use crate::{bridge, keyboard, power::DisplayPower, robot, shell};
use gtk::{gdk, glib, prelude::*};
use std::{
    cell::Cell,
    path::PathBuf,
    sync::atomic::{AtomicBool, Ordering},
    time::{Duration, Instant},
};
static QUIET: AtomicBool = AtomicBool::new(false);
pub fn quiet() -> bool {
    QUIET.load(Ordering::Relaxed)
}
static SLEEP: AtomicBool = AtomicBool::new(false);
thread_local! {
    static LAST:Cell<Instant>=Cell::new(Instant::now());
    static DELAY:Cell<u64>=Cell::new(path().and_then(|p|std::fs::read_to_string(p).ok()).and_then(|s|s.trim().parse().ok()).filter(|v|valid(*v)).unwrap_or(180));
    static POWER:DisplayPower=DisplayPower::default();
}
fn path() -> Option<PathBuf> {
    std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .map(|p| p.join("sourccey-kiosk/idle-seconds"))
}
fn valid(s: u64) -> bool {
    matches!(
        s,
        0 | 60 | 180 | 300 | 600 | 900 | 1800 | 3600 | 7200 | 14400
    )
}
pub fn delay() -> u64 {
    DELAY.with(Cell::get)
}
pub fn set_delay(seconds: u64) {
    if !bridge::enabled() || !valid(seconds) {
        return;
    }
    let Some(file) = path() else { return };
    if std::fs::create_dir_all(file.parent().unwrap())
        .and_then(|_| std::fs::write(file, seconds.to_string()))
        .is_ok()
    {
        DELAY.with(|d| d.set(seconds));
        arm();
    }
}
fn arm() {
    LAST.with(|t| t.set(Instant::now()));
    if quiet() && QUIET.swap(false, Ordering::Relaxed) {
        crate::refresh();
    }
}
pub fn sleeping() -> bool {
    SLEEP.load(Ordering::Relaxed)
}
pub fn restore() -> bool {
    !bridge::enabled() || POWER.with(|p| p.set(false).is_ok_and(|r| r["restored"] != false))
}
pub(crate) fn wake() {
    if sleeping() && restore() {
        SLEEP.store(false, Ordering::Relaxed);
        crate::ui::visible(crate::ui::get("cover").unwrap(), false);
        QUIET.store(false, Ordering::Relaxed);
        arm();
        crate::refresh();
    }
}
pub(crate) fn sleep() {
    robot::interrupt();
    keyboard::hide();
    SLEEP.store(true, Ordering::Relaxed);
    crate::ui::visible(crate::ui::get("cover").unwrap(), true);
    if bridge::enabled() {
        POWER.with(|p| {
            let _ = p.set(true);
        })
    }
}
// A Wayland surface update can deliver motion at the stationary cursor
// on each telemetry refresh. Only a changed position counts as activity.
// GTK still receives the event for hover and gesture handling.
#[derive(Default)]
struct PointerPosition(Cell<Option<(f64, f64)>>);
impl PointerPosition {
    fn moved(&self, position: Option<(f64, f64)>) -> bool {
        let Some((x, y)) = position else { return false };
        x.is_finite() && y.is_finite() && self.0.replace(position) != position
    }
}

pub fn install(win: &gtk::Window, container: &gtk::Overlay) {
    use crate::ui::*;
    let cover = col(8, "sleep");
    register(cover, "cover");
    let title = label("Touch to wake", "wake");
    expand(title, true, true);
    add(cover, title);
    let level = label("—", "resting");
    bind(level, "battery");
    register(level, "idle-battery-level");
    add(cover, level);
    visible(cover, false);
    container.add_overlay(&cover.widget());
    let pointer = PointerPosition::default();
    let events = gtk::EventControllerLegacy::new();
    events.set_propagation_phase(gtk::PropagationPhase::Capture);
    events.connect_event(move |_, e| {
        use gdk::EventType::*;
        let kind = e.event_type();
        if sleeping() {
            if matches!(kind, ButtonRelease | TouchEnd | KeyRelease) {
                wake()
            }
            if matches!(
                kind,
                MotionNotify
                    | ButtonPress
                    | ButtonRelease
                    | KeyPress
                    | KeyRelease
                    | TouchBegin
                    | TouchUpdate
                    | TouchEnd
                    | TouchCancel
                    | Scroll
            ) {
                return glib::Propagation::Stop;
            }
        } else if (kind == MotionNotify && pointer.moved(e.position()))
            || matches!(
                kind,
                ButtonPress
                    | ButtonRelease
                    | KeyPress
                    | KeyRelease
                    | TouchBegin
                    | TouchUpdate
                    | TouchEnd
                    | TouchCancel
                    | Scroll
            )
        {
            arm()
        }
        glib::Propagation::Proceed
    });
    win.add_controller(events);
    arm();
    let stopped = Cell::new(false);
    glib::timeout_add_local(Duration::from_secs(1), move || {
        if !sleeping() {
            let elapsed = LAST.with(|t| t.get().elapsed().as_secs());
            if robot::is_held() || robot::maintenance_active() {
                arm();
                stopped.set(false)
            } else {
                QUIET.store(elapsed >= 30, Ordering::Relaxed);
                if elapsed < 180 {
                    stopped.set(false)
                } else if !stopped.replace(true) {
                    robot::interrupt()
                }
                if delay() > 0 && elapsed >= delay() {
                    if shell::updating() || robot::maintenance_active() {
                        arm()
                    } else {
                        sleep()
                    }
                }
            }
        }
        glib::ControlFlow::Continue
    });
}
#[cfg(test)]
mod tests {
    #[test]
    fn stationary_motion_does_not_postpone_sleep() {
        let pointer = super::PointerPosition::default();
        assert!(pointer.moved(Some((512.0, 300.0))));
        for _ in 0..40 {
            assert!(!pointer.moved(Some((512.0, 300.0))));
        }
        assert!(!pointer.moved(None));
        assert!(!pointer.moved(Some((f64::NAN, 300.0))));
        assert!(!pointer.moved(Some((512.0, 300.0))));
        assert!(pointer.moved(Some((512.25, 300.0))));
        assert!(pointer.moved(Some((512.25, 301.0))));
    }
    #[test]
    fn display_choices() {
        assert!(super::valid(0) && super::valid(14400) && super::valid(180));
        assert!(!super::valid(1));
    }
}
