//! One integration test per process so the counter only covers the measured loop.
//! Run with cargo test --release --test control_budget -- --nocapture.
use sourccey_host::{
    control::{Board, Controller},
    networking::Action,
};
use std::{
    alloc::{GlobalAlloc, Layout, System},
    hint::black_box,
    io,
    sync::atomic::{AtomicUsize, Ordering},
    time::Instant,
};

struct Counter;
static CALLS: AtomicUsize = AtomicUsize::new(0);
static BYTES: AtomicUsize = AtomicUsize::new(0);
#[global_allocator]
static ALLOC: Counter = Counter;
// SAFETY: the test allocator passes unmodified arguments to System. It only
// performs atomic increments in addition to the normal allocation.
unsafe impl GlobalAlloc for Counter {
    unsafe fn alloc(&self, layout: Layout) -> *mut u8 {
        CALLS.fetch_add(1, Ordering::Relaxed);
        BYTES.fetch_add(layout.size(), Ordering::Relaxed);
        unsafe { System.alloc(layout) }
    }
    unsafe fn dealloc(&self, ptr: *mut u8, layout: Layout) {
        unsafe { System.dealloc(ptr, layout) }
    }
}
struct Bench;
impl Board for Bench {
    fn arm(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn ready(&self) -> [bool; 4] {
        [true; 4]
    }
    fn apply(&mut self, _: &Action, _: [bool; 4]) -> io::Result<()> {
        Ok(())
    }
    fn halt(&mut self, _: [bool; 4]) -> io::Result<()> {
        Ok(())
    }
    fn disable(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn refresh(&mut self) -> io::Result<()> {
        Ok(())
    }
    fn state(&self) -> [Option<f32>; 16] {
        [Some(0.); 16]
    }
}
fn measure<T>(label: &str, mut op: impl FnMut() -> T) -> usize {
    const N: usize = 10000;
    black_box(op());
    let start = Instant::now();
    CALLS.store(0, Ordering::Relaxed);
    BYTES.store(0, Ordering::Relaxed);
    for _ in 0..N {
        black_box(op());
    }
    let n = CALLS.load(Ordering::Relaxed);
    let bytes = BYTES.load(Ordering::Relaxed);
    let ns = start.elapsed().as_nanos() / N as u128;
    eprintln!("{label} {ns} ns/op, {n} allocations, {bytes} requested bytes for {N} operations");
    n
}

#[test]
fn control_hot_path_does_not_allocate() {
    use serde_json::json;
    use sourccey_host::{networking::COLUMNS, telemetry::update_motors};
    let state = [Some(0.); 16];
    let build = || {
        let mut motors = json!({});
        let age = black_box(3u64);
        for (key, reading) in COLUMNS[..12].iter().zip(black_box(&state)) {
            if reading.is_some() {
                motors[key.trim_end_matches(".pos")] =
                    json!({"connected":true,"age_s":age as f64 / 1000.});
            }
        }
        motors
    };
    let mut motors = json!({});
    update_motors(&mut motors, &state, &[None; 12], 3);
    assert_eq!(motors, build());
    assert!(measure("Build motor map", build) > 0);
    assert_eq!(
        measure("Refresh motor map", || {
            update_motors(
                black_box(&mut motors),
                black_box(&state),
                &[None; 12],
                black_box(3),
            );
        }),
        0
    );

    let mut c = Controller::new(Bench);
    assert!(c.local(
        br#"{"actions":true,"request_id":"id","studio_parts":["base","lift"]}"#,
        0,
        10
    ));
    assert!(c.local(br#"["wa",1.3,1,0,true]"#, 1000, 2000));
    let legacy = measure("Status JSON", || black_box(&c).status());
    assert!(legacy > 0);
    assert_eq!(measure("Status handoff", || black_box(&c).snapshot()), 0);
    assert_eq!(
        measure("Touch renewal", || {
            assert!(c.local(black_box(br#"["wa",1.3,1,0,false]"#), 1001, 2001))
        }),
        0
    );
}
