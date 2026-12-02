//! A 3D model's textures as layers (ADR-0300): each named material's base-colour
//! texture, and its emissive and normal maps (ADR-0309), listed under the model's row
//! in the Sources panel, opens as a scene that shows it, where filters, layers,
//! animation and shaders change it, and the model's texture slot shows that scene on
//! the material in its place.

use crate::store::Collection;
use jstream_control::protocol::{
    Edit, FitMode, ItemGeometry, ItemId, Reference, SceneId, Settings, SourceId, SourceKind,
    TextureMap,
};
use serde_json::{Value, json};

/// How many texture slots a model source has (ADR-0250).
pub const SLOTS: usize = 16;

/// The ids of texture slot `n` (from 1): the source in it, the name it is on and the
/// map it takes the place of (ADR-0309).
fn slot_ids(n: usize) -> (String, String, String) {
    match n {
        1 => (
            "texture".into(),
            "texture_material".into(),
            "texture_map".into(),
        ),
        n => (
            format!("texture_{n}"),
            format!("texture_material_{n}"),
            format!("texture_map_{n}"),
        ),
    }
}

/// The map a slot's `map` setting names: the base colour's when it has none, as a slot
/// saved before 0.224 does.
fn slot_map(settings: &Settings, id: &str) -> Option<TextureMap> {
    match settings.get(id) {
        None | Some(Value::Null) => Some(TextureMap::BaseColor),
        Some(value) => value.as_str().and_then(TextureMap::parse),
    }
}

/// The words a texture row and its scene name `map` by: none for the base colour's.
pub fn map_words(map: TextureMap) -> Option<&'static str> {
    match map {
        TextureMap::BaseColor => None,
        TextureMap::Emissive => Some("emissive"),
        TextureMap::Normal => Some("normal map"),
    }
}

/// The source a slot setting holds, if any.
fn slot_source(settings: &Settings, id: &str) -> Option<SourceId> {
    match Reference::from_value(settings.get(id)?)? {
        Reference::Source { source_id } => Some(source_id),
        _ => None,
    }
}

/// The scene that layers `material`'s texture of `map` of model `model`: the scene a
/// scene source shows in the first texture slot that is on that material and takes the
/// place of that map. `None` when no slot is, or the slot holds another kind of source.
pub fn layer_scene(
    collection: &Collection,
    model: &SourceId,
    material: &str,
    map: TextureMap,
) -> Option<SceneId> {
    let settings = &collection.source(model)?.settings;
    (1..=SLOTS).find_map(|n| {
        let (texture, on, of) = slot_ids(n);
        if settings.get(&on).and_then(Value::as_str) != Some(material)
            || slot_map(settings, &of) != Some(map)
        {
            return None;
        }
        let source = collection.source(&slot_source(settings, &texture)?)?;
        match &source.kind {
            SourceKind::Scene { scene_id } => Some(scene_id.clone()),
            _ => None,
        }
    })
}

/// The first of model `model`'s texture slots that holds no source, from 1.
pub fn free_slot(collection: &Collection, model: &SourceId) -> Option<usize> {
    let settings = &collection.source(model)?.settings;
    (1..=SLOTS).find(|&n| slot_source(settings, &slot_ids(n).0).is_none())
}

/// The new ids a texture's layer scene takes.
#[derive(Clone, Debug)]
pub struct LayerIds {
    /// The scene the texture is layered in.
    pub scene: SceneId,
    /// The `model_texture` source that shows the file's own texture.
    pub texture: SourceId,
    /// Its item in the scene, covering the canvas.
    pub item: ItemId,
    /// The scene source the model's slot shows.
    pub nest: SourceId,
}

