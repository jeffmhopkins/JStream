//! Mapping a control onto an item's placement: the Inspector's
//! position, size, scale, rotation, crop and opacity fields, and in a 3D scene its tilt,
//! turn, depth and perspective, as targets of the Map control dialog and of mapping mode.
//! A mapping is a motion modifier on the item that reads the source and adds its offset
//! to the property (or, as an override, is the property), one per source, so several
//! sources can move one property and one source many.
//!
//! [`ItemMapper`] is made once per item shown. It gives each field its [`MapMark`],
//! takes the right-click and the mapping-mode drag that name one of its fields, and
//! draws the field's menu.

use crate::app::SessionContext;
use crate::live_sources::reader_name;
use crate::panels::learn::ControlMenuAt;
use crate::panels::map_control::{
    MapControlDialog, MapControlRequest, ends, picked, same_source, with_ends,
};
use crate::panels::map_target::{ItemUnit, MapMark, MapTarget, offset_after};
use crate::panels::mapping_mode::MappingMode;
use crate::panels::motion::property_name;
use crate::store::Studio;
use jstream_control::protocol::{ItemId, MotionProperty, SceneId};
use leptos::prelude::*;

/// The property a field's mark names, when the mark is one of `item`'s.
pub fn property_of(id: &str, item: &ItemId) -> Option<MotionProperty> {
    let name = id
        .strip_prefix("item:")?
        .strip_prefix(item.as_str())?
        .strip_prefix(':')?;
    let property: MotionProperty = serde_json::from_str(&format!("\"{name}\"")).ok()?;
    ItemUnit::of(property).map(|_| property)
}

/// The mapping targets of one item's fields.
#[derive(Clone, Copy)]
pub struct ItemMapper {
    ids: StoredValue<(SceneId, ItemId)>,
    studio: Studio,
    mode: Option<MappingMode>,
    /// The offset a drag under way has reached, on one property.
    preview: RwSignal<Option<(MotionProperty, (f32, f32))>>,
    /// The open menu: its property and where the pointer was.
    menu: RwSignal<Option<(MotionProperty, f64, f64)>>,
}

