//! Motion modifiers as a shot draws them.
//!
//! Planning copies each drawn item's effective modifiers (its own, or a keyframe
//! scene's override) into the shot as `jstream-anim`'s model. The render thread
//! evaluates them as each frame is drawn, as pure functions of the frame's time on the
//! media clock (decision 2), and moves the item's box, crop and opacity by what they
//! give: positions, angles and crop edges add, scale and opacity multiply by `1 + v`.
//! The collection never changes. During a transition, a track that pairs two items
//! blends both sides' outputs by the track's eased progress, so a sway changes pace
//! across a Move without a jump.
//!
//! The `shown` clock counts from when an item was first drawn in an unbroken run of
//! plans: [`ShownSince`] keeps that time per item on the control side, and each shot
//! carries it.
//!
//! The `triggered` clock counts from when `item.trigger_motion` last fired a modifier
//! (#1107): [`Fired`] keeps those times per item on the control side, and each program
//! shot carries them, so a fire re-plans the shot and the render thread draws the
//! impulse from the next frame.
//!
//! # Behaviour
//!
//! **Motion** (`motion.rs`): an item's
//! motion modifiers, turned into `jstream-anim`'s once when the shot is planned, are
//! evaluated each time a pass draws the item, at the frame's animation time, and added
//! to its placement, crop and opacity after any live value (`apply`: position, size,
//! rotation, tilt, turn and depth of a geometry, position, scale and rotation of a legacy
//! placement, crop rounded and never below 0, opacity kept within 0 and `MAX_OPACITY`, so a gain above 1 (#1101) stays one; a 3D model's drawn layer,
//! already placed in its pixels, stays put). An item whose effects run over the canvas
//! moves inside its canvas-sized layer, which stays over the canvas, also in
//! a transition, where that layer takes only the motion's opacity. The item's
//! stored values never change. A shot with motion anywhere (`Shot::moves`) changes with
//! time (`Shot::changes_with_time`), as a running transition does, so a preview stream
//! sends it each frame too. During a transition each track
//! carries both sides' motion (`TrackMotion`): a matched pair blends their offsets by
//! the eased progress, an appearing item moves by its new side's and a disappearing one
//! by its old side's. The `shown` clock starts when an item starts being drawn in any
//! pass of the program shot, a video mix's and a chain phase's included (a scene with
//! a chain draws its items there): the engine keeps when each drawn
//! item appeared (`ShownSince`) and stamps it on each program shot it publishes
//! (`Shot::set_shown`). Scene and source preview shots aren't stamped, so a `shown`
//! modifier stays at its start there. The `triggered` clock (#1107) starts when
//! `item.trigger_motion` fires a modifier: the engine keeps when each item's modifiers
//! were last fired (`Fired`: all of them together, or one by ID, a modifier counting from
//! the later), forgets a fire after an hour (the longest an impulse runs), stamps the
//! fires on each program shot (`Shot::set_fired`) and plans the shot again, so the render
//! thread draws the fire from its next frame. A fire changes no `rev` and emits nothing;
//! a preview shot isn't stamped, so a `triggered` modifier adds nothing there. An item
//! with only `triggered` modifiers still counts as moving, so its shot draws each frame
//! while it waits to be fired.
//! A legacy placement's signed scale keeps its flip,
//! and a moved box past what `item.set_geometry` takes (`MAX_DRAWN_PX`), or a moved
//! legacy transform past `ItemTransform::check_drawable`'s bounds, stays unmoved (#1130).
//! `item.set_transform` stores a transform past those bounds, and motion
//! moves one only where every moved value is back within them (a shrinking modifier).

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Arc;

use jstream_anim::{Modifier, Offsets, Property};
use jstream_graph::Item as GraphItem;
use jstream_media::MediaTime;
use jstream_protocol::{Finite32, ItemId, MAX_OPACITY, Size, Vec2};
use jstream_render::transition::{Endpoint, Track};
use jstream_render::{Crop, Placement};

/// An item's modifiers, in order, shared by every place a shot holds them. Empty for
/// an item that doesn't move.
pub(crate) type Motion = Arc<[Modifier]>;

/// `item`'s modifiers, as the shot holds them.
pub(crate) fn of(item: &GraphItem) -> Motion {
    if item.motion().is_empty() {
        return Arc::from([]);
    }
    jstream_graph::anim_modifiers(item.motion()).into()
}

