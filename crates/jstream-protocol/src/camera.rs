//! A device's camera feeding a `remote_camera` source over its protocol connection
//! (0.210, [ADR-0283](../../../docs/adr/0283-a-phones-camera-reaches-a-scene-over-the-network-listener.md)).
//!
//! A page on a paired device sends `camera.attach`, gets a channel and a
//! [`CameraFormat`], and sends its pictures and sound as binary frames of the
//! `camera_video` and `camera_audio` stream kinds on that channel.

use schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// The rate a camera's sound is sent at, in hertz: the mixer's own, so nothing is
/// resampled.
pub const CAMERA_AUDIO_RATE: u32 = 48_000;

/// The most bytes one camera frame's payload may have: a 1080p keyframe at the highest
/// bit rate fits with room to spare.
pub const MAX_CAMERA_FRAME_BYTES: usize = 2 * 1024 * 1024;

/// Which of a device's cameras a feed starts with.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Hash, Serialize, Deserialize, JsonSchema)]
#[serde(rename_all = "snake_case")]
#[non_exhaustive]
pub enum CameraFacing {
    /// The camera on the back, facing away from the person holding the device.
    #[default]
    Back,
    /// The camera on the front, facing the person.
    Front,
}

impl CameraFacing {
    /// The name the `camera` setting uses.
    pub fn as_str(self) -> &'static str {
        match self {
            CameraFacing::Back => "back",
            CameraFacing::Front => "front",
        }
    }

    /// The facing a `camera` setting names, if any.
    pub fn from_name(name: &str) -> Option<Self> {
        match name {
            "back" => Some(CameraFacing::Back),
            "front" => Some(CameraFacing::Front),
            _ => None,
        }
    }
}

/// What a `remote_camera` source asks the device that feeds it to capture and send
/// (`camera.attach`'s answer), from the source's settings.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize, JsonSchema)]
#[non_exhaustive]
pub struct CameraFormat {
    /// The picture's width, in pixels, for the camera held in landscape. A device held
    /// upright sends it turned: as tall as this is wide.
    pub width: u32,
    /// The picture's height, in pixels, for the camera held in landscape.
    pub height: u32,
    /// Frames per second.
    pub fps: u32,
    /// The video bit rate, in kilobits per second.
    pub bitrate_kbps: u32,
    /// How often the device sends a keyframe unasked, in milliseconds.
    pub keyframe_ms: u32,
    /// The camera to start with.
    pub facing: CameraFacing,
    /// Whether to send the microphone's sound.
    pub microphone: bool,
}

impl CameraFormat {
    /// A format.
    pub fn new(width: u32, height: u32, fps: u32, bitrate_kbps: u32) -> Self {
        CameraFormat {
            width,
            height,
            fps,
            bitrate_kbps,
            keyframe_ms: 2_000,
            facing: CameraFacing::Back,
            microphone: true,
        }
    }

    /// The same format, starting with the camera that faces this way.
    #[must_use]
    pub fn facing(mut self, facing: CameraFacing) -> Self {
        self.facing = facing;
        self
    }

    /// The same format, with the microphone's sound sent or not.
    #[must_use]
    pub fn microphone(mut self, microphone: bool) -> Self {
        self.microphone = microphone;
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn facings_round_trip_their_names() {
        for facing in [CameraFacing::Back, CameraFacing::Front] {
            assert_eq!(CameraFacing::from_name(facing.as_str()), Some(facing));
            let json = serde_json::to_value(facing).unwrap();
            assert_eq!(json, facing.as_str());
        }
        assert_eq!(CameraFacing::from_name("side"), None);
    }
}