/// The batch that makes `material`'s texture of `map` of model `model` a layer
/// (ADR-0300, ADR-0309): a new scene named for the model, the material and the map, a
/// `model_texture` source of the model's file, that material and that map placed over
/// its whole canvas, a source showing the scene, and that source put in the model's
/// first free texture slot, on the material, in place of that map. `None` when the
/// model has no file or no free slot.
pub fn layer_edits(
    collection: &Collection,
    model: &SourceId,
    (material, map): (&str, TextureMap),
    ids: LayerIds,
) -> Option<Vec<Edit>> {
    let source = collection.source(model)?;
    let file = source
        .settings
        .get("file")
        .filter(|f| !f.is_null())?
        .clone();
    let slot = free_slot(collection, model)?;
    let name = match map_words(map) {
        None => format!("{} · {material}", source.name),
        Some(words) => format!("{} · {material} {words}", source.name),
    };
    let mut settings = Settings::new();
    settings.insert("file", file);
    settings.insert("material", json!(material));
    settings.insert("map", json!(map.as_str()));
    let canvas = collection.canvas;
    // Stretched over the whole canvas, as the slot stretches the scene over the
    // material's texture coordinates, so each texel lands where the file has it.
    let geometry = ItemGeometry::covering_canvas(canvas.width, canvas.height)
        .ok()
        .map(|mut g| {
            g.fit_mode = FitMode::Stretch;
            g
        });
    let (texture, on, of) = slot_ids(slot);
    let mut patch = Settings::new();
    patch.insert(
        texture,
        json!({"type": "source", "source_id": ids.nest.as_str()}),
    );
    patch.insert(on, json!(material));
    patch.insert(of, json!(map.as_str()));
    Some(vec![
        Edit::SceneCreate {
            scene_id: ids.scene.clone(),
            name: name.clone(),
            role: None,
        },
        Edit::SourceCreate {
            source_id: ids.texture.clone(),
            name: format!("{name} texture"),
            kind: SourceKind::Builtin {
                kind: "model_texture".into(),
            },
            settings,
            duplicated_from: None,
        },
        Edit::ItemAdd {
            scene_id: ids.scene.clone(),
            item_id: ids.item,
            source_id: ids.texture,
            transform: None,
            geometry,
            opacity: None,
            blend: None,
        },
        Edit::SourceCreate {
            source_id: ids.nest.clone(),
            name,
            kind: SourceKind::Scene {
                scene_id: ids.scene,
            },
            settings: Settings::new(),
            duplicated_from: None,
        },
        Edit::SourceSetSettings {
            source_id: model.clone(),
            patch,
        },
    ])
}

#[cfg(test)]
mod tests {
    use super::{LayerIds, free_slot, layer_edits, layer_scene};
    use crate::store::Collection;
    use jstream_control::protocol::{
        Batch, Call, CallResult, Edit, Hello, PROTOCOL_VERSION, Query, Settings, SourceId,
        SourceKind, TextureMap,
    };
    use jstream_control::{Control, MockEngine};
    use serde_json::json;
    use std::pin::pin;
    use std::task::{Context, Poll, Waker};

    /// Polls a future that is ready at once, as the mock's are.
    fn now<F: Future>(future: F) -> F::Output {
        match pin!(future).poll(&mut Context::from_waker(Waker::noop())) {
            Poll::Ready(value) => value,
            Poll::Pending => panic!("the mock's futures are ready at once"),
        }
    }

    /// The collection after `edits`, applied to a mock engine one batch at a time.
    fn after(control: &impl Control, edits: Vec<Edit>) -> Collection {
        now(control.call(Call::Batch(Batch {
            edits,
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        })))
        .expect("batch");
        let state = now(control.call(Call::Query {
            query: Query::StateGet,
        }))
        .expect("state.get");
        let CallResult::Query { result } = state.result else {
            panic!("not a query result");
        };
        Collection::from_result(result).expect("a state.get result")
    }

    fn ids(n: u32) -> LayerIds {
        LayerIds {
            scene: format!("layer{n}").as_str().into(),
            texture: format!("tex{n}").as_str().into(),
            item: format!("item{n}").as_str().into(),
            nest: format!("nest{n}").as_str().into(),
        }
    }