/// When each item a shot draws was first drawn, in the run of shots that have drawn it
/// since: the origin of its `shown` clock. An item that leaves the shot starts again
/// when it comes back.
#[derive(Debug, Default)]
pub(crate) struct ShownSince {
    since: BTreeMap<ItemId, MediaTime>,
}

impl ShownSince {
    /// Notes that `drawn` are the items a shot planned at `now` draws: each one new to
    /// it starts at `now`, and one no longer drawn is forgotten. Returns the times of
    /// the items `drawn` names, for the shot.
    pub(crate) fn update(
        &mut self,
        drawn: &BTreeSet<ItemId>,
        now: MediaTime,
    ) -> BTreeMap<ItemId, MediaTime> {
        self.since.retain(|item, _| drawn.contains(item));
        for item in drawn {
            self.since.entry(item.clone()).or_insert(now);
        }
        self.since.clone()
    }
}

/// How long a fire is kept: the longest impulse a modifier can run, one hour. A
/// modifier fired longer ago than that is still again, so forgetting it changes
/// nothing drawn.
const FIRE_KEPT_S: f64 = 3600.0;

/// When each item's `triggered` modifiers were last fired (#1107): the origin of their
/// clock. Firing every modifier of an item and firing one by ID are kept apart, and a
/// modifier counts from the later of the two.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fired {
    items: BTreeMap<ItemId, Fires>,
}

/// When one item's `triggered` modifiers were last fired.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct Fires {
    /// When every one of them was last fired together.
    all: Option<MediaTime>,
    /// When each was last fired by its ID.
    each: BTreeMap<String, MediaTime>,
}

impl Fires {
    /// When the modifier `id` was last fired, if it was.
    pub(crate) fn at(&self, id: &str) -> Option<MediaTime> {
        self.all.max(self.each.get(id).copied())
    }
}

impl Fired {
    /// Fires `modifier`, or every modifier when it is `None`, of `item` at `now`, and
    /// forgets every fire too old to still move anything.
    pub(crate) fn fire(&mut self, item: &ItemId, modifier: Option<&str>, now: MediaTime) {
        self.forget_before(now);
        let fires = self.items.entry(item.clone()).or_default();
        match modifier {
            Some(id) => {
                fires.each.insert(id.to_owned(), now);
            }
            None => {
                fires.all = Some(now);
                fires.each.clear();
            }
        }
    }

    /// Forgets the fires more than [`FIRE_KEPT_S`] before `now`.
    fn forget_before(&mut self, now: MediaTime) {
        let fresh = |at: &MediaTime| now.as_secs_f64() - at.as_secs_f64() <= FIRE_KEPT_S;
        self.items.retain(|_, fires| {
            fires.all = fires.all.filter(fresh);
            fires.each.retain(|_, at| fresh(at));
            fires.all.is_some() || !fires.each.is_empty()
        });
    }

    /// `item`'s fires, if any are kept.
    pub(crate) fn of(&self, item: &ItemId) -> Option<&Fires> {
        self.items.get(item)
    }
}

/// What `motion` adds to an item at `at`, which was first shown at `shown`, if it is,
/// and whose `triggered` modifiers were fired as `fires` says. `heard` gives an audio
/// modifier's level for the tick, by modifier ID ([`crate::reactive`]); one it
/// has none for reads as silence. Allocates nothing.
#[cfg(test)]
pub(crate) fn offsets(
    motion: &[Modifier],
    at: MediaTime,
    shown: Option<MediaTime>,
    fires: Option<&Fires>,
    heard: impl Fn(&str) -> Option<f32>,
) -> Offsets {
    offsets_scaled(motion, at, shown, fires, heard, |_| 1.0)
}

/// As [`offsets`], each modifier's value multiplied by `amount` of its ID: what its
/// `amount` channel sets. Allocates nothing.
pub(crate) fn offsets_scaled(
    motion: &[Modifier],
    at: MediaTime,
    shown: Option<MediaTime>,
    fires: Option<&Fires>,
    heard: impl Fn(&str) -> Option<f32>,
    amount: impl Fn(&str) -> f32,
) -> Offsets {
    if motion.is_empty() {
        return Offsets::IDENTITY;
    }
    let engine_s = at.as_secs_f64();
    let since = |origin: MediaTime| (engine_s - origin.as_secs_f64()).max(0.0);
    let shown_s = shown.map(since);
    let fired = |id: &str| fires.and_then(|fires| fires.at(id)).map(since);
    jstream_anim::evaluate_scaled(motion, engine_s, shown_s, fired, heard, amount)
}

