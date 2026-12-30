pub mod drivers {
    pub mod audio;
    pub mod battery;
    pub mod cameras;
    pub mod imu;
    pub mod lidar;
    pub mod motors;
}
pub mod calibration;
pub mod control;
#[path = "networking/lan.rs"]
pub mod lan;
pub mod maintenance;
pub mod networking;
#[cfg(feature = "relay")]
#[path = "networking/relay.rs"]
pub mod relay;
pub mod safety;
pub mod telemetry;
