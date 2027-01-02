//! The host owns authorization and the SDK owns the motor drivers.
#[cfg(target_os = "linux")]
pub use vulcan_sourccey_arm::motors::commissioning;
#[cfg(all(test, target_os = "linux"))]
pub(crate) use vulcan_sourccey_arm::motors::simulation::{
    pan_bus, simulated_follower, simulated_lift_arm, simulated_pan, simulated_pan_return,
    FollowerScenario, LiftTrace,
};
pub use vulcan_sourccey_arm::motors::{Arm, Side};
pub use vulcan_sourccey_base::{body_velocity, wheels, Base, LiftSensor};

// Sourccey's longitudinal motor polarity is reversed relative to the SDK
// body frame (+X forward). Apply it once, at the physical driver boundary.
pub(crate) const INVERT_FORWARD: bool = true;

pub(crate) fn open_base(chip: i32) -> std::io::Result<Base> {
    Base::open(chip, INVERT_FORWARD)
}