/// `geometry` moved `forward` pixels along its heading: where its rotation, turn and tilt
/// point its front, into the scene (away from the viewer) when they are all 0. `None`
/// for a move that isn't finite.
fn along_heading(
    geometry: jstream_protocol::ItemGeometry,
    forward: f32,
) -> Option<jstream_protocol::ItemGeometry> {
    if forward == 0.0 {
        return Some(geometry);
    }
    let pose = crate::pilot::vehicle::Pose::of(&geometry);
    let [dx, dy, dz] = pose.turn.rotate([0.0, 0.0, -1.0]);
    let forward = f64::from(forward);
    let mut moved = geometry;
    moved.center = Vec2::new(
        (f64::from(geometry.center.x.get()) + dx * forward) as f32,
        (f64::from(geometry.center.y.get()) + dy * forward) as f32,
    )?;
    moved.depth_px = Finite32::new((f64::from(geometry.depth_px.get()) + dz * forward) as f32)?;
    Some(moved)
}

/// `placement`, `crop` and `opacity` moved by `by`. A legacy transform moves and turns
/// about its top-left corner and scales from it, and has no tilt, turn, depth or
/// perspective to add to.
/// A crop edge never goes below 0 and is rounded to whole source pixels.
pub(crate) fn apply(
    by: &Offsets,
    placement: Placement,
    crop: Crop,
    opacity: f32,
) -> (Placement, Crop, f32) {
    if by.is_identity() {
        return (placement, crop, opacity);
    }
    let placement = match placement {
        Placement::Geometry(geometry) => {
            let moved = (|| {
                let [width, height] =
                    by.size_of(geometry.size.width.get(), geometry.size.height.get());
                let size = Size::try_new(width, height).ok()?;
                Some(jstream_protocol::ItemGeometry {
                    center: Vec2::new(
                        by.on(Property::X, geometry.center.x.get()),
                        by.on(Property::Y, geometry.center.y.get()),
                    )?,
                    size,
                    rotation_deg: Finite32::new(
                        by.on(Property::Rotation, geometry.rotation_deg.get()),
                    )?,
                    tilt_deg: Finite32::new(by.on(Property::Tilt, geometry.tilt_deg.get()))?,
                    turn_deg: Finite32::new(by.on(Property::Turn, geometry.turn_deg.get()))?,
                    depth_px: Finite32::new(by.on(Property::Depth, geometry.depth_px.get()))?,
                    perspective_px: match by
                        .perspective_of(geometry.perspective_px.map(|p| p.get()))
                    {
                        Some(p) => Some(Finite32::new(p)?),
                        None => None,
                    },
                    ..geometry
                })
                .and_then(|moved| along_heading(moved, by.heading_of()))
            })();
            // A scale that shrinks it to nothing, a value that isn't finite, or a box the
            // compositor couldn't draw (stacked scales past `MAX_DRAWN_PX`, as
            // `item.set_geometry` refuses) leaves it where it is.
            Placement::Geometry(moved.filter(|g| drawable(*g)).unwrap_or(geometry))
        }
        Placement::Legacy(transform) => {
            let mut moved = transform;
            moved.position[0] = by.on(Property::X, moved.position[0]);
            moved.position[1] = by.on(Property::Y, moved.position[1]);
            // A legacy scale is signed, a negative one flipping its axis: motion scales
            // the size and keeps the flip.
            let [width, height] = by.size_of(moved.scale[0].abs(), moved.scale[1].abs());
            moved.scale[0] = moved.scale[0].signum() * width;
            moved.scale[1] = moved.scale[1].signum() * height;
            moved.rotation_deg = by.on(Property::Rotation, moved.rotation_deg);
            // One past `ItemTransform::check_drawable`'s bounds (stacked scales past
            // `MAX_LEGACY_SCALE`, a value that isn't finite) stays where it is (#1130),
            // so a stored transform already past them moves only where the moved one
            // is back within them.
            Placement::Legacy(if legacy_drawable(moved) {
                moved
            } else {
                transform
            })
        }
        // A model's drawn layer is already placed in its pixels, drawn flat
        // from the canvas's top-left; its geometry only sorts it, so motion leaves it.
        layer @ Placement::Layer(_) => layer,
    };
    let edge = |px: u32, edge: Property| by.on(edge, px as f32).round().max(0.0) as u32;
    let crop = Crop {
        left: edge(crop.left, Property::CropLeft),
        top: edge(crop.top, Property::CropTop),
        right: edge(crop.right, Property::CropRight),
        bottom: edge(crop.bottom, Property::CropBottom),
    };
    (placement, crop, opacity_of(by, opacity))
}