    /// ADR-0300 decision 3: the first click makes the texture's scene and puts it in the
    /// first free slot, on the material; then the slot leads back to that scene, and the
    /// next texture takes the next slot.
    #[test]
    fn a_texture_is_layered_in_a_scene_its_models_slot_shows() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let mut settings = Settings::new();
        settings.insert(
            "file",
            json!({"type": "asset", "root": "collection", "path": "ship.glb"}),
        );
        let ship = SourceId::new("ship");
        let c = after(
            &control,
            vec![Edit::SourceCreate {
                source_id: ship.clone(),
                name: "Ship".into(),
                kind: SourceKind::Builtin {
                    kind: "model".into(),
                },
                settings,
                duplicated_from: None,
            }],
        );
        assert_eq!(layer_scene(&c, &ship, "hull", TextureMap::BaseColor), None);
        assert_eq!(free_slot(&c, &ship), Some(1));

        let edits = layer_edits(&c, &ship, ("hull", TextureMap::BaseColor), ids(1)).expect("edits");
        let c = after(&control, edits);
        assert_eq!(
            layer_scene(&c, &ship, "hull", TextureMap::BaseColor),
            Some("layer1".into())
        );
        assert_eq!(layer_scene(&c, &ship, "glass", TextureMap::BaseColor), None);
        assert_eq!(free_slot(&c, &ship), Some(2));
        let texture = c.source(&"tex1".into()).expect("texture source");
        assert_eq!(texture.settings.get("material"), Some(&json!("hull")));
        assert_eq!(
            texture.settings.get("file"),
            c.source(&ship).and_then(|s| s.settings.get("file"))
        );
        let scene = c.scene(&"layer1".into()).expect("scene");
        assert_eq!(scene.name, "Ship · hull");
        assert_eq!(scene.items.len(), 1);

        let edits =
            layer_edits(&c, &ship, ("glass", TextureMap::BaseColor), ids(2)).expect("edits");
        let c = after(&control, edits);
        assert_eq!(
            layer_scene(&c, &ship, "glass", TextureMap::BaseColor),
            Some("layer2".into())
        );
        let model = c.source(&ship).expect("model");
        assert_eq!(
            model.settings.get("texture_material_2"),
            Some(&json!("glass"))
        );

        // ADR-0309: the same material's emissive map is a layer of its own, in the next
        // slot, which the base colour's scene isn't.
        let edits = layer_edits(&c, &ship, ("hull", TextureMap::Emissive), ids(3)).expect("edits");
        let c = after(&control, edits);
        assert_eq!(
            layer_scene(&c, &ship, "hull", TextureMap::Emissive),
            Some("layer3".into())
        );
        assert_eq!(
            layer_scene(&c, &ship, "hull", TextureMap::BaseColor),
            Some("layer1".into())
        );
        assert_eq!(layer_scene(&c, &ship, "hull", TextureMap::Normal), None);
        let model = c.source(&ship).expect("model");
        assert_eq!(
            model.settings.get("texture_map_3"),
            Some(&json!("emissive"))
        );
        let texture = c.source(&"tex3".into()).expect("texture source");
        assert_eq!(texture.settings.get("map"), Some(&json!("emissive")));
        assert_eq!(
            c.scene(&"layer3".into()).expect("scene").name,
            "Ship · hull emissive"
        );
    }

    /// A model with no file has no texture to layer.
    #[test]
    fn a_model_without_a_file_makes_no_layer() {
        let control = MockEngine::new().connect();
        now(control.hello(Hello {
            protocol: PROTOCOL_VERSION,
            client_name: "test".into(),
        }))
        .expect("hello");
        let cube = SourceId::new("cube");
        let c = after(
            &control,
            vec![Edit::SourceCreate {
                source_id: cube.clone(),
                name: "Cube".into(),
                kind: SourceKind::Builtin {
                    kind: "model".into(),
                },
                settings: Settings::new(),
                duplicated_from: None,
            }],
        );
        assert!(layer_edits(&c, &cube, ("hull", TextureMap::BaseColor), ids(1)).is_none());
    }
}
