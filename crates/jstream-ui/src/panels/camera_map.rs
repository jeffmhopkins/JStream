//! Mapping a control onto a scene's 3D camera: the Scene Properties dialog's position,
//! target, field of view, roll, focus and blur fields, and its autofocus switch, as targets of the Map control dialog and of
//! mapping mode. A mapping is a camera motion modifier that reads the source and adds
//! its offset to the number (or, as an override, is the number), one per source.
//!
//! [`CameraMapper`] is made once per dialog. It gives each field its [`MapMark`], and
//! takes the right-click (which opens the Map control dialog, where the number's
//! mappings are listed) and the mapping-mode drag that name one of its fields. A
//! mapping is sent at once, as the dialog's filter edits are, not held in its draft.

use crate::app::SessionContext;
use crate::panels::camera_moves::property_name;
use crate::panels::learn::ControlMenuAt;
use crate::panels::map_control::{
    MapControlDialog, MapControlRequest, ends, picked, same_source, with_ends,
};
use crate::panels::map_target::{
    MapMark, MapTarget, camera_first_ends, camera_property_of, camera_unit, offset_after,
};
use crate::panels::mapping_mode::MappingMode;
use crate::store::Studio;
use jstream_control::protocol::{CameraProperty, MappingMode as Blend, SceneId};
use leptos::prelude::*;

/// The mapping targets of one scene's camera fields.
#[derive(Clone, Copy)]
pub struct CameraMapper {
    scene: StoredValue<SceneId>,
    studio: Studio,
    mode: Option<MappingMode>,
    /// What the camera's number is now, where an override of it starts.
    stored: Callback<CameraProperty, Option<f64>>,
    /// The offset a drag under way has reached, on one number.
    preview: RwSignal<Option<(CameraProperty, (f32, f32))>>,
}