/// `opacity` multiplied by `by`'s factor, within 0 and [`MAX_OPACITY`]: an opacity above
/// 1 is a gain on the item's light (#1101), so motion keeps it rather than clamp it to 1.
pub(crate) fn opacity_of(by: &Offsets, opacity: f32) -> f32 {
    (by.base(Property::Opacity, opacity) * by.opacity).clamp(0.0, MAX_OPACITY)
}

/// A track's endpoint moved by `by`: [`apply`] on its box, crop and opacity.
pub(crate) fn apply_endpoint(by: &Offsets, at: Endpoint) -> Endpoint {
    let (placement, crop, opacity) =
        apply(by, Placement::Geometry(at.geometry), at.crop, at.opacity);
    let Placement::Geometry(geometry) = placement else {
        return at;
    };
    Endpoint {
        geometry,
        crop,
        opacity,
        ..at
    }
}

/// The modifiers of the two items a transition's track moves between: the item it
/// leaves and the one it arrives at, each with its ID, for its `shown` clock. An item
/// that isn't moving between two, and a track with only one end, has the same on both
/// sides, and is drawn with `to`.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TrackMotion {
    pub(crate) from: (ItemId, Motion),
    pub(crate) to: (ItemId, Motion),
}

impl TrackMotion {
    /// One item's modifiers on both sides.
    pub(crate) fn same(item: ItemId, motion: Motion) -> Self {
        Self {
            from: (item.clone(), motion.clone()),
            to: (item, motion),
        }
    }

    /// Whether neither side moves.
    pub(crate) fn is_still(&self) -> bool {
        self.from.1.is_empty() && self.to.1.is_empty()
    }

    /// What it adds to `track`'s item `elapsed_ms` into the transition, with `of` giving
    /// what one item's modifiers add at the frame's time: the leaving side's alone
    /// before a pair starts to move and the arriving side's once it has, blended by the
    /// track's eased progress in between. An appearing track takes the arriving side's
    /// and a disappearing one the leaving side's.
    pub(crate) fn offsets(
        &self,
        track: &Track,
        elapsed_ms: f32,
        of: impl Fn(&ItemId, &[Modifier]) -> Offsets,
    ) -> Offsets {
        self.offsets_on(track, elapsed_ms, [true, true], of)
    }

    /// [`Self::offsets`] with only the sides `on` names (leaving, arriving) moving it: a
    /// side that is off adds nothing, as a 3D group's child whose own modifiers moved it
    /// in its group's space before it was placed.
    pub(crate) fn offsets_on(
        &self,
        track: &Track,
        elapsed_ms: f32,
        [from_on, to_on]: [bool; 2],
        of: impl Fn(&ItemId, &[Modifier]) -> Offsets,
    ) -> Offsets {
        if self.is_still() {
            return Offsets::IDENTITY;
        }
        let side = |on: bool, (item, motion): &(ItemId, Motion)| match on {
            true => of(item, motion),
            false => Offsets::IDENTITY,
        };
        let from = || side(from_on, &self.from);
        let to = || side(to_on, &self.to);
        match track {
            Track::Pair { timing, .. } => {
                let k = timing.progress(elapsed_ms).clamp(0.0, 1.0);
                if k <= 0.0 {
                    from()
                } else if k >= 1.0 {
                    to()
                } else {
                    from().blend(&to(), k)
                }
            }
            Track::Appear { .. } | Track::Through { .. } => to(),
            Track::Disappear { .. } => from(),
        }
    }
}