impl ItemMapper {
    /// The mapper for `item` as `scene` shows it. Call it in the component that draws
    /// the item's fields: it lives as long as that component.
    pub fn new(scene: SceneId, item: ItemId) -> Self {
        let studio = expect_context::<Studio>();
        let session = expect_context::<SessionContext>();
        let mode = use_context::<MappingMode>();
        let mapper = ItemMapper {
            ids: StoredValue::new((scene, item.clone())),
            studio,
            mode,
            preview: RwSignal::new(None),
            menu: RwSignal::new(None),
        };
        // A right-click on one of the fields opens its menu where the pointer was.
        if let Some(at) = use_context::<ControlMenuAt>() {
            let item = item.clone();
            Effect::new(move |_| {
                if let Some((id, x, y)) = at.0.get()
                    && let Some(property) = property_of(&id, &item)
                {
                    at.0.set(None);
                    mapper.menu.set(Some((property, x, y)));
                }
            });
        }
        // "+ Mapping" picked one of the fields: its dialog opens.
        if let Some(pick) = use_context::<crate::panels::mapping_mode::MapPick>() {
            let item = item.clone();
            let dialog = use_context::<MapControlDialog>();
            Effect::new(move |_| {
                let property = pick
                    .picked
                    .with(|p| p.as_deref().and_then(|id| property_of(id, &item)));
                if let Some(property) = property {
                    pick.picked.set(None);
                    mapper.open_dialog(dialog, property);
                }
            });
        }
        // A mapping-mode drag on one of the fields: shown as it goes, written once.
        if let Some(mode) = mode {
            Effect::new(move |_| {
                let drag = mode.drag.get();
                let Some((drag, property)) =
                    drag.and_then(|d| property_of(&d.setting, &item).map(|p| (d, p)))
                else {
                    mapper.preview.set(None);
                    return;
                };
                let (Some(armed), Some(unit)) =
                    (mode.armed.get_untracked(), ItemUnit::of(property))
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
                // A drag that ends where it began on an unmapped property maps nothing.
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
                let blend = existing
                    .as_ref()
                    .map_or(jstream_control::protocol::MappingMode::Add, |m| m.mode);
                let amount = existing.and_then(|m| m.amount);
                // The other selected items take the same mapping.
                let also = mapper.also(property);
                let edits = studio.collection.with_untracked(|c| {
                    c.as_ref()
                        .map(|c| {
                            let mut edits = target.set(c, input.clone(), amount, blend, None);
                            edits.extend(crate::panels::map_control::set_also(
                                c, &also, &input, blend,
                            ));
                            edits
                        })
                        .unwrap_or_default()
                });
                if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
                    studio.apply(&s, edits);
                }
            });
        }
        mapper
    }

    /// Opens the Map control dialog on `property`.
    fn open_dialog(self, dialog: Option<MapControlDialog>, property: MotionProperty) {
        let (Some(dialog), Some(unit)) = (dialog, ItemUnit::of(property)) else {
            return;
        };
        // What the item stores, where an override of it starts. Not `current`: a key or
        // a channel made here offsets the item, from nothing.
        let (scene, item) = self.ids.get_value();
        let stored = self.studio.collection.with_untracked(|c| {
            c.as_ref()?
                .item_in(Some(&scene), &item)
                .and_then(|(_, i)| crate::panels::map_target::stored(i, property))
        });
        dialog.0.set(Some(MapControlRequest {
            target: self.target(property),
            range: unit.first_ends(property),
            limits: (-unit.span(), unit.span()),
            label: property_name(property).to_owned(),
            current: None,
            stored,
            also: self.also(property),
        }));
    }

    /// The same property of the other selected items, when this item is one of them:
    /// a mapping made on it is made on each of those too.
    pub fn also(&self, property: MotionProperty) -> Vec<MapTarget> {
        let (scene, item) = self.ids.get_value();
        self.studio.selection.with_untracked(|s| {
            if s.scene.as_ref() != Some(&scene) || !s.contains(&item) {
                return Vec::new();
            }
            s.items()
                .filter(|other| **other != item)
                .map(|other| MapTarget::Item {
                    scene: scene.clone(),
                    item: other.clone(),
                    property,
                })
                .collect()
        })
    }

    /// The target that is `property` of this item.
    pub fn target(&self, property: MotionProperty) -> MapTarget {
        let (scene, item) = self.ids.get_value();
        MapTarget::Item {
            scene,
            item,
            property,
        }
    }

    /// The mark for the field that shows `property`. Its tag is the offset of the drag
    /// under way; in mapping mode, the armed source's offset; otherwise the one
    /// mapping's offset, or how many there are.
    pub fn mark(&self, property: MotionProperty) -> MapMark {
        let mapper = *self;
        let target = self.target(property);
        let id = target.id();
        let amount = Signal::derive(move || {
            let unit = ItemUnit::of(property)?;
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

    /// The menu of the field that was right-clicked: Map control…, then each mapping on
    /// the property with its offset, to remove. Draw it once, beside the fields.
    pub fn menu(self) -> impl IntoView {
        let session = expect_context::<SessionContext>();
        let dialog = use_context::<MapControlDialog>();
        let studio = self.studio;
        move || {
            let (property, x, y) = self.menu.get()?;
            ItemUnit::of(property)?;
            let target = self.target(property);
            let close = move || self.menu.set(None);
            let name = property_name(property);
            let open_dialog = move |_| {
                close();
                self.open_dialog(dialog, property);
            };
            let mappings = studio.collection.with(|c| {
                c.as_ref()
                    .map(|c| (target.mappings(c), c))
                    .map(|(all, c)| {
                        all.into_iter()
                            .map(|m| {
                                let source = reader_name(Some(c), &m.input);
                                let offset = target
                                    .amount_label(&m.input, (0.0, 0.0))
                                    .unwrap_or_default();
                                let offset = if m.overrides() {
                                    format!("override {offset}")
                                } else {
                                    offset
                                };
                                (m.key, source, offset, m.enabled)
                            })
                            .collect::<Vec<_>>()
                    })
                    .unwrap_or_default()
            });
            let rows = mappings
                .into_iter()
                .map(|(key, source, offset, enabled)| {
                    let target = target.clone();
                    let bypass = {
                        let (target, key) = (target.clone(), key.clone());
                        move |_| {
                            close();
                            let edits = studio.collection.with_untracked(|c| {
                                c.as_ref()
                                    .map(|c| target.set_enabled(c, &key, !enabled))
                                    .unwrap_or_default()
                            });
                            if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
                                studio.apply(&s, edits);
                            }
                        }
                    };
                    let remove = move |_| {
                        close();
                        let edits = studio.collection.with_untracked(|c| {
                            c.as_ref()
                                .map(|c| target.clear(c, &key))
                                .unwrap_or_default()
                        });
                        if let (false, Some(s)) = (edits.is_empty(), session.0.get_value()) {
                            studio.apply(&s, edits);
                        }
                    };
                    view! {
                        <div class="menu-sep"></div>
                        <div class="ctx-head">{source} " · " {offset}</div>
                        <button type="button" class="menuitem" role="menuitemcheckbox" aria-checked=(!enabled).to_string() on:click=bypass>
                            <span class="ctx-check">{(!enabled).then_some("✓")}</span>
                            <span class="ctx-label">"Bypass"</span>
                        </button>
                        <button type="button" class="menuitem danger" role="menuitem" on:click=remove>
                            <span class="ctx-check"></span>
                            <span class="ctx-label">"Remove"</span>
                        </button>
                    }
                })
                .collect_view();
            let (w, h) = window_size();
            let left = (x - 20.0).min(w - 296.0).max(4.0);
            let top = if y + 200.0 > h {
                (y - 200.0).max(4.0)
            } else {
                y + 4.0
            };
            Some(view! {
                <div class="ctx-catcher" on:pointerdown=move |_| close()
                    on:contextmenu=move |e: leptos::ev::MouseEvent| { e.prevent_default(); close(); }></div>
                <div class="context-menu control-menu" role="menu" aria-label="Control"
                    style:left=format!("{left}px") style:top=format!("{top}px")
                    on:keydown=move |e: leptos::ev::KeyboardEvent| {
                        if e.key() == "Escape" {
                            e.prevent_default();
                            e.stop_propagation();
                            close();
                        }
                    }>
                    <div class="ctx-head">{name}</div>
                    <button type="button" class="menuitem" role="menuitem" on:click=open_dialog>
                        <span class="ctx-check"></span>
                        <span class="ctx-label">"Map control…"</span>
                    </button>
                    {rows}
                </div>
            })
        }
    }
}

/// The window's inner size in the page's CSS pixels, at its UI scale.
fn window_size() -> (f64, f64) {
    match crate::ui_scale::window_size() {
        (0.0, _) | (_, 0.0) => (1600.0, 1000.0),
        size => size,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mark_names_a_property_of_its_own_item_only() {
        let item = ItemId::new("itm_1");
        let target = MapTarget::Item {
            scene: SceneId::new("scn_1"),
            item: item.clone(),
            property: MotionProperty::Opacity,
        };
        assert_eq!(
            property_of(&target.id(), &item),
            Some(MotionProperty::Opacity)
        );
        assert_eq!(property_of(&target.id(), &ItemId::new("itm_2")), None);
        assert_eq!(property_of("item:itm_1:effect", &item), None);
        assert_eq!(property_of("learn_0123", &item), None);
        // An ID that only starts with this item's is another item's.
        assert_eq!(property_of("item:itm_10:x", &item), None);
    }
}