impl CameraMapper {
    /// The mapper for `scene`'s camera, whose numbers now `stored` reads. Call it in the
    /// component that draws the fields: it lives as long as that component.
    pub fn new(
        scene: SceneId,
        stored: impl Fn(CameraProperty) -> Option<f64> + Send + Sync + 'static,
    ) -> Self {
        let studio = expect_context::<Studio>();
        let session = expect_context::<SessionContext>();
        let mode = use_context::<MappingMode>();
        let mapper = CameraMapper {
            scene: StoredValue::new(scene.clone()),
            studio,
            mode,
            stored: Callback::new(stored),
            preview: RwSignal::new(None),
        };
        let dialog = use_context::<MapControlDialog>();
        // A right-click on one of the fields opens its Map control dialog.
        if let Some(at) = use_context::<ControlMenuAt>() {
            let scene = scene.clone();
            Effect::new(move |_| {
                if let Some((id, _, _)) = at.0.get()
                    && let Some(property) = camera_property_of(&id, &scene)
                {
                    at.0.set(None);
                    mapper.open_dialog(dialog, property);
                }
            });
        }
        // A mapping-mode drag on one of the fields: shown as it goes, written once.
        if let Some(mode) = mode {
            Effect::new(move |_| {
                let drag = mode.drag.get();
                let Some((drag, property)) =
                    drag.and_then(|d| camera_property_of(&d.setting, &scene).map(|p| (d, p)))
                else {
                    mapper.preview.set(None);
                    return;
                };
                let (Some(armed), Some(unit)) = (mode.armed.get_untracked(), camera_unit(property))
                else {
                    return;
                };
                let target = mapper.target(property);
                let existing = studio.collection.with_untracked(|c| {
                    c.as_ref()
                        .and_then(|c| target.mapping_from(c, &armed.reader))
                });
                let before = existing.as_ref().and_then(|m| ends(&m.input));
                let offset = if drag.centred {
                    let span = unit.span();
                    crate::panels::mapping_mode::centred_after(
                        before,
                        0.0,
                        span,
                        (-span, span),
                        drag.amount,
                    )
                } else {
                    offset_after(before, unit, drag.amount)
                };
                if !drag.done {
                    mapper.preview.set(Some((property, offset)));
                    return;
                }
                mode.drag.set(None);
                mapper.preview.set(None);
                // A drag that ends where it began on an unmapped number maps nothing.
                if existing.is_none() && offset.0 == offset.1 {
                    return;
                }
                let input = with_ends(
                    picked(
                        armed.reader,
                        existing.as_ref().map(|m| &m.input),
                        (0.0, 0.0),
                    ),
                    offset.0,
                    offset.1,
                );
                // A mapping the source has already keeps its mode; a new one is an offset.
                let blend = existing.as_ref().map_or(Blend::Add, |m| m.mode);
                let amount = existing.and_then(|m| m.amount);
                let edits = studio.collection.with_untracked(|c| {
                    c.as_ref()
                        .map(|c| target.set(c, input, amount, blend, None))
                        .unwrap_or_default()
                });
                if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
                    studio.apply(&s, edits);
                }
            });
        }
        mapper
    }

    /// The target that is `property` of this camera.
    pub fn target(&self, property: CameraProperty) -> MapTarget {
        MapTarget::Camera {
            scene: self.scene.get_value(),
            property,
        }
    }

    /// Opens the Map control dialog on `property`.
    fn open_dialog(self, dialog: Option<MapControlDialog>, property: CameraProperty) {
        let (Some(dialog), Some(unit)) = (dialog, camera_unit(property)) else {
            return;
        };
        let span = unit.span();
        dialog.0.set(Some(MapControlRequest {
            target: self.target(property),
            range: camera_first_ends(property),
            limits: (-span, span),
            label: format!("Camera {}", property_name(property).to_lowercase()),
            current: None,
            stored: self.stored.run(property),
            also: Vec::new(),
        }));
    }

    /// The mark for the field that shows `property`. Its tag is the offset of the drag
    /// under way; in mapping mode, the armed source's offset; otherwise the one
    /// mapping's offset, or how many there are.
    pub fn mark(&self, property: CameraProperty) -> MapMark {
        let mapper = *self;
        let target = self.target(property);
        let id = target.id();
        let amount = Signal::derive(move || {
            let unit = camera_unit(property)?;
            let offset = |ends: (f32, f32)| unit.reach(ends);
            if let Some((p, reach)) = mapper.preview.get()
                && p == property
            {
                return Some(offset(reach));
            }
            let mappings = mapper
                .studio
                .collection
                .with(|c| c.as_ref().map(|c| target.mappings(c)).unwrap_or_default());
            if let Some(armed) = mapper.mode.and_then(|m| m.armed.get()) {
                return mappings
                    .iter()
                    .find(|m| same_source(&m.input, &armed.reader))
                    .and_then(|m| ends(&m.input))
                    .map(offset);
            }
            match &mappings[..] {
                [] => None,
                [one] => ends(&one.input).map(offset),
                many => Some(format!("{} maps", many.len())),
            }
        });
        MapMark { id, amount }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_names_a_number_of_its_own_scene_only() {
        let scene = SceneId::new("main");
        let target = MapTarget::Camera {
            scene: scene.clone(),
            property: CameraProperty::Fov,
        };
        assert_eq!(target.id(), "camera:main:fov");
        assert_eq!(
            camera_property_of(&target.id(), &scene),
            Some(CameraProperty::Fov)
        );
        assert_eq!(
            camera_property_of("camera:main:position_x", &scene),
            Some(CameraProperty::PositionX)
        );
        assert_eq!(
            camera_property_of(&target.id(), &SceneId::new("intro")),
            None
        );
        assert_eq!(
            camera_property_of("camera:main:autofocus", &scene),
            Some(CameraProperty::Autofocus)
        );
        assert_eq!(camera_property_of("item:main:x", &scene), None);
    }
}