/// Whether a moved legacy transform is within the bounds that any source draws: every
/// value finite and within `ItemTransform::check_drawable`'s bounds. No edit checks
/// them; motion keeps within them.
fn legacy_drawable(t: jstream_render::LegacyTransform) -> bool {
    let finite = |v: f32| Finite32::new(v);
    let (Some(x), Some(y), Some(sx), Some(sy), Some(rotation_deg)) = (
        finite(t.position[0]),
        finite(t.position[1]),
        finite(t.scale[0]),
        finite(t.scale[1]),
        finite(t.rotation_deg),
    ) else {
        return false;
    };
    jstream_protocol::ItemTransform {
        position: jstream_protocol::Vec2 { x, y },
        scale: jstream_protocol::Vec2 { x: sx, y: sy },
        rotation_deg,
    }
    .check_drawable()
    .is_ok()
}

/// Whether a moved box is one `item.set_geometry` would take: every input within
/// [`MAX_DRAWN_PX`](jstream_protocol::MAX_DRAWN_PX), whatever its 3D, and
/// `check_drawable`'s own checks.
fn drawable(g: jstream_protocol::ItemGeometry) -> bool {
    let near = |v: f32| v.abs() <= jstream_protocol::MAX_DRAWN_PX;
    near(g.center.x.get())
        && near(g.center.y.get())
        && near(g.size.width.get())
        && near(g.size.height.get())
        && near(g.depth_px.get())
        && g.check_drawable().is_ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_anim::{Clock, Kind, Property};
    use jstream_protocol::{Easing, ItemGeometry};
    use jstream_render::LegacyTransform;
    use jstream_render::transition::Timing;

    fn drift(property: Property, rate_per_s: f64, clock: Clock) -> Modifier {
        Modifier {
            id: format!("{property:?}"),
            property,
            kind: Kind::Drift {
                rate_per_s,
                wrap: None,
            },
            clock,
            enabled: true,
            replace: false,
        }
    }

    /// [`super::offsets`] with nothing heard.
    fn offsets(
        motion: &[Modifier],
        at: MediaTime,
        shown: Option<MediaTime>,
        fires: Option<&Fires>,
    ) -> Offsets {
        super::offsets(motion, at, shown, fires, |_| None)
    }

    fn at(secs: f64) -> MediaTime {
        MediaTime::new((secs * 1e6) as i64, jstream_media::Timebase::MICROS)
    }

    fn geometry() -> ItemGeometry {
        ItemGeometry::try_new(
            Vec2::new(100.0, 50.0).expect("finite"),
            Size::try_new(40.0, 20.0).expect("size"),
        )
        .expect("geometry")
    }

    /// An opacity above 1, a gain on the item's light (#1101), stays one under motion:
    /// motion multiplies it and keeps it within 0 and `MAX_OPACITY`, never clamping it to 1.
    #[test]
    fn motion_keeps_an_opacity_gain() {
        let by = Offsets {
            opacity: 1.5,
            ..Offsets::IDENTITY
        };
        assert_eq!(opacity_of(&by, 2.0), 3.0);
        assert_eq!(opacity_of(&by, 3.0), MAX_OPACITY);
        let fade = Offsets {
            opacity: 0.5,
            ..Offsets::IDENTITY
        };
        assert_eq!(opacity_of(&fade, 2.0), 1.0);
        assert_eq!(opacity_of(&fade, -1.0), 0.0);
    }

    #[test]
    fn each_property_moves_its_part_of_the_box() {
        let motion = [
            drift(Property::X, 3.0, Clock::Engine),
            drift(Property::Y, -2.0, Clock::Engine),
            drift(Property::Scale, 0.5, Clock::Engine),
            drift(Property::Rotation, 10.0, Clock::Engine),
            drift(Property::Tilt, 1.0, Clock::Engine),
            drift(Property::Turn, -1.0, Clock::Engine),
            drift(Property::Depth, 4.0, Clock::Engine),
            drift(Property::Opacity, -0.25, Clock::Engine),
            drift(Property::CropLeft, 2.4, Clock::Engine),
            drift(Property::CropRight, -9.0, Clock::Engine),
        ];
        let by = offsets(&motion, at(2.0), None, None);
        let crop = Crop {
            left: 1,
            top: 2,
            right: 3,
            bottom: 4,
        };
        let (placement, crop, opacity) = apply(&by, Placement::Geometry(geometry()), crop, 0.8);
        let Placement::Geometry(moved) = placement else {
            panic!("a geometry stays one");
        };
        assert_eq!((moved.center.x.get(), moved.center.y.get()), (106.0, 46.0));
        assert_eq!(
            (moved.size.width.get(), moved.size.height.get()),
            (80.0, 40.0)
        );
        assert_eq!(
            (
                moved.rotation_deg.get(),
                moved.tilt_deg.get(),
                moved.turn_deg.get()
            ),
            (20.0, 2.0, -2.0)
        );
        assert_eq!(moved.depth_px.get(), 8.0);
        // 1 + 4.8 rounds to 6; 3 - 18 stops at 0.
        assert_eq!(
            crop,
            Crop {
                left: 6,
                top: 2,
                right: 0,
                bottom: 4
            }
        );
        assert!((opacity - 0.4).abs() < 1e-6, "{opacity}");
    }

    #[test]
    fn forward_motion_moves_along_where_the_item_is_turned() {
        let moved = |g: ItemGeometry, motion: &[Modifier]| {
            let by = offsets(motion, at(2.0), None, None);
            let (placement, _, _) = apply(&by, Placement::Geometry(g), Crop::NONE, 1.0);
            let Placement::Geometry(moved) = placement else {
                panic!("a geometry stays one");
            };
            moved
        };
        let close = |a: f32, b: f32| (a - b).abs() < 1e-3;
        // Facing into the scene, it goes away from the viewer.
        let ahead = moved(
            geometry(),
            &[drift(Property::Forward, 100.0, Clock::Engine)],
        );
        assert!(close(ahead.depth_px.get(), -200.0), "{ahead:?}");
        assert!(close(ahead.center.x.get(), 100.0) && close(ahead.center.y.get(), 50.0));
        // Turned a quarter, by its own geometry or by a turn modifier, it goes sideways
        // the same way the turn swings its front.
        let mut turned = geometry();
        turned.turn_deg = Finite32::new(90.0).expect("finite");
        let side = moved(turned, &[drift(Property::Forward, 100.0, Clock::Engine)]);
        assert!(close(side.depth_px.get(), 0.0), "{side:?}");
        assert!(
            close((side.center.x.get() - 100.0).abs(), 200.0),
            "{side:?}"
        );
        let front = crate::pilot::vehicle::Pose::of(&turned)
            .turn
            .rotate([0.0, 0.0, -1.0]);
        assert_eq!(
            (side.center.x.get() - 100.0).signum(),
            front[0].signum() as f32
        );
        let by_motion = moved(
            geometry(),
            &[
                drift(Property::Turn, 45.0, Clock::Engine),
                drift(Property::Forward, 100.0, Clock::Engine),
            ],
        );
        assert!(
            close(by_motion.center.x.get(), side.center.x.get()),
            "{by_motion:?}"
        );
        // A legacy transform has no heading.
        let legacy = Placement::Legacy(LegacyTransform::IDENTITY);
        let by = offsets(
            &[drift(Property::Forward, 100.0, Clock::Engine)],
            at(2.0),
            None,
            None,
        );
        assert_eq!(apply(&by, legacy, Crop::NONE, 1.0).0, legacy);
    }

    #[test]
    fn perspective_motion_moves_the_viewing_distance() {
        let mut g = geometry();
        g.perspective_px = Finite32::new(1200.0);
        let motion = [drift(Property::Perspective, -100.0, Clock::Engine)];
        let by = offsets(&motion, at(2.0), None, None);
        let (placement, _, _) = apply(&by, Placement::Geometry(g), Crop::NONE, 1.0);
        let Placement::Geometry(moved) = placement else {
            panic!("a geometry stays one");
        };
        assert_eq!(moved.perspective_px.map(Finite32::get), Some(1000.0));
        let (flat, _, _) = apply(&by, Placement::Geometry(geometry()), Crop::NONE, 1.0);
        let Placement::Geometry(flat) = flat else {
            panic!("a geometry stays one");
        };
        assert_eq!(flat.perspective_px, None, "an orthographic item stays so");
    }

    #[test]
    fn no_motion_changes_nothing_and_a_collapse_keeps_the_box() {
        let crop = Crop::NONE;
        let still = offsets(&[], at(5.0), None, None);
        let placement = Placement::Geometry(geometry());
        assert_eq!(apply(&still, placement, crop, 0.5), (placement, crop, 0.5));
        // Scale by 1 + (-1) is nothing: the box stays.
        let gone = offsets(
            &[drift(Property::Scale, -1.0, Clock::Engine)],
            at(1.0),
            None,
            None,
        );
        assert_eq!(apply(&gone, placement, crop, 1.0).0, placement);
    }

    #[test]
    fn a_legacy_transform_moves_from_its_corner() {
        let by = offsets(
            &[
                drift(Property::X, 1.0, Clock::Engine),
                drift(Property::Scale, 1.0, Clock::Engine),
                drift(Property::Tilt, 9.0, Clock::Engine),
            ],
            at(1.0),
            None,
            None,
        );
        let (placement, _, _) = apply(
            &by,
            Placement::Legacy(LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        );
        let Placement::Legacy(transform) = placement else {
            panic!("a legacy transform stays one");
        };
        assert_eq!(transform.position, [1.0, 0.0]);
        assert_eq!(transform.scale, [2.0, 2.0]);
        assert_eq!(transform.rotation_deg, 0.0);
    }

    /// #1125 review B1: a mirrored legacy item (a negative scale) under motion that
    /// doesn't touch scale keeps its mirror, and a scale modifier scales its size.
    #[test]
    fn a_mirrored_legacy_item_keeps_its_flip() {
        let mirrored = LegacyTransform {
            scale: [-1.0, 1.0],
            ..LegacyTransform::IDENTITY
        };
        let moved = |motion: &[Modifier]| {
            let (placement, _, _) = apply(
                &offsets(motion, at(1.0), None, None),
                Placement::Legacy(mirrored),
                Crop::NONE,
                1.0,
            );
            let Placement::Legacy(transform) = placement else {
                panic!("a legacy transform stays one");
            };
            transform.scale
        };
        assert_eq!(
            moved(&[drift(Property::X, 1.0, Clock::Engine)]),
            [-1.0, 1.0]
        );
        assert_eq!(
            moved(&[drift(Property::Scale, 1.0, Clock::Engine)]),
            [-2.0, 2.0]
        );
    }

    /// Width and height stretch one side alone, after scale, and a mirrored
    /// legacy item keeps its flip.
    #[test]
    fn width_and_height_stretch_one_side() {
        let mirrored = LegacyTransform {
            scale: [-1.0, 1.0],
            ..LegacyTransform::IDENTITY
        };
        let (placement, _, _) = apply(
            &offsets(
                &[
                    drift(Property::Scale, 1.0, Clock::Engine),
                    drift(Property::Width, 0.5, Clock::Engine),
                    drift(Property::Height, -0.25, Clock::Engine),
                ],
                at(1.0),
                None,
                None,
            ),
            Placement::Legacy(mirrored),
            Crop::NONE,
            1.0,
        );
        let Placement::Legacy(transform) = placement else {
            panic!("a legacy transform stays one");
        };
        assert_eq!(transform.scale, [-3.0, 1.5]);
    }

    /// #1125 review N5: stacked scale modifiers that would make a box too large to draw
    /// leave it as it is.
    #[test]
    fn a_box_scaled_past_drawable_stays_as_it_is() {
        let geometry = geometry();
        let huge: Vec<_> = (0..8)
            .map(|n| Modifier {
                id: format!("s{n}"),
                ..drift(Property::Scale, 100_000.0, Clock::Engine)
            })
            .collect();
        let by = offsets(&huge, at(1.0), None, None);
        assert!(by.scale > 1e30, "{}", by.scale);
        let (placement, _, _) = apply(&by, Placement::Geometry(geometry), Crop::NONE, 1.0);
        assert_eq!(placement, Placement::Geometry(geometry));
    }

    #[test]
    fn the_shown_clock_counts_from_when_the_item_was_first_drawn() {
        let motion = [drift(Property::X, 10.0, Clock::Shown)];
        // Never shown: at its start.
        assert_eq!(offsets(&motion, at(30.0), None, None).x, 0.0);
        assert_eq!(offsets(&motion, at(30.0), Some(at(28.5)), None).x, 15.0);

        let mut since = ShownSince::default();
        let a = ItemId::new("a");
        let b = ItemId::new("b");
        let both: BTreeSet<_> = [a.clone(), b.clone()].into();
        let shown = since.update(&both, at(1.0));
        assert_eq!(shown.get(&a), Some(&at(1.0)));
        // Still drawn: keeps its time; a newcomer starts now.
        let shown = since.update(&both, at(4.0));
        assert_eq!(shown.get(&b), Some(&at(1.0)));
        // Gone, then back: starts again.
        since.update(&[a.clone()].into(), at(5.0));
        let shown = since.update(&both, at(6.0));
        assert_eq!(
            (shown.get(&a), shown.get(&b)),
            (Some(&at(1.0)), Some(&at(6.0)))
        );
    }

    #[test]
    fn a_pair_blends_both_sides_by_its_eased_progress() {
        let timing = Timing {
            delay_ms: 0.0,
            duration_ms: 1000.0,
            easing: Easing::Linear,
        };
        let end = Endpoint {
            geometry: geometry(),
            crop: Crop::NONE,
            opacity: 1.0,
            blend: jstream_protocol::BlendMode::Normal,
        };
        let pair = Track::Pair {
            from: end,
            to: end,
            timing,
            source: None,
            via: jstream_render::transition::Stops::NONE,
        };
        let motion = TrackMotion {
            from: (
                ItemId::new("i"),
                Arc::from([drift(Property::X, 10.0, Clock::Engine)]),
            ),
            to: (
                ItemId::new("i"),
                Arc::from([drift(Property::X, 30.0, Clock::Engine)]),
            ),
        };
        let of = |_: &ItemId, m: &[Modifier]| offsets(m, at(1.0), None, None);
        let x = |elapsed| motion.offsets(&pair, elapsed, of).x;
        assert_eq!(x(0.0), 10.0);
        assert_eq!(x(500.0), 20.0);
        assert_eq!(x(1000.0), 30.0);
        let appear = Track::Appear {
            to: end,
            effect: jstream_render::transition::Effect::Fade,
            timing,
        };
        assert_eq!(motion.offsets(&appear, 0.0, of).x, 30.0);
        assert!(TrackMotion::same(ItemId::new("i"), Arc::from([])).is_still());
    }

    /// #1130: stacked scales past `ItemTransform::check_drawable`'s bounds leave a
    /// legacy transform where it is, as they leave a box.
    #[test]
    fn a_legacy_transform_scaled_past_drawable_stays_as_it_is() {
        let huge: Vec<Modifier> = (0..8)
            .map(|n| Modifier {
                id: format!("s{n}"),
                ..drift(Property::Scale, 1000.0, Clock::Engine)
            })
            .collect();
        let by = offsets(&huge, at(1.0), None, None);
        let legacy = Placement::Legacy(LegacyTransform {
            position: [10.0, 20.0],
            scale: [-2.0, 3.0],
            rotation_deg: 0.0,
        });
        assert_eq!(apply(&by, legacy, Crop::NONE, 1.0).0, legacy);
    }

    #[test]
    fn a_modifier_counts_from_its_latest_fire_and_an_old_one_is_forgotten() {
        let item = ItemId::new("i");
        let mut fired = Fired::default();
        fired.fire(&item, Some("jolt"), at(1.0));
        let of = |fired: &Fired, id: &str| fired.of(&item).and_then(|f| f.at(id));
        assert_eq!(of(&fired, "jolt"), Some(at(1.0)));
        assert_eq!(of(&fired, "drift"), None, "only the one named");
        // Firing all of them restarts each, and a later fire of one restarts it alone.
        fired.fire(&item, None, at(2.0));
        fired.fire(&item, Some("drift"), at(3.0));
        assert_eq!(of(&fired, "jolt"), Some(at(2.0)));
        assert_eq!(of(&fired, "drift"), Some(at(3.0)));
        // An hour on, nothing it fired can still move, so it is forgotten.
        fired.fire(&ItemId::new("other"), None, at(3.0 + FIRE_KEPT_S + 1.0));
        assert_eq!(fired.of(&item), None);
        // Drawn: a drift fired at 3 s is 50 px along half a second later.
        let drift = [drift(Property::X, 100.0, Clock::Triggered)];
        let mut fired = Fired::default();
        assert_eq!(offsets(&drift, at(3.5), None, fired.of(&item)).x, 0.0);
        fired.fire(&item, None, at(3.0));
        assert_eq!(offsets(&drift, at(3.5), None, fired.of(&item)).x, 50.0);
    }
}
