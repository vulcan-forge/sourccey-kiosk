pub mod drivers {
    pub mod audio;
    pub mod motors;
    pub use vulcan_camera as cameras;
    pub use vulcan_sensors::{battery, imu, lidar};
}
pub use vulcan_sourccey_arm::calibration;
pub mod control;
pub mod maintenance;
pub mod networking;
#[cfg(feature = "relay")]
#[path = "networking/relay.rs"]
pub mod relay;
pub use vulcan_connector::{lan, safety};
pub mod telemetry;
