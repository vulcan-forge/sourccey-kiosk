use super::*;
use crate::networking::{connector::Connector, native_camera::NativeCamera};
use serde_json::{json, Value};
use std::{
    io::{Read, Write},
    net::TcpStream,
    thread,
    time::Duration,
};
use tokio::time::timeout;

fn fake_cameras() -> Arc<Cameras> {
    Arc::new(Cameras {
        slots: CAMERAS.iter().map(|_| Arc::default()).collect(),
        quit: Arc::default(),
        workers: vec![],
    })
}

#[tokio::test]
async fn coalesces_latest_per_feed_without_copying_or_waking_on_hidden_captures() {
    let cameras = fake_cameras();
    let source = CameraEvents::new(cameras.clone());
    let mut batch = Vec::with_capacity(5);
    let capture = |i: usize, n: u8| {
        let stamp = Instant::now();
        cameras.slots[i].lock().unwrap().capture(stamp, &[n]);
        stamp
    };
    source.observed();
    // front_bottom is fifth in driver order and second on the wire.
    source.subscribe([12, 3, 0, 0, 0], None);
    capture(1, 20);
    assert!(cameras.slots[1].lock().unwrap().reader_until.is_none());
    assert_eq!(source.wake.pending.load(Ordering::Acquire), 0);
    let front = capture(0, 34);
    capture(4, 56);
    let bottom = capture(4, 57);
    let retained = cameras.slots[4]
        .lock()
        .unwrap()
        .last
        .as_ref()
        .unwrap()
        .1
        .clone();
    timeout(Duration::from_secs(1), source.changed())
        .await
        .unwrap();
    assert!(source.latest(&mut batch).is_none());
    assert_eq!(batch.len(), 2);
    assert_eq!(batch[0].0 .0, "front_left");
    assert_eq!(batch[0].1, front);
    assert_eq!(batch[1].0 .0, "front_bottom");
    assert_eq!(batch[1].1, bottom);
    assert!(Arc::ptr_eq(&batch[1].0 .1, &retained));
    assert_eq!(retained.as_slice(), &[57]);
    // No repeat on renewal, empty drain, or a sibling's arrival.
    source.subscribe([10, 3, 0, 0, 0], None);
    assert!(source.latest(&mut batch).is_none());
    assert!(batch.is_empty());
    capture(4, 58);
    timeout(Duration::from_secs(1), source.changed())
        .await
        .unwrap();
    source.latest(&mut batch);
    assert_eq!(batch.len(), 1);
    assert_eq!(batch[0].0 .1.as_slice(), &[58]);
    assert_eq!(retained.as_slice(), &[57]);
    source.clear();
    capture(0, 1);
    assert!(timeout(Duration::from_millis(10), source.changed())
        .await
        .is_err());
    assert!(cameras
        .slots
        .iter()
        .all(|v| v.lock().unwrap().listener.is_none()));
}

#[test]
fn demand_needs_observations_and_pending_data_cannot_outlive_its_session() {
    let cameras = fake_cameras();
    let source = CameraEvents::new(cameras.clone());
    let capture = |stamp| cameras.slots[0].lock().unwrap().capture(stamp, &[10]);
    let mut batch = Vec::new();
    source.subscribe([12, 0, 0, 0, 0], None);
    capture(Instant::now());
    assert_eq!(source.wake.pending.load(Ordering::Acquire), 0);
    source.observed();
    capture(Instant::now() - FRESH);
    source.latest(&mut batch);
    assert!(batch.is_empty());
    capture(Instant::now());
    source.wake.until_ms.store(0, Ordering::Release);
    source.latest(&mut batch);
    assert!(batch.is_empty());
    source.observed();
    capture(Instant::now());
    cameras.slots[0]
        .lock()
        .unwrap()
        .failed(std::io::ErrorKind::NotConnected.into());
    source.latest(&mut batch);
    assert!(batch.is_empty());
    capture(Instant::now());
    source.clear();
    source.subscribe([12, 0, 0, 0, 0], None);
    source.observed();
    source.latest(&mut batch);
    assert!(batch.is_empty());
    // Holding the event stream must not retain ownership of the hardware.
    let owner = Arc::downgrade(&cameras);
    drop(cameras);
    assert!(owner.upgrade().is_none());
}

