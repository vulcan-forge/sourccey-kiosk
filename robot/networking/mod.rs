//! Protocol 3 is shared with Studio through the SDK robot connector.
//! Authorize every decoded action on the hardware owner before dispatch.
pub use vulcan_connector::{
    connector, control_channel, decode_action, discovery_reply, discovery_reply_versioned,
    discovery_reply_with_actions, encode_observation, encode_with_lidar, encoded_telemetry, Action,
    COLUMNS, COMMAND_PORT, DISCOVERY_PORT, FLAGS, MAX_COMMAND_BYTES, NATIVE_CAMERA_PORT,
    NATIVE_CONTROL_PORT, OBSERVATION_PORT, PREVIEW_PORT, PROTOCOL_VERSION,
};
pub mod native_camera {
    pub use vulcan_camera::NativeCamera;
}
pub mod preview {
    pub use vulcan_camera::Preview;
}

#[cfg(test)]
mod tests;
