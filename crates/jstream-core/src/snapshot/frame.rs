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
//!
//! A model's live textures aren't kept: they are the pictures its chains drew, which a
//! later chain of the same composition may draw again. What every draw of a scene's
//! models gathers them into, with the models' drives, probes and draws, is a [`Scratch`]
//! vector: emptied, not let go, so a frame allocates none of them again.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Arc;

use jstream_media::MediaTime;
use jstream_protocol::{ItemGeometry, MAX_MOTION_MODIFIERS, MotionSetting, SceneCamera, SceneId};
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
    /// Each driven item's material drives, by the item's address and the time.
    drives: Vec<((usize, MediaTime), KeptDrives)>,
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
    pub(crate) drives: u64,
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

/// How an item's modifiers drive its model's materials this frame
/// ([`crate::sourced::materials`]): the drives, and how many of them there are.
pub(crate) type Drives<'a> = (
    [jstream_render::MaterialDrive<'a>; MAX_MOTION_MODIFIERS],
    usize,
);

/// [`Drives`] as a [`SceneFrame`] keeps them, without borrowing the shot: each drive with
/// the index of the item's drive that names its material, and a material of `Some("")`
/// for one that names any.
type KeptDrives = (
    [(usize, jstream_render::MaterialDrive<'static>); MAX_MOTION_MODIFIERS],
    usize,
);

/// A model's live textures and the picture it reflects, as [`super::model_maps`] gives
/// them.
pub(crate) type Pictures<'a> = (
    Vec<jstream_render::LiveTexture<'a>>,
    Option<&'a jstream_render::Image>,
);

/// The vectors a draw of a scene's models fills and empties again, kept between draws so
/// each reuses the room the last one made (#1982). What they hold borrows what one draw
/// reads, so each is kept empty and `'static`, and [`lend`] hands it out for the draw's
/// own lifetime: take it, [`lend`] it, fill it, and set it back through [`lend`] once
/// nothing borrows from it. A draw that returns early drops its vector, and the next
/// allocates one again.
#[derive(Default)]
pub(crate) struct Scratch {
    pub(crate) drives: Cell<Vec<Drives<'static>>>,
    pub(crate) pictures: Cell<Vec<Pictures<'static>>>,
    pub(crate) probes: Cell<Vec<Option<jstream_render::ProbeLookup<'static>>>>,
    pub(crate) uploaded: Cell<Vec<Option<&'static jstream_render::GpuModel>>>,
    pub(crate) shared: Cell<Vec<jstream_render::SharedModel<'static>>>,
    pub(crate) drawn: Cell<Vec<usize>>,
}

/// `kept`, emptied, as a vector of `U` with its room: `T` and `U` differ only in what
/// they borrow, so the standard library collects into the same allocation.
pub(crate) fn lend<T, U>(mut kept: Vec<T>) -> Vec<U> {
    kept.clear();
    kept.into_iter()
        .map(|_| unreachable!("the vector was emptied"))
        .collect()
}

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
        self.drives.clear();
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

    /// The drives kept for the item at `key.0` at `key.1`, whose own drives are `of`.
    pub(crate) fn drives<'s>(
        &mut self,
        key: (usize, MediaTime),
        of: &'s [(MotionSetting, jstream_anim::Modifier)],
    ) -> Option<Drives<'s>> {
        #[cfg(test)]
        {
            self.asked.drives += 1;
        }
        let (_, (kept, n)) = self.drives.iter().find(|(kept, _)| *kept == key)?;
        let mut out = [jstream_render::MaterialDrive::default(); MAX_MOTION_MODIFIERS];
        for (out, (setting, drive)) in out.iter_mut().zip(&kept[..*n]) {
            *out = jstream_render::MaterialDrive {
                material: drive
                    .material
                    .and(of.get(*setting))
                    .and_then(|(setting, _)| setting.material.as_deref()),
                ..*drive
            };
        }
        Some((out, *n))
    }

    /// Keeps `drives`, worked out from `of`, for the item at `key.0` at `key.1`.
    pub(crate) fn keep_drives(
        &mut self,
        key: (usize, MediaTime),
        of: &[(MotionSetting, jstream_anim::Modifier)],
        (drives, n): &Drives<'_>,
    ) {
        #[cfg(test)]
        {
            self.worked.drives += 1;
        }
        let mut kept = [(0, jstream_render::MaterialDrive::default()); MAX_MOTION_MODIFIERS];
        for (kept, drive) in kept.iter_mut().zip(&drives[..*n]) {
            // Which of the item's drives the material's name is borrowed from.
            let named = drive.material.map(str::as_ptr);
            let setting = of
                .iter()
                .position(|(setting, _)| setting.material.as_deref().map(str::as_ptr) == named)
                .unwrap_or(0);
            *kept = (
                setting,
                jstream_render::MaterialDrive {
                    material: drive.material.map(|_| ""),
                    ..*drive
                },
            );
        }
        self.drives.push((key, (kept, *n)));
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
    use super::{SceneFrame, lend};
    use jstream_anim::{Clock, Kind, Modifier, Property};
    use jstream_media::MediaTime;
    use jstream_protocol::MotionSetting;

    /// Drives kept for an item read back as they were worked out, each naming the
    /// material the item's own drive names, and only for that item at that time.
    #[test]
    fn kept_drives_read_back_naming_their_materials() {
        let of: Vec<(MotionSetting, Modifier)> = [
            ("roughness", None, "0.25"),
            ("color", Some("paint"), "0.5"),
            ("metallic", Some("trim"), "-0.5"),
        ]
        .into_iter()
        .map(|(param, material, id)| {
            (
                MotionSetting {
                    param: param.into(),
                    material: material.map(Into::into),
                },
                Modifier {
                    id: id.into(),
                    property: Property::X,
                    kind: Kind::Drift {
                        rate_per_s: 0.0,
                        wrap: None,
                    },
                    clock: Clock::Engine,
                    enabled: true,
                    replace: false,
                },
            )
        })
        .collect();
        let worked = crate::sourced::materials(
            &of,
            |m, own| own + m.id.parse::<f64>().unwrap_or(f64::NAN),
            |_| None,
        );
        assert_eq!(worked.1, 3);
        let mut frame = SceneFrame::default();
        let timebase = jstream_media::Timebase::new(1, 1000).expect("a timebase");
        let at = MediaTime::zero(timebase);
        frame.keep_drives((7, at), &of, &worked);
        let read = frame.drives((7, at), &of).expect("kept");
        assert_eq!(read, worked);
        assert_eq!(read.0[1].material, Some("paint"));
        assert_eq!(read.0[2].material, Some("trim"));
        assert!(frame.drives((8, at), &of).is_none(), "another item's");
        assert!(
            frame
                .drives((7, MediaTime::new(1, timebase)), &of)
                .is_none(),
            "another time's"
        );
        frame.clear();
        assert!(
            frame.drives((7, at), &of).is_none(),
            "the next composition's"
        );
    }

    /// A lent vector keeps its room for values that borrow something else.
    #[test]
    fn a_lent_vector_keeps_its_room() {
        let kept: Vec<&'static str> = Vec::with_capacity(16);
        let room = kept.capacity();
        let owned = String::from("borrowed");
        let mut lent: Vec<&str> = lend(kept);
        lent.push(&owned);
        assert!(lent.capacity() >= room);
        let back: Vec<&'static str> = lend(lent);
        assert!(back.is_empty());
        assert!(back.capacity() >= room);
    }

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
