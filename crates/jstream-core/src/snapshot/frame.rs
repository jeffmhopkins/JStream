//! What a shot's 3D scenes look like at one moment, worked out once a composition
//! (#1982): each pass's moved camera, each scene's placed lights, and each layer's pose.
//! Everything that draws a scene in that composition reads these, rather than working
//! them out again: the scene pass, its models, its view depth, its shadow maps, its
//! floor mirror, its surface buffer and its probe faces. Each is worked out the first
//! time it is asked for, so what is drawn first still draws first, and kept until
//! [`SceneFrame::clear`] as [`super::compose_metered`] starts the next composition.
//!
//! Every key is an address into the shot being composed, or into the uploads and
//! placements it reads, so a value holds only between [`SceneFrame::clear`] and the end of
//! that composition: a caller outside [`super::compose_metered`] clears it first.

use std::collections::HashMap;
use std::sync::Arc;

use jstream_media::MediaTime;
use jstream_protocol::{ItemGeometry, SceneCamera, SceneId};
use jstream_render::{BlendMode, Crop, Placement};

/// The frame's values, by what they were worked out from.
#[derive(Default)]
pub(crate) struct SceneFrame {
    cameras: Vec<(CameraKey, Option<SceneCamera>)>,
    lights: Vec<(LightsKey, Arc<[PlacedLight]>)>,
    poses: HashMap<PoseKey, Option<Posed>>,
    /// Each environment light's sky, without its picture, by its placement's address.
    environments: Vec<((usize, MediaTime), Sky)>,
    /// The rigged models posed on the GPU, by model address, with the address of the
    /// palette each holds now.
    posed: Vec<(usize, usize)>,
    /// How many of each were worked out, for tests.
    #[cfg(test)]
    pub(crate) worked: Worked,
    /// How many of each were asked for, for tests.
    #[cfg(test)]
    pub(crate) asked: Worked,
}

/// A scene, and the time its lights are placed at.
type LightsKey = (SceneId, MediaTime);

/// How many cameras, scenes' lights and poses a [`SceneFrame`] worked out.
#[cfg(test)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Worked {
    pub(crate) cameras: u64,
    pub(crate) lights: u64,
    pub(crate) poses: u64,
    pub(crate) environments: u64,
}

/// What a pass's moved camera is worked out from ([`super::moved_camera`]): the pass's
/// planned camera, by address in the shot, its base camera, the time and when the pass
/// was first shown.
#[derive(Clone, Copy, PartialEq)]
pub(crate) struct CameraKey {
    pub(crate) planned: usize,
    pub(crate) base: Option<SceneCamera>,
    pub(crate) at: MediaTime,
    pub(crate) shown: Option<MediaTime>,
}

/// What a layer's pose is worked out from ([`super::layer_pose`]): the layer, by address
/// in the shot, the time, the canvas size and its image's extent.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
pub(crate) struct PoseKey {
    layer: usize,
    at: (i64, jstream_media::Timebase),
    size: [u32; 2],
    extent: Option<(u32, u32)>,
}

impl PoseKey {
    pub(crate) fn new(
        layer: usize,
        at: MediaTime,
        size: [f32; 2],
        extent: Option<(u32, u32)>,
    ) -> Self {
        Self {
            layer,
            at: (at.ticks(), at.timebase()),
            size: size.map(f32::to_bits),
            extent,
        }
    }
}

/// Where a layer is placed and how it is shown, before what depends on the camera it is
/// seen through or on what this frame has drawn so far.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Posed {
    pub(crate) placement: Placement,
    pub(crate) crop: Crop,
    pub(crate) opacity: f32,
    pub(crate) blend: BlendMode,
}

/// An environment light's sky ([`super::environment_at`]) without its picture, how its
/// item's modifiers change it, and its item's opacity.
pub(crate) type Sky = (
    jstream_render::Environment<'static>,
    crate::sourced::SkyLook,
    f32,
);

/// A light a scene places, before it is seen through a camera: a billboard light turns
/// to face each camera ([`super::scene_lights`]).
#[derive(Clone, Copy, Debug)]
pub(crate) struct PlacedLight {
    pub(crate) geometry: ItemGeometry,
    pub(crate) kind: jstream_render::LightKind,
    pub(crate) look: crate::sourced::LightLook,
    /// Its item's opacity.
    pub(crate) opacity: f32,
    /// It casts shadows.
    pub(crate) shadows: bool,
}