#[test]
fn direct_capture_stays_private_and_yields_to_jpeg_readers() {
    let cameras = fake_cameras();
    let source = CameraEvents::new(cameras.clone());
    let slot = &cameras.slots[0];
    let now = Instant::now();
    assert!(!slot.lock().unwrap().wants_yuyv(now));
    source.observed();
    source.subscribe([12, 0, 0, 0, 0], Some("front_left"));
    {
        let mut guard = slot.lock().unwrap();
        guard.capture(now, &[10]);
        assert!(guard.wants_yuyv(Instant::now()));
        assert!(!guard.wants_yuyv(now + Duration::from_secs(2)));
        guard.is_yuyv = true;
        guard.capture(now, &vec![60; super::super::yuyv::SIZE]);
    }
    let mut jpeg = Vec::new();
    let raw = source.latest(&mut jpeg).unwrap();
    assert!(jpeg.is_empty());
    assert_eq!(raw.at, now);
    assert_eq!(raw.frame.1.len(), super::super::yuyv::SIZE);
    assert_eq!(cameras.health()["front_left"], true);
    assert!(cameras.frames().is_empty());
    assert!(!slot.lock().unwrap().wants_yuyv(Instant::now()));
    source.subscribe([12, 0, 0, 0, 0], None);
    slot.lock()
        .unwrap()
        .capture(Instant::now(), &vec![23; super::super::yuyv::SIZE]);
    assert!(source.latest(&mut jpeg).is_none());
    assert!(jpeg.is_empty());
    assert_eq!(raw.frame.1[0], 60);
}

fn header(socket: &mut TcpStream) -> Value {
    let mut size = [0; 4];
    socket.read_exact(&mut size).unwrap();
    let size = u32::from_be_bytes(size) as usize;
    assert!(size <= 4096);
    let mut data = vec![0; size];
    socket.read_exact(&mut data).unwrap();
    serde_json::from_slice(&data).unwrap()
}

#[test]
fn capture_reaches_real_native_socket_without_another_telemetry_tick() {
    let cameras = fake_cameras();
    let connector = Connector::new("test-01", "test-boot").unwrap();
    let host = NativeCamera::bind_cameras(
        "127.0.0.1:0".parse().unwrap(),
        connector.profile(),
        cameras.clone(),
    )
    .unwrap();
    let mut socket = TcpStream::connect(host.address()).unwrap();
    socket
        .set_read_timeout(Some(Duration::from_secs(1)))
        .unwrap();
    writeln!(
        socket,
        "test-01:test-boot:sourccey-v1-p3-mirrored preview front_bottom:12 1"
    )
    .unwrap();
    assert_eq!(header(&mut socket)["nonce"], 1);
    let start = Instant::now();
    while !host.active() {
        assert!(start.elapsed() < Duration::from_secs(1));
        thread::yield_now();
    }
    let mut status = json!({"capabilities":{}});
    assert!(host.advertise(&mut status));
    assert_eq!(status["native_camera_active"], true);
    // There is no observation thread in this fixture. Only the driver's
    // capture callback can cause the next wire publication.
    let jpeg = [255, 216, 123, 255, 217];
    let at = Instant::now();
    cameras.slots[4].lock().unwrap().capture(at, &jpeg);
    let reply = header(&mut socket);
    assert_eq!(reply["frames"].as_array().unwrap().len(), 1);
    assert_eq!(reply["frames"][0]["name"], "front_bottom");
    let mut image = [0; 5];
    socket.read_exact(&mut image).unwrap();
    assert_eq!(image, jpeg);
    eprintln!("Synthetic driver to local socket in {:?}", at.elapsed());
    drop(host);
    // A live peer must not keep the camera task or its subscription alive.
    let mut remaining = [0];
    assert_eq!(socket.read(&mut remaining).unwrap(), 0);
    let start = Instant::now();
    while cameras.slots[4].lock().unwrap().listener.is_some() {
        assert!(start.elapsed() < Duration::from_secs(1));
        thread::yield_now();
    }
}

#[cfg(not(all(target_os = "linux", target_pointer_width = "64")))]
#[test]
fn mapped_capture_keeps_ownership_across_a_copy_fallback_and_never_leaks_into_jpeg() {
    use super::super::{dma::Lease, yuyv::SIZE};
    let cameras = fake_cameras();
    let source = CameraEvents::new(cameras.clone());
    source.observed();
    source.subscribe([12, 0, 0, 0, 0], Some("front_left"));
    let slot = &cameras.slots[0];
    let bytes = Arc::new(vec![77; SIZE]);
    let stamp = Instant::now();
    {
        let mut guard = slot.lock().unwrap();
        guard.is_yuyv = true;
        guard.mapped_capture(stamp, Lease::synthetic(bytes.clone()));
    }
    let mut jpeg = Vec::new();
    let raw = source.latest(&mut jpeg).unwrap();
    assert!(jpeg.is_empty() && raw.frame.1.is_empty());
    assert!(cameras.frames().is_empty());
    slot.lock()
        .unwrap()
        .capture(Instant::now(), &vec![31; SIZE]);
    let copy = source.latest(&mut jpeg).unwrap();
    assert!(copy.mapped.is_none());
    assert_eq!(copy.frame.1[0], 31);
    let lease = raw.mapped.unwrap();
    assert!(lease.read(|data| data.as_ptr() == bytes.as_ptr() && data[0] == 77));
    drop(lease);
    assert_eq!(Arc::strong_count(&bytes), 1);
}