impl SceneFrame {
    /// Forgets every value: the next composition works them out again.
    pub(crate) fn clear(&mut self) {
        self.cameras.clear();
        self.lights.clear();
        self.poses.clear();
        self.posed.clear();
        self.environments.clear();
    }

    /// Forgets which models were posed this composition, so each is posed again when
    /// next drawn: an upload replaced mid-composition may sit where a posed one did
    /// ([`crate::chain::Chains::upload_model`]).
    pub(crate) fn forget_posed(&mut self) {
        self.posed.clear();
    }

    /// The sky kept for the environment light placed at `key.0`, at `key.1`.
    pub(crate) fn environment(&mut self, key: (usize, MediaTime)) -> Option<Sky> {
        #[cfg(test)]
        {
            self.asked.environments += 1;
        }
        self.environments
            .iter()
            .find(|(kept, _)| *kept == key)
            .map(|(_, sky)| *sky)
    }

    pub(crate) fn keep_environment(&mut self, key: (usize, MediaTime), sky: Sky) {
        #[cfg(test)]
        {
            self.worked.environments += 1;
        }
        self.environments.push((key, sky));
    }

    /// Whether the rigged model at `model` must be posed with the palette at `palette`:
    /// it isn't already, since another palette may have been written over it this
    /// composition (two items showing one model in different poses). It then counts as
    /// posed with `palette`.
    pub(crate) fn first_pose(&mut self, model: usize, palette: usize) -> bool {
        match self.posed.iter_mut().find(|(kept, _)| *kept == model) {
            Some((_, kept)) if *kept == palette => false,
            Some((_, kept)) => {
                *kept = palette;
                true
            }
            None => {
                self.posed.push((model, palette));
                true
            }
        }
    }

    /// The camera kept for `key`, if one was worked out.
    pub(crate) fn camera(&mut self, key: &CameraKey) -> Option<Option<SceneCamera>> {
        #[cfg(test)]
        {
            self.asked.cameras += 1;
        }
        self.cameras
            .iter()
            .find(|(kept, _)| kept == key)
            .map(|(_, camera)| *camera)
    }

    pub(crate) fn keep_camera(&mut self, key: CameraKey, camera: Option<SceneCamera>) {
        #[cfg(test)]
        {
            self.worked.cameras += 1;
        }
        self.cameras.push((key, camera));
    }

    /// The lights kept for scene `scene` at `at`, if they were worked out.
    pub(crate) fn lights(&mut self, scene: &SceneId, at: MediaTime) -> Option<Arc<[PlacedLight]>> {
        #[cfg(test)]
        {
            self.asked.lights += 1;
        }
        self.lights
            .iter()
            .find(|((kept, when), _)| kept == scene && *when == at)
            .map(|(_, lights)| Arc::clone(lights))
    }

    pub(crate) fn keep_lights(
        &mut self,
        scene: &SceneId,
        at: MediaTime,
        lights: Arc<[PlacedLight]>,
    ) {
        #[cfg(test)]
        {
            self.worked.lights += 1;
        }
        self.lights.push(((scene.clone(), at), lights));
    }

    /// The pose kept for `key`, if it was worked out.
    pub(crate) fn pose(&mut self, key: &PoseKey) -> Option<Option<Posed>> {
        #[cfg(test)]
        {
            self.asked.poses += 1;
        }
        self.poses.get(key).copied()
    }

    pub(crate) fn keep_pose(&mut self, key: PoseKey, posed: Option<Posed>) {
        #[cfg(test)]
        {
            self.worked.poses += 1;
        }
        self.poses.insert(key, posed);
    }
}

#[cfg(test)]
mod tests {
    use super::SceneFrame;

    /// A model posed with one palette, then another, is posed again when the first
    /// comes back: the GPU holds the palette written last.
    #[test]
    fn a_model_is_posed_again_when_its_palette_changes_back() {
        let mut frame = SceneFrame::default();
        assert!(frame.first_pose(1, 10));
        assert!(!frame.first_pose(1, 10));
        assert!(frame.first_pose(1, 20));
        assert!(frame.first_pose(1, 10));
        assert!(frame.first_pose(2, 10));
        frame.forget_posed();
        assert!(frame.first_pose(1, 10));
    }
}
