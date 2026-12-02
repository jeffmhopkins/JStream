//! Model goldens (ADR-0107): built-in shapes drawn into a layer and placed with
//! [`Placement::Layer`], read back and checked pixel by pixel against where the shared
//! placement ([`jstream_protocol::Solid`]) says each face lands.

use jstream_media::FrameSize;
use jstream_media::model::shapes::Shape;
use jstream_media::model::{
    AlphaMode, Material, Model, ModelTexture, TextureColor, TextureRef, TextureUse,
};
use jstream_protocol::{Canvas, Finite32, FitMode, ItemGeometry, SceneCamera, Size, Vec2, Vec3};

use super::{LightKind, Lighting, MAX_SCENE_LIGHTS, ModelDraw, SceneLight, SharedModel};
use crate::compositor::IDLE_TICKS;
use crate::tests::open;
use crate::{Color, Compositor, Crop, Image, Item, Placement, Scene, Snapshot};

const WIDTH: u32 = 160;
const HEIGHT: u32 = 100;

fn canvas() -> Canvas {
    Canvas {
        width: WIDTH,
        height: HEIGHT,
    }
}

fn boxed(x: f32, y: f32, size: f32) -> ItemGeometry {
    ItemGeometry::try_new(
        Vec2::new(x, y).expect("finite"),
        Size::try_new(size, size).expect("positive"),
    )
    .expect("a box")
}

fn finite(value: f32) -> Finite32 {
    Finite32::new(value).expect("finite")
}

/// A cube whose six faces are six unlit colours, by their outward normals.
const FRONT: [u8; 3] = [255, 0, 0];
const BACK: [u8; 3] = [255, 255, 0];
const LEFT: [u8; 3] = [0, 255, 0];
const RIGHT: [u8; 3] = [0, 255, 255];
const TOP: [u8; 3] = [0, 0, 255];
const BOTTOM: [u8; 3] = [255, 0, 255];

fn coloured_cube() -> Model {
    let cube = Shape::Cube
        .model(Material {
            unlit: true,
            ..Material::default()
        })
        .expect("the cube builds");
    let mut primitive = cube.primitives()[0].clone();
    for v in &mut primitive.vertices {
        let colour = match v.normal.map(|c| c.round() as i32) {
            [0, 0, 1] => FRONT,
            [0, 0, -1] => BACK,
            [-1, 0, 0] => LEFT,
            [1, 0, 0] => RIGHT,
            [0, -1, 0] => TOP,
            _ => BOTTOM,
        };
        let linear = colour.map(|c| if c == 0 { 0.0 } else { 1.0 });
        v.color = [linear[0], linear[1], linear[2], 1.0];
    }
    Model::new(vec![primitive], cube.materials().to_vec(), vec![]).expect("the cube builds")
}

/// Draws `model` placed by `geometry` into a layer, and the layer into a scene over black
/// (with `camera` if it is a 3D scene), and reads the scene back.
fn draw(
    compositor: &mut Compositor,
    model: &Model,
    geometry: ItemGeometry,
    camera: Option<SceneCamera>,
    lighting: Lighting,
) -> Snapshot {
    draw_lit(compositor, model, geometry, camera, lighting, None)
}

/// [`draw`], lit by `lights` (ADR-0143 decision 3).
fn draw_lit(
    compositor: &mut Compositor,
    model: &Model,
    geometry: ItemGeometry,
    camera: Option<SceneCamera>,
    lighting: Lighting,
    lights: Option<&[SceneLight]>,
) -> Snapshot {
    let uploaded = compositor.upload_model(model).expect("the model uploads");
    draw_uploaded(compositor, &uploaded, geometry, camera, lighting, lights)
}

/// [`draw_lit`], of a model uploaded already.
fn draw_uploaded(
    compositor: &mut Compositor,
    uploaded: &crate::GpuModel,
    geometry: ItemGeometry,
    camera: Option<SceneCamera>,
    lighting: Lighting,
    lights: Option<&[SceneLight]>,
) -> Snapshot {
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(
            &ModelDraw {
                model: uploaded,
                geometry,
                camera,
                lighting,
                lights,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    render(compositor, &items)
}

fn render(compositor: &mut Compositor, items: &[Item<'_>]) -> Snapshot {
    let scene = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::rgb(0.0, 0.0, 0.0),
        items,
    };
    compositor
        .render(&scene, true)
        .expect("the scene renders")
        .pixels()
        .expect("readback was requested")
        .clone()
}

fn rgb(snapshot: &Snapshot, x: u32, y: u32) -> [u8; 3] {
    let p = snapshot.pixel(x, y).expect("inside the canvas");
    [p[0], p[1], p[2]]
}

fn assert_near(got: [u8; 3], want: [u8; 3], at: (u32, u32)) {
    let far = (0..3).any(|c| got[c].abs_diff(want[c]) > 6);
    assert!(!far, "at {at:?}: got {got:?}, want {want:?}");
}

fn count(snapshot: &Snapshot, colour: [u8; 3]) -> usize {
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let got = rgb(snapshot, x, y);
            (0..3).all(|c| got[c].abs_diff(colour[c]) <= 6)
        })
        .count()
}

/// ADR-0107 decision 3: in a 2D scene a cube is seen orthographically, straight on, so its
/// front face fits the box exactly and nothing else shows.
#[test]
fn golden_model_a_cube_in_a_2d_scene_shows_its_front_face_on_the_box() {
    let Some(mut opened) = open() else {
        return;
    };
    let shot = draw(
        &mut opened.compositor,
        &coloured_cube(),
        boxed(80.0, 50.0, 40.0),
        None,
        Lighting::Studio,
    );
    for at in [(62, 32), (80, 50), (97, 67)] {
        assert_near(rgb(&shot, at.0, at.1), FRONT, at);
    }
    for at in [(57, 50), (103, 50), (80, 27), (80, 73)] {
        assert_near(rgb(&shot, at.0, at.1), [0, 0, 0], at);
    }
    let front = count(&shot, FRONT);
    assert!(
        (1520..=1680).contains(&front),
        "{front} front pixels, want about 1600"
    );
}

/// ADR-0107 decisions 3 and 6: turned, the cube shows the side that turns toward the
/// viewer, where the shared placement puts it, and its own depth test hides its back and
/// the side turned away, which a painter's order would get wrong.
#[test]
fn golden_model_a_turned_cube_shows_its_near_side_and_hides_its_far_faces() {
    let Some(mut opened) = open() else {
        return;
    };
    let mut geometry = boxed(80.0, 50.0, 40.0);
    // Positive turn moves +x away, so the left side turns toward the viewer. In
    // orthographic view the left face spans x' from -27.3 to -7.3 px, the front -7.3 to
    // 27.3.
    geometry.turn_deg = finite(30.0);
    let shot = draw(
        &mut opened.compositor,
        &coloured_cube(),
        geometry,
        None,
        Lighting::Studio,
    );
    assert_near(rgb(&shot, 80 - 17, 50), LEFT, (63, 50));
    assert_near(rgb(&shot, 80 + 10, 50), FRONT, (90, 50));
    for (name, hidden) in [
        ("back", BACK),
        ("right", RIGHT),
        ("top", TOP),
        ("bottom", BOTTOM),
    ] {
        assert_eq!(count(&shot, hidden), 0, "the {name} face shows");
    }
}

/// ADR-0107 decision 3: seen through a scene camera from above, the near faces (front and
/// top) hide the far ones, and the picture agrees with the shared placement's corners.
#[test]
fn golden_model_through_a_camera_the_near_faces_hide_the_far_ones() {
    let Some(mut opened) = open() else {
        return;
    };
    let framing = SceneCamera::framing(canvas());
    let camera = SceneCamera {
        position: Vec3::new(80.0, -60.0, framing.position.z.get()).expect("finite"),
        ..framing
    };
    let geometry = boxed(80.0, 50.0, 40.0);
    let shot = draw(
        &mut opened.compositor,
        &coloured_cube(),
        geometry,
        Some(camera),
        Lighting::Studio,
    );
    assert!(count(&shot, FRONT) > 500, "the front face is missing");
    assert!(count(&shot, TOP) > 100, "the top face is missing");
    for (name, hidden) in [("back", BACK), ("bottom", BOTTOM)] {
        assert_eq!(count(&shot, hidden), 0, "the {name} face shows");
    }
    // The front face's centre lands where the shared placement says.
    let view = camera.view(canvas()).expect("a valid camera");
    let bounds = coloured_cube().bounds();
    let bounds = jstream_protocol::SolidBounds {
        min: bounds.min,
        max: bounds.max,
    };
    let solid = geometry.solid(bounds, Some(&view)).expect("placed");
    let jstream_protocol::Placed::At(centre) = solid.place([0.0, 0.0, 0.5]) else {
        panic!("behind the camera");
    };
    let at = (centre.x.round() as u32, centre.y.round() as u32);
    assert_near(rgb(&shot, at.0, at.1), FRONT, at);
}

/// A model's layer knows the box its model can cover (#1070), and so does the depth
/// layer drawn beside it, so a scene placing them draws only there: the box is well
/// inside the layer for a small model, and the scene looks as it does when the layer
/// is drawn whole. A model whose bounds reach behind the viewer has no box.
#[test]
fn a_models_layer_is_bounded_by_its_models_box() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let geometry = boxed(80.0, 50.0, 30.0);
    let uploaded = compositor
        .upload_model(&coloured_cube())
        .expect("the model uploads");
    let model_draw = |geometry| ModelDraw {
        model: &uploaded,
        geometry,
        camera,
        lighting: Lighting::Studio,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(&model_draw(geometry), &layer)
        .expect("the model draws");
    let content = layer.content().expect("the model's box is known");
    assert!(
        content.width > 20 && content.width < WIDTH / 2 && content.height < HEIGHT,
        "{content:?}"
    );
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    let bounded = render(compositor, &items);
    // Forgetting the box draws the whole layer.
    layer.mark_changed();
    assert_eq!(layer.content(), None);
    let whole = render(compositor, &items);
    assert_eq!(bounded.rgba(), whole.rgba());
    assert!(count(&bounded, FRONT) > 300, "the cube shows");

    // Its depth, over a cleared layer, has the same box.
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    let empty = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    compositor
        .render_view_depth(&empty, &depth)
        .expect("it clears");
    compositor
        .draw_model_depth(&model_draw(geometry), &depth)
        .expect("the depth draws");
    assert_eq!(depth.content(), Some(content));

    // Large enough to reach past the viewer, the model's bounds have no box.
    compositor
        .draw_model(&model_draw(boxed(80.0, 50.0, 5000.0)), &layer)
        .expect("the model draws");
    assert_eq!(layer.content(), None);
}

/// ADR-0251: a model drawn into a layer that holds only the part of the canvas its box
/// is in, placed over that part, looks as it does drawn into a layer of the whole
/// canvas, its depth too; `seen_box` is that box.
#[test]
fn a_model_drawn_over_its_part_of_the_canvas_looks_the_same() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    let camera = Some(SceneCamera {
        position: Vec3::new(70.0, -40.0, framing.position.z.get()).expect("finite"),
        ..framing
    });
    let geometry = boxed(100.0, 40.0, 24.0);
    let uploaded = compositor
        .upload_model(&coloured_cube())
        .expect("the model uploads");
    let draw = ModelDraw {
        model: &uploaded,
        geometry,
        camera,
        lighting: Lighting::Studio,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let [x, y, width, height] = uploaded
        .seen_box(geometry, camera, (WIDTH, HEIGHT))
        .expect("a box");
    assert!(
        width > 10 && width < 64 && height < 64,
        "{x} {y} {width} {height}"
    );
    let whole = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let mut part = compositor.layer(64, 64).expect("a layer");
    part.set_window(Some(crate::Window {
        x: x.min(WIDTH - 64),
        y: y.min(HEIGHT - 64),
        canvas: (WIDTH, HEIGHT),
    }));
    let (whole_depth, part_depth) = (
        compositor.depth_layer(WIDTH, HEIGHT).expect("a layer"),
        compositor.depth_layer(64, 64).expect("a layer"),
    );
    for (layer, depth) in [(&whole, &whole_depth), (&part, &part_depth)] {
        compositor
            .draw_model_and_depth(&draw, layer, None, depth)
            .expect("the model draws");
    }
    let mut shown = |layer: &crate::Image| {
        let items = [Item {
            camera,
            ..crate::tests::item(layer, Placement::Layer(geometry), Crop::NONE, 1.0)
        }];
        render(compositor, &items)
    };
    let (a, b) = (shown(&whole), shown(&part));
    assert!(count(&a, FRONT) > 100, "the cube shows");
    assert_eq!(a.rgba(), b.rgba(), "the same picture");
}

/// ADR-0107 decision 3: a flipped placement mirrors the model but still draws its front.
#[test]
fn golden_model_a_mirrored_cube_still_shows_its_front() {
    let Some(mut opened) = open() else {
        return;
    };
    let mut geometry = boxed(80.0, 50.0, 40.0);
    geometry.flip_h = true;
    geometry.turn_deg = finite(30.0);
    let shot = draw(
        &mut opened.compositor,
        &coloured_cube(),
        geometry,
        None,
        Lighting::Studio,
    );
    // Mirrored, the cube's right face is on its left, so it is the side the turn shows,
    // and the front is still drawn rather than discarded as a back face.
    assert_near(rgb(&shot, 80 - 17, 50), RIGHT, (63, 50));
    assert_near(rgb(&shot, 80 + 10, 50), FRONT, (90, 50));
    for (name, hidden) in [("back", BACK), ("left", LEFT)] {
        assert_eq!(count(&shot, hidden), 0, "the {name} face shows");
    }
}

/// ADR-0107 decision 3: a texture reads upright, (0, 0) at its top-left, on a plane.
#[test]
fn golden_model_a_textured_plane_reads_upright() {
    let Some(mut opened) = open() else {
        return;
    };
    // 8x8 texels, a solid colour in each 4x4 quadrant: red, green, blue, white.
    let quadrant = |x: u32, y: u32| match (x < 4, y < 4) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        (false, false) => [255, 255, 255, 255],
    };
    let rgba: Vec<u8> = (0..8)
        .flat_map(|y| (0..8).flat_map(move |x| quadrant(x, y)))
        .collect();
    let texture = ModelTexture::new(8, 8, rgba, TextureColor::Srgb).expect("a texture");
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let material = Material {
        base_color_texture: Some(TextureRef::new(0)),
        unlit: true,
        ..plane.materials()[0].clone()
    };
    let model = Model::new(plane.primitives().to_vec(), vec![material], vec![texture])
        .expect("the plane builds");
    let shot = draw(
        &mut opened.compositor,
        &model,
        boxed(80.0, 50.0, 80.0),
        None,
        Lighting::Studio,
    );
    assert_near(rgb(&shot, 60, 30), [255, 0, 0], (60, 30));
    assert_near(rgb(&shot, 100, 30), [0, 255, 0], (100, 30));
    assert_near(rgb(&shot, 60, 70), [0, 0, 255], (60, 70));
    assert_near(rgb(&shot, 100, 70), [255, 255, 255], (100, 70));
}

/// glTF's `KHR_texture_transform` and second texture coordinates: a texture reads the
/// set its reference names, moved by its transform.
#[test]
fn golden_model_a_texture_reads_its_set_through_its_transform() {
    let Some(mut opened) = open() else {
        return;
    };
    let quadrant = |x: u32, y: u32| match (x < 4, y < 4) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        (false, false) => [255, 255, 255, 255],
    };
    let rgba: Vec<u8> = (0..8)
        .flat_map(|y| (0..8).flat_map(move |x| quadrant(x, y)))
        .collect();
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let mut shot = |set: u8, transform: [f32; 6], mirror_uv1: bool| {
        let texture = ModelTexture::new(8, 8, rgba.clone(), TextureColor::Srgb).expect("a texture");
        let mut primitives = plane.primitives().to_vec();
        for v in &mut primitives[0].vertices {
            // The second set is the first turned left to right.
            v.uv1 = if mirror_uv1 {
                [1.0 - v.uv[0], v.uv[1]]
            } else {
                v.uv
            };
        }
        let material = Material {
            base_color_texture: Some(TextureRef {
                texture: 0,
                set,
                transform,
                wrap: Default::default(),
            }),
            unlit: true,
            ..plane.materials()[0].clone()
        };
        let model = Model::new(primitives, vec![material], vec![texture]).expect("builds");
        draw(
            &mut opened.compositor,
            &model,
            boxed(80.0, 50.0, 80.0),
            None,
            Lighting::Studio,
        )
    };
    let quadrants =
        |shot: &Snapshot| [(60, 30), (100, 30), (60, 70), (100, 70)].map(|(x, y)| rgb(shot, x, y));
    let (red, green, blue, white) = ([255, 0, 0], [0, 255, 0], [0, 0, 255], [255, 255, 255]);
    let check = |got: [[u8; 3]; 4], want: [[u8; 3]; 4]| {
        for (i, (got, want)) in got.into_iter().zip(want).enumerate() {
            assert_near(got, want, (i as u32, 0));
        }
    };
    // The first set, a transform that flips u: green and red swap.
    let flip_u = [-1.0, 0.0, 1.0, 0.0, 1.0, 0.0];
    check(
        quadrants(&shot(0, flip_u, false)),
        [green, red, white, blue],
    );
    // The second set, mirrored left to right, untransformed: the same swap.
    let identity = jstream_media::model::UV_IDENTITY;
    check(
        quadrants(&shot(1, identity, true)),
        [green, red, white, blue],
    );
    // The second set read back through the flip: upright again.
    check(quadrants(&shot(1, flip_u, true)), [red, green, blue, white]);
}

/// ADR-0177 decision 1: a model another thread uploaded for a compositor draws as one
/// the compositor uploaded itself, and a texture level written in more than one band
/// (2048 px wide, so four of 512 rows) lands whole.
#[test]
fn golden_model_one_uploaded_on_another_thread_draws_the_same() {
    let Some(mut opened) = open() else {
        return;
    };
    const SIDE: u32 = 2048;
    // A solid colour in each quadrant: red, green, blue, white.
    let quadrant = |x: u32, y: u32| match (x < SIDE / 2, y < SIDE / 2) {
        (true, true) => [255, 0, 0, 255],
        (false, true) => [0, 255, 0, 255],
        (true, false) => [0, 0, 255, 255],
        (false, false) => [255, 255, 255, 255],
    };
    let rgba: Vec<u8> = (0..SIDE)
        .flat_map(|y| (0..SIDE).flat_map(move |x| quadrant(x, y)))
        .collect();
    let texture = ModelTexture::new(SIDE, SIDE, rgba, TextureColor::Srgb).expect("a texture");
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let material = Material {
        base_color_texture: Some(TextureRef::new(0)),
        unlit: true,
        ..plane.materials()[0].clone()
    };
    let model = Model::new(plane.primitives().to_vec(), vec![material], vec![texture])
        .expect("the plane builds");
    let uploader = opened.compositor.model_uploader();
    let aside = std::thread::scope(|scope| {
        scope
            .spawn(|| uploader.upload(&model))
            .join()
            .expect("the upload doesn't panic")
    })
    .expect("the model uploads");
    let geometry = boxed(80.0, 50.0, 80.0);
    let compositor = &mut opened.compositor;
    let shot = draw_uploaded(compositor, &aside, geometry, None, Lighting::Studio, None);
    assert_near(rgb(&shot, 60, 30), [255, 0, 0], (60, 30));
    assert_near(rgb(&shot, 100, 30), [0, 255, 0], (100, 30));
    assert_near(rgb(&shot, 60, 70), [0, 0, 255], (60, 70));
    assert_near(rgb(&shot, 100, 70), [255, 255, 255], (100, 70));
    let here = draw(compositor, &model, geometry, None, Lighting::Studio);
    assert_eq!(shot.rgba(), here.rgba(), "uploaded here, it draws the same");
}

/// ADR-0107 decision 4: the studio key light is above and to the left, so a sphere is
/// brighter there than below and to the right; unlit, it is the same everywhere.
#[test]
fn golden_model_the_studio_key_light_is_upper_left() {
    let Some(mut opened) = open() else {
        return;
    };
    let sphere = Shape::Sphere
        .model(Material {
            base_color: [0.5, 0.5, 0.5, 1.0],
            roughness: 0.8,
            ..Material::default()
        })
        .expect("the sphere builds");
    let geometry = boxed(80.0, 50.0, 80.0);
    let lit = draw(
        &mut opened.compositor,
        &sphere,
        geometry,
        None,
        Lighting::Studio,
    );
    let luma = |p: [u8; 3]| u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2]);
    let upper_left = luma(rgb(&lit, 65, 35));
    let lower_right = luma(rgb(&lit, 95, 65));
    assert!(
        upper_left > lower_right + 60,
        "{upper_left} against {lower_right}"
    );
    let flat = draw(
        &mut opened.compositor,
        &sphere,
        geometry,
        None,
        Lighting::Unlit,
    );
    assert_eq!(rgb(&flat, 65, 35), rgb(&flat, 95, 65));
    // Linear 0.5 is sRGB 188.
    assert_near(rgb(&flat, 80, 50), [188, 188, 188], (80, 50));
}

/// ADR-0107 decision 6: a blended material's alpha composites it over what is behind.
#[test]
fn golden_model_a_blended_material_is_see_through() {
    let Some(mut opened) = open() else {
        return;
    };
    let plane = Shape::Plane
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 0.5],
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..Material::default()
        })
        .expect("the plane builds");
    let shot = draw(
        &mut opened.compositor,
        &plane,
        boxed(80.0, 50.0, 40.0),
        None,
        Lighting::Studio,
    );
    assert_near(rgb(&shot, 80, 50), [188, 188, 188], (80, 50));
}

/// ADR-0050's near plane holds for models: a double-sided floor that runs under the camera
/// draws its part in front and nothing of the part behind, without failing.
#[test]
fn golden_model_the_near_plane_clips_a_floor_under_the_camera() {
    let Some(mut opened) = open() else {
        return;
    };
    let framing = SceneCamera::framing(canvas());
    let floor = Shape::Plane
        .model(Material {
            unlit: true,
            double_sided: true,
            ..Material::default()
        })
        .expect("the plane builds");
    // A floor below the camera's eye, far longer than the distance to the camera, laid
    // flat (tilted 90°) and reaching past it.
    let mut geometry = boxed(80.0, 80.0, 4000.0);
    geometry.tilt_deg = finite(90.0);
    let shot = draw(
        &mut opened.compositor,
        &floor,
        geometry,
        Some(framing),
        Lighting::Studio,
    );
    // The floor fills the bottom of the picture and stops at its horizon.
    assert_near(
        rgb(&shot, 80, HEIGHT - 2),
        [255, 255, 255],
        (80, HEIGHT - 2),
    );
    assert_near(rgb(&shot, 80, 2), [0, 0, 0], (80, 2));
}

/// ADR-0107 decision 6: a model's layer sorts with a scene's cards at the model's centre,
/// whatever the stacking order.
#[test]
fn golden_model_a_layer_sorts_with_cards_by_the_models_depth() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let white = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    for (model_depth, card_wins) in [(40.0, false), (-40.0, true)] {
        let mut geometry = boxed(80.0, 50.0, 30.0);
        geometry.depth_px = finite(model_depth);
        compositor
            .draw_model(
                &ModelDraw {
                    model: &cube,
                    geometry,
                    camera: Some(camera),
                    lighting: Lighting::Unlit,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the model draws");
        let card = boxed(80.0, 50.0, 60.0);
        // The model is first in stacking order, so only its depth can put it on top.
        let items = [
            Item {
                camera: Some(camera),
                ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
            },
            Item {
                camera: Some(camera),
                ..crate::tests::item(&white, Placement::Geometry(card), Crop::NONE, 1.0)
            },
        ];
        let shot = render(compositor, &items);
        let want = if card_wins { [255, 255, 255] } else { FRONT };
        assert_near(rgb(&shot, 80, 50), want, (80, 50));
    }
}

/// ADR-0263: two models in one camera are one depth. A rod through a cube hides and is
/// hidden per pixel whichever centre sorts nearer. A blended rod, an additive rod, and
/// a faint additive rod show only where they are in front of the cube.
#[test]
fn models_in_one_scene_occlude_each_other_per_pixel() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    // Off to the side, so the rod's length along depth crosses the picture.
    let camera = SceneCamera {
        position: Vec3::new(110.0, 24.0, 150.0).expect("finite"),
        ..framing
    };
    let view = camera.view(canvas()).expect("a view");
    let cube = unlit_shape(Shape::Cube, [1.0, 0.0, 0.0, 1.0], false);
    let rod = unlit_shape(Shape::Cylinder, [0.0, 0.4, 1.0, 1.0], false);
    let glass = unlit_shape(Shape::Cylinder, [0.0, 1.0, 0.0, 0.75], true);
    let cube_geo = boxed(80.0, 50.0, 36.0);
    let red = |pixel: [u8; 3]| pixel[0] > 240 && pixel[1] < 20 && pixel[2] < 20;
    let blue = |pixel: [u8; 3]| pixel[2] > 200 && pixel[0] < 40 && pixel[1] > 120;
    // `0.35` along the rod is in front of the cube's near face, `-0.35` is behind it,
    // for both centre depths. Centre sort alone would paint one model over the other.
    for depth in [24.0_f32, -24.0] {
        let geometry = rod_through(depth);
        let shot = composite_models(
            compositor,
            &camera,
            &[
                (&cube, cube_geo, 1.0, crate::BlendMode::Normal),
                (&rod, geometry, 1.0, crate::BlendMode::Normal),
            ],
        );
        let behind = rod_pixel(&shot, &rod, geometry, &view, -0.35);
        let front = rod_pixel(&shot, &rod, geometry, &view, 0.35);
        assert!(
            red(behind.1),
            "depth {depth}: the cube hides the rod's far end at {:?}: {:?}",
            behind.0,
            behind.1
        );
        assert!(
            blue(front.1),
            "depth {depth}: the rod's near end shows at {:?}: {:?}",
            front.0,
            front.1
        );
    }
    for (blend, name) in [
        (crate::BlendMode::Normal, "blended"),
        (crate::BlendMode::Additive, "additive"),
    ] {
        for depth in [24.0_f32, -24.0] {
            let geometry = rod_through(depth);
            let shot = composite_models(
                compositor,
                &camera,
                &[
                    (&cube, cube_geo, 1.0, crate::BlendMode::Normal),
                    (&glass, geometry, 1.0, blend),
                ],
            );
            let behind = rod_pixel(&shot, &glass, geometry, &view, -0.35);
            let front = rod_pixel(&shot, &glass, geometry, &view, 0.35);
            assert!(
                red(behind.1),
                "{name} depth {depth}: the cube hides the far end at {:?}: {:?}",
                behind.0,
                behind.1
            );
            assert!(
                front.1[1] > 80,
                "{name} depth {depth}: the near end shows at {:?}: {:?}",
                front.0,
                front.1
            );
        }
    }
    // A faint additive rod. Its fragments are under half opacity, so a depth copied
    // from a layer that drops those fragments would hide the part in front of the cube.
    for depth in [24.0_f32, -24.0] {
        let geometry = rod_through(depth);
        let shot = composite_models(
            compositor,
            &camera,
            &[
                (&cube, cube_geo, 1.0, crate::BlendMode::Normal),
                (&rod, geometry, 0.2, crate::BlendMode::Additive),
            ],
        );
        let behind = rod_pixel(&shot, &rod, geometry, &view, -0.35);
        let front = rod_pixel(&shot, &rod, geometry, &view, 0.35);
        assert!(
            red(behind.1),
            "faint depth {depth}: the cube hides the far end at {:?}: {:?}",
            behind.0,
            behind.1
        );
        assert!(
            front.1[2] > 60,
            "faint depth {depth}: the near end shows at {:?}: {:?}",
            front.0,
            front.1
        );
    }
}

/// ADR-0263: transparent primitives of two models are sorted together, far to near.
/// One model has a far red plane and a near blue plane; the other has a green plane
/// between them. Only that order leaves blue above green above red.
#[test]
fn transparent_models_interleave_per_primitive() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let glass = |color: [f32; 4], z: f32| {
        let plane = Shape::Plane
            .model(Material {
                base_color: color,
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..Material::default()
            })
            .expect("the plane builds");
        let mut primitive = plane.primitives()[0].clone();
        for vertex in &mut primitive.vertices {
            vertex.position[2] += z;
        }
        primitive
    };
    let mut far = glass([1.0, 0.0, 0.0, 0.5], -0.35);
    let mut near = glass([0.0, 0.0, 1.0, 0.5], 0.35);
    far.material = 0;
    near.material = 1;
    let split = Model::new(
        vec![far, near],
        vec![
            Material {
                base_color: [1.0, 0.0, 0.0, 0.5],
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..Material::default()
            },
            Material {
                base_color: [0.0, 0.0, 1.0, 0.5],
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..Material::default()
            },
        ],
        vec![],
    )
    .expect("the model builds");
    let mid = Shape::Plane
        .model(Material {
            base_color: [0.0, 1.0, 0.0, 0.5],
            unlit: true,
            alpha_mode: AlphaMode::Blend,
            ..Material::default()
        })
        .expect("the plane builds");
    let geometry = boxed(80.0, 50.0, 60.0);
    let shot = composite_models(
        compositor,
        &camera,
        &[
            (&split, geometry, 1.0, crate::BlendMode::Normal),
            (&mid, geometry, 1.0, crate::BlendMode::Normal),
        ],
    );
    let pixel = rgb(&shot, 80, 50);
    assert!(
        pixel[2] > pixel[1] && pixel[1] > pixel[0],
        "the near blue plane is in front of the green, which is in front of the far red: {pixel:?}"
    );
}

/// ADR-0263 decision 2: a faded item, or an additive one, writes no depth even where
/// its materials are opaque. Where it is in front of another model, that model still
/// shows through it, rather than the backdrop.
#[test]
fn a_faded_or_additive_opaque_model_lets_the_model_behind_show() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    let camera = SceneCamera {
        position: Vec3::new(110.0, 24.0, 150.0).expect("finite"),
        ..framing
    };
    let view = camera.view(canvas()).expect("a view");
    let cube = unlit_shape(Shape::Cube, [1.0, 0.0, 0.0, 1.0], false);
    let rod = unlit_shape(Shape::Cylinder, [0.0, 0.4, 1.0, 1.0], false);
    let cube_geo = boxed(80.0, 50.0, 36.0);
    for (opacity, blend, name) in [
        (0.5, crate::BlendMode::Normal, "faded"),
        (1.0, crate::BlendMode::Additive, "additive"),
    ] {
        for depth in [24.0_f32, -24.0] {
            let geometry = rod_through(depth);
            let shot = composite_models(
                compositor,
                &camera,
                &[
                    (&cube, cube_geo, 1.0, crate::BlendMode::Normal),
                    (&rod, geometry, opacity, blend),
                ],
            );
            let behind = rod_pixel(&shot, &rod, geometry, &view, -0.35);
            // Just in front of the cube's near face (18 px in front of its centre), so
            // the cube is behind it on the picture.
            let front = rod_pixel(&shot, &rod, geometry, &view, (26.0 - depth) / 150.0);
            assert!(
                behind.1[0] > 240 && behind.1[2] < 20,
                "{name} depth {depth}: the cube hides the rod's far end at {:?}: {:?}",
                behind.0,
                behind.1
            );
            assert!(
                front.1[0] > 80 && front.1[2] > 60,
                "{name} depth {depth}: the cube shows through the rod's near end at {:?}: {:?}",
                front.0,
                front.1
            );
        }
    }
}

/// ADR-0291: a model drawn into a layer of its own, behind its scene's other models, is
/// hidden where they are nearer, per pixel, and placed untested. A faint blended plume
/// in front of a hull shows at any alpha, where the composite test of ADR-0256 read a
/// fragment under half opaque as far and hid it behind the hull.
#[test]
fn a_model_layer_drawn_behind_the_other_models_hides_per_pixel_at_any_alpha() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    let camera = SceneCamera {
        position: Vec3::new(110.0, 24.0, 150.0).expect("finite"),
        ..framing
    };
    let view = camera.view(canvas()).expect("a view");
    let hull = unlit_shape(Shape::Cube, [1.0, 0.0, 0.0, 1.0], false);
    let plume = unlit_shape(Shape::Cylinder, [0.0, 0.4, 1.0, 0.3], true);
    let hull_gpu = compositor.upload_model(&hull).expect("uploads");
    let plume_gpu = compositor.upload_model(&plume).expect("uploads");
    let draw = |model, geometry| ModelDraw {
        model,
        geometry,
        camera: Some(camera),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let hull_draw = draw(&hull_gpu, boxed(80.0, 50.0, 36.0));
    // Whole and single-sampled; and multisampled, holding a part of the canvas at half
    // its pixels, as a windowed layer the governor lowered is (ADR-0251, ADR-0197).
    for ((samples, windowed), depth) in [(1, false), (4, true)]
        .into_iter()
        .flat_map(|how| [(how, 24.0_f32), (how, -24.0)])
    {
        compositor.set_model_antialiasing(samples);
        let geometry = rod_through(depth);
        let scene = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_shared_models(
                &scene,
                &[SharedModel {
                    draw: draw(&hull_gpu, boxed(80.0, 50.0, 36.0)),
                    opacity: 1.0,
                    blend: crate::BlendMode::Normal,
                    reflects: false,
                }],
            )
            .expect("the hull draws");
        let (layer, own_depth) = if windowed {
            let mut layer = compositor.layer(48, 40).expect("a layer");
            let mut own_depth = compositor.depth_layer(48, 40).expect("a layer");
            let part = jstream_media::FrameSize::new(96, 80).expect("a size");
            let window = crate::Window {
                x: 32,
                y: 10,
                canvas: (WIDTH, HEIGHT),
            };
            for image in [&mut layer, &mut own_depth] {
                image.set_extent(part);
                image.set_window(Some(window));
            }
            (layer, own_depth)
        } else {
            (
                compositor.layer(WIDTH, HEIGHT).expect("a layer"),
                compositor.depth_layer(WIDTH, HEIGHT).expect("a layer"),
            )
        };
        compositor
            .draw_model_and_depth_behind(
                &draw(&plume_gpu, geometry),
                &layer,
                (None, &own_depth),
                std::slice::from_ref(&hull_draw),
            )
            .expect("the plume draws behind the hull");
        let items = [
            crate::tests::item(
                &scene,
                Placement::Legacy(crate::LegacyTransform::IDENTITY),
                Crop::NONE,
                1.0,
            ),
            Item {
                camera: Some(camera),
                depth: Some(&own_depth),
                occludes: false,
                ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
            },
        ];
        let shot = render(compositor, &items);
        let behind = rod_pixel(&shot, &plume, geometry, &view, -0.35);
        let front = rod_pixel(&shot, &plume, geometry, &view, 0.35);
        assert!(
            behind.1[0] > 240 && behind.1[2] < 20,
            "{samples}x, windowed {windowed}, depth {depth}: the hull hides the plume \
             behind it at {:?}: {:?}",
            behind.0,
            behind.1
        );
        assert!(
            front.1[2] > 50,
            "{samples}x, windowed {windowed}, depth {depth}: the faint plume in front of \
             the hull shows at {:?}: {:?}",
            front.0,
            front.1
        );
    }
}

/// A hull with a glass primitive still occludes. The glass must not stop the hull
/// writing depth, and a faint additive plume is tested, not discarded as far.
#[test]
fn a_hull_with_glass_occludes_a_plume_and_a_faint_plume_in_front_shows() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    let camera = SceneCamera {
        position: Vec3::new(110.0, 24.0, 150.0).expect("finite"),
        ..framing
    };
    let view = camera.view(canvas()).expect("a view");
    let cube = unlit_shape(Shape::Cube, [1.0, 0.0, 0.0, 1.0], false);
    let mut hull = cube.primitives()[0].clone();
    hull.material = 0;
    let mut glass = cube.primitives()[0].clone();
    for vertex in &mut glass.vertices {
        // The left of the hull. The rod's centre samples stay on the opaque face.
        vertex.position[0] = vertex.position[0] * 0.4 - 0.3;
    }
    glass.material = 1;
    let ship = Model::new(
        vec![hull, glass],
        vec![
            Material {
                base_color: [1.0, 0.0, 0.0, 1.0],
                unlit: true,
                alpha_mode: AlphaMode::Opaque,
                ..Material::default()
            },
            Material {
                base_color: [0.0, 1.0, 0.0, 0.4],
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..Material::default()
            },
        ],
        vec![],
    )
    .expect("the ship builds");
    let plume = unlit_shape(Shape::Cylinder, [0.0, 0.4, 1.0, 1.0], false);
    let cube_geo = boxed(80.0, 50.0, 36.0);
    let red = |pixel: [u8; 3]| pixel[0] > 200 && pixel[2] < 40;
    for depth in [24.0_f32, -24.0] {
        let geometry = rod_through(depth);
        let shot = composite_models(
            compositor,
            &camera,
            &[
                (&ship, cube_geo, 1.0, crate::BlendMode::Normal),
                (&plume, geometry, 1.0, crate::BlendMode::Additive),
            ],
        );
        let behind = rod_pixel(&shot, &plume, geometry, &view, -0.35);
        let front = rod_pixel(&shot, &plume, geometry, &view, 0.35);
        assert!(
            red(behind.1),
            "depth {depth}: the hull hides the plume behind it at {:?}: {:?}",
            behind.0,
            behind.1
        );
        assert!(
            front.1[2] > 60,
            "depth {depth}: the plume in front of the hull shows at {:?}: {:?}",
            front.0,
            front.1
        );
        let faint = composite_models(
            compositor,
            &camera,
            &[
                (&ship, cube_geo, 1.0, crate::BlendMode::Normal),
                (&plume, geometry, 0.2, crate::BlendMode::Additive),
            ],
        );
        let behind = rod_pixel(&faint, &plume, geometry, &view, -0.35);
        let front = rod_pixel(&faint, &plume, geometry, &view, 0.35);
        assert!(
            red(behind.1),
            "faint depth {depth}: the hull hides the plume at {:?}: {:?}",
            behind.0,
            behind.1
        );
        assert!(
            front.1[2] > 40,
            "faint depth {depth}: the plume in front shows at {:?}: {:?}",
            front.0,
            front.1
        );
    }
}

/// Many models, many frames, one depth. A leak of a depth texture or a bind group
/// would fail here, and the hull must still hide a plume after the run.
#[test]
fn many_models_share_one_depth_across_many_frames() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let framing = SceneCamera::framing(canvas());
    let camera = SceneCamera {
        position: Vec3::new(110.0, 24.0, 150.0).expect("finite"),
        ..framing
    };
    let view = camera.view(canvas()).expect("a view");
    let cube = unlit_shape(Shape::Cube, [1.0, 0.0, 0.0, 1.0], false);
    let mut hull = cube.primitives()[0].clone();
    hull.material = 0;
    let mut glass = cube.primitives()[0].clone();
    for vertex in &mut glass.vertices {
        vertex.position[0] = vertex.position[0] * 0.4 - 0.3;
    }
    glass.material = 1;
    let ship = Model::new(
        vec![hull, glass],
        vec![
            Material {
                base_color: [1.0, 0.0, 0.0, 1.0],
                unlit: true,
                ..Material::default()
            },
            Material {
                base_color: [0.0, 1.0, 0.0, 0.3],
                unlit: true,
                alpha_mode: AlphaMode::Blend,
                ..Material::default()
            },
        ],
        vec![],
    )
    .expect("the ship builds");
    let plume = unlit_shape(Shape::Cylinder, [0.0, 0.4, 1.0, 1.0], true);
    let mut uploaded = Vec::new();
    uploaded.push(compositor.upload_model(&ship).expect("ship"));
    for _ in 0..19 {
        uploaded.push(compositor.upload_model(&plume).expect("plume"));
    }
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let ship_geo = boxed(80.0, 50.0, 36.0);
    let plume_geo = rod_through(24.0);
    for _frame in 0..30 {
        let shared: Vec<SharedModel<'_>> = uploaded
            .iter()
            .enumerate()
            .map(|(i, model)| SharedModel {
                draw: ModelDraw {
                    model,
                    geometry: if i == 0 { ship_geo } else { plume_geo },
                    camera: Some(camera),
                    lighting: Lighting::Unlit,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                opacity: if i == 0 { 1.0 } else { 0.2 },
                blend: if i == 0 {
                    crate::BlendMode::Normal
                } else {
                    crate::BlendMode::Additive
                },
                reflects: false,
            })
            .collect();
        compositor
            .draw_shared_models(&layer, &shared)
            .expect("the frame draws");
    }
    let shown = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &shown);
    let behind = rod_pixel(&shot, &plume, plume_geo, &view, -0.35);
    let front = rod_pixel(&shot, &plume, plume_geo, &view, 0.35);
    assert!(
        behind.1[0] > 200 && behind.1[2] < 40,
        "after many frames the hull still hides the plume at {:?}: {:?}",
        behind.0,
        behind.1
    );
    assert!(
        front.1[2] > 40,
        "after many frames the plume in front still shows at {:?}: {:?}",
        front.0,
        front.1
    );
}

/// A cube placed at `geometry` in a framing camera's 3D scene, unlit, for the shared pass.
fn shared_cube(cube: &super::GpuModel, geometry: ItemGeometry) -> SharedModel<'_> {
    SharedModel {
        draw: ModelDraw {
            model: cube,
            geometry,
            camera: Some(SceneCamera::framing(canvas())),
            lighting: Lighting::Unlit,
            lights: None,
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        },
        opacity: 1.0,
        blend: crate::BlendMode::Normal,
        reflects: false,
    }
}

/// A model whose box lies wholly off the target can't reach it; one that only partly
/// does, or has no camera, still can.
#[test]
fn a_model_off_the_target_is_told() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let at = |x: f32, y: f32| shared_cube(&cube, boxed(x, y, 30.0)).draw;
    assert!(!super::off_target(&at(80.0, 50.0), &layer), "in the middle");
    assert!(
        !super::off_target(&at(-5.0, 50.0), &layer),
        "half over the left edge"
    );
    assert!(
        super::off_target(&at(-400.0, 50.0), &layer),
        "far to the left"
    );
    assert!(super::off_target(&at(80.0, 600.0), &layer), "far below");
    let flat = ModelDraw {
        camera: None,
        ..at(-400.0, 50.0)
    };
    assert!(
        !super::off_target(&flat, &layer),
        "a 2D placement isn't told"
    );
}

/// The shared pass leaves out a model off its target and draws the rest as before; with
/// every model off it, the target still holds none of an earlier frame's.
#[test]
fn the_shared_pass_leaves_out_a_model_off_its_target() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    fn shown(layer: &crate::Image) -> [Item<'_>; 1] {
        [crate::tests::item(
            layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )]
    }
    let both = [
        shared_cube(&cube, boxed(80.0, 50.0, 30.0)),
        shared_cube(&cube, boxed(-400.0, 50.0, 30.0)),
    ];
    compositor
        .draw_shared_models(&layer, &both)
        .expect("the models draw");
    let shot = render(compositor, &shown(&layer));
    assert_near(rgb(&shot, 80, 50), FRONT, (80, 50));
    let off = [shared_cube(&cube, boxed(-400.0, 50.0, 30.0))];
    compositor
        .draw_shared_models(&layer, &off)
        .expect("the pass draws");
    let shot = render(compositor, &shown(&layer));
    assert_near(rgb(&shot, 80, 50), [0, 0, 0], (80, 50));
}

/// A clipped shared pass draws its models only inside the clip, cut to the target,
/// and leaves the rest cleared; with no clip it draws them all again (ADR-0310).
#[test]
fn a_clipped_shared_pass_draws_only_inside_its_clip() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let shown = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let both = [
        shared_cube(&cube, boxed(40.0, 50.0, 30.0)),
        shared_cube(&cube, boxed(120.0, 50.0, 30.0)),
    ];
    // The right half, and past the target, which is cut to it.
    assert_eq!(
        compositor.set_model_clip(Some([80, 0, WIDTH + 50, HEIGHT + 50])),
        None
    );
    compositor
        .draw_shared_models(&layer, &both)
        .expect("the models draw");
    let shot = render(compositor, &shown);
    assert_near(rgb(&shot, 40, 50), [0, 0, 0], (40, 50));
    assert_near(rgb(&shot, 120, 50), FRONT, (120, 50));
    assert_eq!(
        compositor.set_model_clip(None),
        Some([80, 0, WIDTH + 50, HEIGHT + 50])
    );
    compositor
        .draw_shared_models(&layer, &both)
        .expect("the models draw");
    let shot = render(compositor, &shown);
    assert_near(rgb(&shot, 40, 50), FRONT, (40, 50));
    assert_near(rgb(&shot, 120, 50), FRONT, (120, 50));
}

/// ADR-0263: a card seen through the same camera tests the depth the shared pass wrote.
/// A nearer model hides it. An item with no camera is not in that space.
#[test]
fn a_shared_model_hides_a_farther_card() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let white = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let mut geometry = boxed(80.0, 50.0, 30.0);
    geometry.depth_px = finite(40.0);
    let shared = [SharedModel {
        draw: ModelDraw {
            model: &cube,
            geometry,
            camera: Some(camera),
            lighting: Lighting::Unlit,
            lights: None,
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        },
        opacity: 1.0,
        blend: crate::BlendMode::Normal,
        reflects: false,
    }];
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_shared_models(&layer, &shared)
        .expect("the model draws");
    let card = [Item {
        camera: Some(camera),
        ..crate::tests::item(
            &white,
            Placement::Geometry(boxed(80.0, 50.0, 60.0)),
            Crop::NONE,
            1.0,
        )
    }];
    compositor
        .render_over(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &card,
            },
            &layer,
        )
        .expect("the card draws");
    let shown = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &shown);
    assert_near(rgb(&shot, 80, 50), FRONT, (80, 50));
    compositor
        .draw_shared_models(&layer, &shared)
        .expect("the model draws");
    let screen = [Item {
        camera: None,
        ..crate::tests::item(
            &white,
            Placement::Geometry(boxed(80.0, 50.0, 60.0)),
            Crop::NONE,
            1.0,
        )
    }];
    compositor
        .render_over(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &screen,
            },
            &layer,
        )
        .expect("the screen item draws");
    let shown = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &shown);
    assert_near(rgb(&shot, 80, 50), [255, 255, 255], (80, 50));
}

/// An unlit built-in shape. `blended` is a blended material, so the item does not occlude.
fn unlit_shape(shape: Shape, color: [f32; 4], blended: bool) -> Model {
    shape
        .model(Material {
            base_color: color,
            unlit: true,
            alpha_mode: if blended {
                AlphaMode::Blend
            } else {
                AlphaMode::Opaque
            },
            ..Material::default()
        })
        .expect("the shape builds")
}

/// A thin rod on the cube's centre, `depth` along the view, tilted flat along that axis.
fn rod_through(depth: f32) -> ItemGeometry {
    let mut geometry = ItemGeometry::try_new(
        Vec2::new(80.0, 50.0).expect("finite"),
        Size::try_new(8.0, 150.0).expect("positive"),
    )
    .expect("a box");
    geometry.tilt_deg = finite(90.0);
    geometry.depth_px = finite(depth);
    // Stretch, so the long box axis is the rod's length. Fit would scale it down to
    // the short side and the rod would be a disc.
    geometry.fit_mode = FitMode::Stretch;
    geometry
}

/// The colour where the rod's axis at local `y` (−0.5 to 0.5) lands on `shot`.
fn rod_pixel(
    shot: &Snapshot,
    model: &Model,
    geometry: ItemGeometry,
    view: &jstream_protocol::CameraView,
    y: f32,
) -> ((u32, u32), [u8; 3]) {
    let bounds = model.bounds();
    let solid = geometry
        .solid(
            jstream_protocol::SolidBounds {
                min: bounds.min,
                max: bounds.max,
            },
            Some(view),
        )
        .expect("placed");
    let jstream_protocol::Placed::At(at) = solid.place([0.0, y, 0.0]) else {
        panic!("the sample is behind the camera");
    };
    let px = (at.x.round() as u32, at.y.round() as u32);
    (px, rgb(shot, px.0, px.1))
}

/// Draws every model into one colour and depth target (ADR-0263), then reads that
/// target over black. `opacity` and `blend` are the item's.
fn composite_models(
    compositor: &mut Compositor,
    camera: &SceneCamera,
    models: &[(&Model, ItemGeometry, f32, crate::BlendMode)],
) -> Snapshot {
    let uploaded: Vec<_> = models
        .iter()
        .map(|(model, _, _, _)| compositor.upload_model(model).expect("uploads"))
        .collect();
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let shared: Vec<SharedModel<'_>> = models
        .iter()
        .enumerate()
        .map(|(i, (_, geometry, opacity, blend))| SharedModel {
            draw: ModelDraw {
                model: &uploaded[i],
                geometry: *geometry,
                camera: Some(*camera),
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            opacity: *opacity,
            blend: *blend,
            reflects: false,
        })
        .collect();
    compositor
        .draw_shared_models(&layer, &shared)
        .expect("the models draw");
    let items = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    render(compositor, &items)
}

/// ADR-0107 decision 7 (#1601): a card seen through the camera, drawn after a nearer
/// model, is hidden where the model is. An item on the screen itself (no camera) is not
/// in the model's space and is never hidden by it.
#[test]
fn golden_model_depth_hides_a_camera_card_but_not_a_screen_item() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let white = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let mut geometry = boxed(80.0, 50.0, 30.0);
    geometry.depth_px = finite(40.0);
    let draw = ModelDraw {
        model: &cube,
        geometry,
        camera: Some(camera),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let own_depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(&draw, &layer)
        .expect("the model draws");
    compositor
        .draw_model_depth(&draw, &own_depth)
        .expect("the model's depth draws");
    for (card_camera, want) in [(Some(camera), FRONT), (None, [255, 255, 255])] {
        let items = [
            Item {
                camera: Some(camera),
                depth: Some(&own_depth),
                ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
            },
            Item {
                camera: card_camera,
                ..crate::tests::item(
                    &white,
                    Placement::Geometry(boxed(80.0, 50.0, 60.0)),
                    Crop::NONE,
                    1.0,
                )
            },
        ];
        let shot = render(compositor, &items);
        assert_near(rgb(&shot, 80, 50), want, (80, 50));
    }
}

/// A model drawn by one compositor is refused by another.
#[test]
fn a_model_from_another_compositor_is_refused() {
    let Some(mut opened) = open() else {
        return;
    };
    let other = opened.compositor.sibling();
    let model = other.upload_model(&coloured_cube()).expect("uploads");
    let layer = opened.compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let drawn = opened.compositor.draw_model(
        &ModelDraw {
            model: &model,
            geometry: boxed(80.0, 50.0, 40.0),
            camera: None,
            lighting: Lighting::Studio,
            lights: None,
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        },
        &layer,
    );
    assert!(matches!(
        drawn,
        Err(crate::RenderError::Invalid { what: "model", .. })
    ));
}

/// ADR-0107 decisions 2 and 3: a normal map's green channel tilts the surface up its
/// texture, toward the key light above, whether or not the placement mirrors the model;
/// a double-sided surface seen from behind is turned over whole, its tilt with it. Held as
/// BC5 (ADR-0269), its blue made from its red and green, it lights as it does as RGBA8.
#[test]
fn golden_model_a_normal_map_tilts_the_same_way_mirrored_and_from_behind() {
    let Some(mut opened) = open() else {
        return;
    };
    let plane = Shape::Plane
        .model(Material {
            base_color: [0.5, 0.5, 0.5, 1.0],
            roughness: 0.9,
            double_sided: true,
            ..Material::default()
        })
        .expect("the plane builds");
    // A plane whose every texel has one tangent-space normal, `green` its y.
    let mapped_as = |green: u8, compress: bool| {
        let rgba: Vec<u8> = (0..16).flat_map(|_| [128u8, green, 184, 255]).collect();
        let mut normals = ModelTexture::new(4, 4, rgba, TextureColor::Linear).expect("a texture");
        if compress {
            assert!(normals.compress(TextureUse::Normal));
        }
        Model::new(
            plane.primitives().to_vec(),
            vec![Material {
                normal_texture: Some(TextureRef::new(0)),
                ..plane.materials()[0].clone()
            }],
            vec![normals],
        )
        .expect("the plane builds")
    };
    let mapped = |green: u8| mapped_as(green, false);
    // (0, 0.9, 0.44) tilts up the texture, toward the key light; (0, -0.9, 0.44) down.
    let (up, down) = (mapped(242), mapped(13));
    let luma = |shot: &Snapshot| {
        let p = rgb(shot, 80, 50);
        u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
    };
    let geometry = boxed(80.0, 50.0, 80.0);
    let mut mirrored = geometry;
    mirrored.flip_h = true;
    let compositor = &mut opened.compositor;
    let plain = luma(&draw(compositor, &up, geometry, None, Lighting::Studio));
    let away = luma(&draw(compositor, &down, geometry, None, Lighting::Studio));
    let flipped = luma(&draw(compositor, &up, mirrored, None, Lighting::Studio));
    assert!(plain > away + 150, "tilted up {plain} against down {away}");
    let bc5 = luma(&draw(
        compositor,
        &mapped_as(242, true),
        geometry,
        None,
        Lighting::Studio,
    ));
    assert!(
        plain.abs_diff(bc5) <= 6,
        "{plain} as RGBA8 against {bc5} as BC5"
    );
    assert!(
        plain.abs_diff(flipped) <= 6,
        "{plain} against {flipped} mirrored"
    );
    // Turned to show its back, the whole surface is turned over: a bump tilted up the
    // front tilts down at the back, so the back of `up` is lit like the front of `down`.
    let mut behind = geometry;
    behind.turn_deg = finite(180.0);
    let back_up = luma(&draw(compositor, &up, behind, None, Lighting::Studio));
    let back_down = luma(&draw(compositor, &down, behind, None, Lighting::Studio));
    assert!(
        back_up.abs_diff(away) <= 6,
        "back of up {back_up}, front of down {away}"
    );
    assert!(
        back_down.abs_diff(plain) <= 6,
        "back of down {back_down}, front of up {plain}"
    );
    // With no normal map the back of a flat plane is lit as its front is.
    let front = luma(&draw(compositor, &plane, geometry, None, Lighting::Studio));
    let back = luma(&draw(compositor, &plane, behind, None, Lighting::Studio));
    assert!(front.abs_diff(back) <= 6, "front {front}, back {back}");
}

/// Layers of different sizes each get a depth target of their own size: a pass's
/// attachments must match, so a smaller layer after a larger one still draws.
#[test]
fn a_model_draws_into_layers_of_different_sizes() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let model = compositor.upload_model(&coloured_cube()).expect("uploads");
    for (w, h) in [(WIDTH, HEIGHT), (WIDTH / 2, HEIGHT / 2), (HEIGHT, WIDTH)] {
        let layer = compositor.layer(w, h).expect("a layer");
        compositor
            .draw_model(
                &ModelDraw {
                    model: &model,
                    geometry: boxed(w as f32 / 2.0, h as f32 / 2.0, 30.0),
                    camera: None,
                    lighting: Lighting::Unlit,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the model draws");
        // A bad pass would surface as an uncaptured error on the next render.
        render(compositor, &[]);
    }
    let shot = draw(
        compositor,
        &coloured_cube(),
        boxed(80.0, 50.0, 40.0),
        None,
        Lighting::Unlit,
    );
    assert_near(rgb(&shot, 80, 50), FRONT, (80, 50));
}

/// A primitive bigger than one of the adapter's buffers is refused, not a wgpu panic.
#[test]
fn a_primitive_past_the_buffer_limit_is_refused() {
    let Some(mut opened) = open() else {
        return;
    };
    opened.compositor.cap_buffer_size(1024);
    let sphere = Shape::Sphere
        .model(Material::default())
        .expect("the sphere builds");
    assert!(matches!(
        opened.compositor.upload_model(&sphere),
        Err(crate::RenderError::Invalid { what: "model", .. })
    ));
}

/// A grey, rough sphere filling an 80 px box in the middle of the canvas.
fn grey_sphere() -> Model {
    Shape::Sphere
        .model(Material {
            base_color: [0.5, 0.5, 0.5, 1.0],
            roughness: 0.8,
            ..Material::default()
        })
        .expect("the sphere builds")
}

fn luma(p: [u8; 3]) -> u32 {
    u32::from(p[0]) + u32::from(p[1]) + u32::from(p[2])
}

fn point_light(position: [f64; 3], color: Color, intensity: f32) -> SceneLight {
    SceneLight {
        kind: LightKind::Point,
        position,
        aim: [0.0, 0.0, -1.0],
        color,
        intensity,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 0.2,
    }
}

fn ambient(intensity: f32) -> SceneLight {
    SceneLight {
        kind: LightKind::Ambient,
        intensity,
        ..point_light([0.0; 3], Color::WHITE, 1.0)
    }
}

/// Draws the grey sphere through the framing camera, so it lands on its 2D box, lit by
/// `lights`.
fn lit_sphere(compositor: &mut Compositor, lights: &[SceneLight]) -> Snapshot {
    draw_lit(
        compositor,
        &grey_sphere(),
        boxed(80.0, 50.0, 80.0),
        Some(SceneCamera::framing(canvas())),
        Lighting::Studio,
        Some(lights),
    )
}

/// ADR-0143 decision 3: scene lights replace the studio rig. A point light to the right
/// and in front lights the sphere's right side and leaves its left side dark; with no
/// light at all, a sphere that emits nothing is black.
#[test]
fn golden_model_a_point_light_lights_the_side_that_faces_it() {
    let Some(mut opened) = open() else {
        return;
    };
    let light = point_light([400.0, 50.0, 100.0], Color::WHITE, 3.0);
    let shot = lit_sphere(&mut opened.compositor, &[light]);
    let right = luma(rgb(&shot, 110, 50));
    let left = luma(rgb(&shot, 50, 50));
    assert!(right > 150, "the lit side reads {right}");
    assert!(left < 10, "the far side reads {left}");
    let dark = lit_sphere(&mut opened.compositor, &[]);
    assert_near(rgb(&dark, 80, 50), [0, 0, 0], (80, 50));
    assert_near(rgb(&dark, 110, 50), [0, 0, 0], (110, 50));
}

/// ADR-0143 decision 3: a light's colour tints what it lights.
#[test]
fn golden_model_a_light_colour_tints_the_model() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = point_light([80.0, 50.0, 400.0], Color::rgb(1.0, 0.0, 0.0), 3.0);
    let shot = lit_sphere(&mut opened.compositor, &[red]);
    let [r, g, b] = rgb(&shot, 80, 50);
    assert!(r > 120 && g < 8 && b < 8, "{:?}", [r, g, b]);
}

/// ADR-0143 decision 3: past its range a point light lights nothing, and inside it the
/// light fades with distance.
#[test]
fn golden_model_a_point_light_fades_to_nothing_at_its_range() {
    let Some(mut opened) = open() else {
        return;
    };
    let at = [80.0, 50.0, 400.0];
    let far = lit_sphere(
        &mut opened.compositor,
        &[SceneLight {
            range_px: 200.0,
            ..point_light(at, Color::WHITE, 3.0)
        }],
    );
    assert_near(rgb(&far, 80, 50), [0, 0, 0], (80, 50));
    let near = lit_sphere(
        &mut opened.compositor,
        &[SceneLight {
            range_px: 800.0,
            ..point_light(at, Color::WHITE, 3.0)
        }],
    );
    let unfaded = lit_sphere(
        &mut opened.compositor,
        &[point_light(at, Color::WHITE, 3.0)],
    );
    let (near, unfaded) = (luma(rgb(&near, 80, 50)), luma(rgb(&unfaded, 80, 50)));
    assert!(near > 30 && near + 30 < unfaded, "{near} against {unfaded}");
}

/// ADR-0143 decision 3: a spot light lights what is inside its cone and not what is
/// outside it, and a directional light lights from its aim.
#[test]
fn golden_model_a_spot_light_lights_only_inside_its_cone() {
    let Some(mut opened) = open() else {
        return;
    };
    let plane = Shape::Plane
        .model(Material {
            base_color: [0.6, 0.6, 0.6, 1.0],
            roughness: 1.0,
            double_sided: true,
            ..Material::default()
        })
        .expect("the plane builds");
    let mut wide = boxed(80.0, 50.0, 100.0);
    wide.size = Size::try_new(160.0, 100.0).expect("positive");
    wide.fit_mode = jstream_protocol::FitMode::Stretch;
    let spot = SceneLight {
        kind: LightKind::Spot,
        aim: [0.0, 0.0, -1.0],
        cone_deg: 20.0,
        softness: 0.0,
        ..point_light([80.0, 50.0, 200.0], Color::WHITE, 3.0)
    };
    let camera = Some(SceneCamera::framing(canvas()));
    let shot = draw_lit(
        &mut opened.compositor,
        &plane,
        wide,
        camera,
        Lighting::Studio,
        Some(&[spot]),
    );
    // tan(10°) · 200 ≈ 35 px: the middle is lit, a point 60 px off it is not.
    assert!(luma(rgb(&shot, 80, 50)) > 150, "{:?}", rgb(&shot, 80, 50));
    assert_near(rgb(&shot, 140, 50), [0, 0, 0], (140, 50));
    let sun = SceneLight {
        kind: LightKind::Directional,
        aim: [0.0, 0.0, -1.0],
        ..point_light([0.0; 3], Color::WHITE, 3.0)
    };
    let shot = draw_lit(
        &mut opened.compositor,
        &plane,
        wide,
        camera,
        Lighting::Studio,
        Some(&[sun]),
    );
    assert!(luma(rgb(&shot, 140, 50)) > 150, "{:?}", rgb(&shot, 140, 50));
    let away = SceneLight {
        aim: [0.0, 0.0, 1.0],
        ..sun
    };
    let shot = draw_lit(
        &mut opened.compositor,
        &plane,
        wide,
        camera,
        Lighting::Studio,
        Some(&[away]),
    );
    assert_near(rgb(&shot, 140, 50), [0, 0, 0], (140, 50));
}

/// ADR-0143 decision 3: ambient lights add up and scale the environment light, with no
/// direction of their own.
#[test]
fn golden_model_ambient_lights_add_up() {
    let Some(mut opened) = open() else {
        return;
    };
    let one = lit_sphere(&mut opened.compositor, &[ambient(1.0)]);
    let two = lit_sphere(&mut opened.compositor, &[ambient(1.0), ambient(1.0)]);
    let doubled = lit_sphere(&mut opened.compositor, &[ambient(2.0)]);
    assert!(luma(rgb(&one, 80, 50)) > 30, "{:?}", rgb(&one, 80, 50));
    assert!(luma(rgb(&two, 80, 50)) > luma(rgb(&one, 80, 50)) + 20);
    assert_near(rgb(&two, 80, 50), rgb(&doubled, 80, 50), (80, 50));
}

/// ADR-0143 decision 3: only the first [`MAX_SCENE_LIGHTS`] lights shade a model, and a
/// light at zero intensity (an item faded out) still takes its slot, so the ninth stays
/// off while one of the first eight fades. Ambient lights take no slot, and a light with
/// a non-finite value lights nothing.
#[test]
fn golden_model_lights_past_the_limit_are_ignored() {
    let Some(mut opened) = open() else {
        return;
    };
    let off = point_light([400.0, 50.0, 100.0], Color::WHITE, 0.0);
    let on = point_light([400.0, 50.0, 100.0], Color::WHITE, 3.0);
    for first in [off, ambient(0.0)] {
        let mut lights = vec![first; MAX_SCENE_LIGHTS];
        lights.push(on);
        let shot = lit_sphere(&mut opened.compositor, &lights);
        let lit = luma(rgb(&shot, 110, 50));
        if first.kind == LightKind::Ambient {
            assert!(lit > 150, "ambient lights take no slot: {lit}");
        } else {
            assert!(lit < 10, "the ninth stays off: {lit}");
        }
    }
    let broken = [
        SceneLight {
            position: [f64::NAN, 50.0, 100.0],
            ..on
        },
        SceneLight {
            intensity: f32::INFINITY,
            ..on
        },
        SceneLight {
            range_px: f32::NAN,
            ..on
        },
    ];
    for light in broken {
        let shot = lit_sphere(&mut opened.compositor, &[light]);
        assert_near(rgb(&shot, 110, 50), [0, 0, 0], (110, 50));
    }
}

/// ADR-0143 decision 3: lights belong to a 3D scene. Without a camera, and for an unlit
/// model, they are ignored.
#[test]
fn golden_model_lights_are_ignored_without_a_camera_or_unlit() {
    let Some(mut opened) = open() else {
        return;
    };
    let geometry = boxed(80.0, 50.0, 80.0);
    let lights = [point_light([400.0, 50.0, 100.0], Color::WHITE, 3.0)];
    for lighting in [Lighting::Studio, Lighting::Unlit] {
        let plain = draw(
            &mut opened.compositor,
            &grey_sphere(),
            geometry,
            None,
            lighting,
        );
        let with = draw_lit(
            &mut opened.compositor,
            &grey_sphere(),
            geometry,
            None,
            lighting,
            Some(&lights),
        );
        assert_eq!(rgb(&plain, 65, 35), rgb(&with, 65, 35), "{lighting:?}");
    }
    let camera = Some(SceneCamera::framing(canvas()));
    let unlit = draw_lit(
        &mut opened.compositor,
        &grey_sphere(),
        geometry,
        camera,
        Lighting::Unlit,
        Some(&lights),
    );
    assert_near(rgb(&unlit, 50, 50), [188, 188, 188], (50, 50));
}

/// ADR-0151 decision 3: a `scene`-lit wall behind a cube, lit by a directional light
/// from the left, is shadowed where the cube's shadow map puts the cube between it and
/// the light, and lit elsewhere and without the map; a card's map, drawn as the view
/// depth draws cards, shadows it the same way.
#[test]
fn golden_model_a_shadow_map_shadows_a_scene_lit_model() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let white = |shape: Shape| {
        shape
            .model(Material {
                base_color: [1.0; 4],
                roughness: 1.0,
                ..Material::default()
            })
            .expect("the shape builds")
    };
    let wall = compositor
        .upload_model(&white(Shape::Plane))
        .expect("uploads");
    let cube = compositor
        .upload_model(&white(Shape::Cube))
        .expect("uploads");
    let mut wall_at = boxed(80.0, 50.0, 200.0);
    wall_at.fit_mode = jstream_protocol::FitMode::Stretch;
    wall_at.depth_px = finite(-60.0);
    let cube_at = boxed(60.0, 50.0, 20.0);
    // Shining right and into the scene at 45°: the cube's shadow falls 60 px to its
    // right on the wall, at x = 120 there, which the camera sees nearer the centre, at
    // about x = 105, since the wall is behind the canvas plane.
    let aim = [1.0f64, 0.0, -1.0].map(|c| c / 2f64.sqrt());
    let light = SceneLight {
        kind: LightKind::Directional,
        position: [0.0; 3],
        aim,
        color: Color::rgb(1.0, 1.0, 1.0),
        intensity: 2.0,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 0.0,
    };
    let lights = [light];
    let centre = [80.0f32, 50.0, -30.0];
    let from = [0, 1, 2].map(|i| centre[i] - aim[i] as f32 * 600.0);
    let light_camera = SceneCamera {
        position: Vec3::new(from[0], from[1], from[2]).expect("finite"),
        target: Vec3::new(centre[0], centre[1], centre[2]).expect("finite"),
        fov_deg: finite(30.0),
        roll_deg: Finite32::ZERO,
        depth_sort: false,
        focus_px: None,
        blur_px: Finite32::ZERO,
        autofocus: false,
        fixed_aperture: false,
    };
    let map = compositor.depth_layer(256, 256).expect("a map");
    let clear = Scene {
        canvas: FrameSize::new(256, 256).expect("non-zero"),
        background: Color::rgb(0.0, 0.0, 0.0),
        items: &[],
    };
    compositor
        .render_view_depth(&clear, &map)
        .expect("the map clears");
    compositor
        .draw_model_depth(
            &ModelDraw {
                model: &cube,
                geometry: cube_at,
                camera: Some(light_camera),
                lighting: Lighting::Scene,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &map,
        )
        .expect("the cube casts");
    let card = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let card_map = compositor.depth_layer(256, 256).expect("a map");
    let mut card_at = boxed(60.0, 50.0, 20.0);
    card_at.fit_mode = jstream_protocol::FitMode::Stretch;
    let cards = [Item {
        camera: Some(light_camera),
        ..crate::tests::item(&card, Placement::Geometry(card_at), Crop::NONE, 1.0)
    }];
    compositor
        .render_view_depth(
            &Scene {
                canvas: FrameSize::new(256, 256).expect("non-zero"),
                background: Color::rgb(0.0, 0.0, 0.0),
                items: &cards,
            },
            &card_map,
        )
        .expect("the card casts");
    let card_shadows = [super::ShadowMap {
        light: 0,
        image: &card_map,
        camera: light_camera,
        softness: 0.0,
    }];
    let shadows = [super::ShadowMap {
        light: 0,
        image: &map,
        camera: light_camera,
        softness: 0.0,
    }];
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let mut shot = |shadows: &[super::ShadowMap<'_>]| {
        compositor
            .draw_model(
                &ModelDraw {
                    model: &wall,
                    geometry: wall_at,
                    camera: Some(camera),
                    lighting: Lighting::Scene,
                    lights: Some(&lights),
                    shadows,
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the wall draws");
        let items = [Item {
            camera: Some(camera),
            ..crate::tests::item(&layer, Placement::Layer(wall_at), Crop::NONE, 1.0)
        }];
        render(compositor, &items)
    };
    let lit = shot(&[]);
    let shadowed = shot(&shadows);
    let carded = shot(&card_shadows);
    let luma = |p: [u8; 3]| p.iter().map(|&c| u32::from(c)).sum::<u32>();
    let (open_lit, open_shadowed) = (luma(rgb(&lit, 20, 50)), luma(rgb(&shadowed, 20, 50)));
    let (under_lit, under) = (luma(rgb(&lit, 105, 50)), luma(rgb(&shadowed, 105, 50)));
    assert!(under_lit > 150, "the wall is lit: {under_lit}");
    assert!(
        open_lit.abs_diff(open_shadowed) <= 6,
        "out of the shadow nothing changes: {open_lit} against {open_shadowed}"
    );
    assert!(
        under + 100 < under_lit,
        "the cube's shadow darkens the wall: {under} against {under_lit}"
    );
    let under_card = luma(rgb(&carded, 105, 50));
    assert!(
        under_card + 100 < under_lit,
        "a card's shadow darkens the wall: {under_card} against {under_lit}"
    );
}

/// Draws the grey sphere as [`lit_sphere`] does, lit by `lights` and `environment`.
fn sky_sphere(
    compositor: &mut Compositor,
    lights: &[SceneLight],
    environment: super::Environment<'_>,
) -> Snapshot {
    let uploaded = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    let camera = Some(SceneCamera::framing(canvas()));
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera,
                lighting: Lighting::Scene,
                lights: Some(lights),
                shadows: &[],
                environment: Some(environment),
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    render(compositor, &items)
}

/// ADR-0151 decision 9: a scene's environment lights a scene-lit model on its own: a
/// blue sky over a black ground lights the sphere's top blue and leaves its underside
/// dark; a panorama red above and green below lights the top red and the bottom green;
/// an ambient light at 0 scales the sky to nothing.
#[test]
fn golden_model_an_environment_lights_a_model_from_its_sky() {
    let Some(mut opened) = open() else {
        return;
    };
    let black = Color {
        r: 0.0,
        g: 0.0,
        b: 0.0,
        a: 1.0,
    };
    let gradient = super::Environment {
        sky: Color {
            r: 0.0,
            g: 0.0,
            b: 1.0,
            a: 1.0,
        },
        horizon: black,
        ground: black,
        intensity: 2.0,
        turn_deg: 0.0,
        tilt_deg: 0.0,
        roll_deg: 0.0,
        image: None,
    };
    let shot = sky_sphere(&mut opened.compositor, &[], gradient);
    let (top, bottom) = (rgb(&shot, 80, 16), rgb(&shot, 80, 86));
    assert!(
        top[2] > 40 && top[2] > top[0] + 30,
        "the sky lights the top: {top:?}"
    );
    assert!(
        luma(bottom) < luma(top) / 2,
        "the ground leaves the bottom dark: {bottom:?}"
    );
    let dark = sky_sphere(&mut opened.compositor, &[ambient(0.0)], gradient);
    assert!(luma(rgb(&dark, 80, 16)) < 6, "{:?}", rgb(&dark, 80, 16));
    let mut rgba = Vec::new();
    for y in 0..4 {
        for _ in 0..8 {
            rgba.extend_from_slice(if y < 2 {
                &[255, 0, 0, 255]
            } else {
                &[0, 255, 0, 255]
            });
        }
    }
    let picture = opened
        .compositor
        .upload_rgba8(8, 4, &rgba)
        .expect("the panorama uploads");
    let panorama = super::Environment {
        image: Some(&picture),
        ..gradient
    };
    let shot = sky_sphere(&mut opened.compositor, &[], panorama);
    let (top, bottom) = (rgb(&shot, 80, 16), rgb(&shot, 80, 86));
    assert!(top[0] > top[1] + 30, "red above: {top:?}");
    assert!(bottom[1] > bottom[0] + 30, "green below: {bottom:?}");
}

/// A panorama imported as premultiplied sRGB code values, as a GPU-painted page is, is
/// decoded as an upload of the same colour is: a mid-grey code lights the model as dimly
/// as the uploaded grey, not as if its code value were linear light.
#[test]
fn golden_model_a_premultiplied_srgb_panorama_decodes_as_an_upload() {
    let Some(mut opened) = open() else {
        return;
    };
    let grey = super::Environment {
        sky: Color::WHITE,
        horizon: Color::WHITE,
        ground: Color::WHITE,
        intensity: 1.0,
        turn_deg: 0.0,
        tilt_deg: 0.0,
        roll_deg: 0.0,
        image: None,
    };
    let uploaded = opened
        .compositor
        .upload_rgba8(8, 4, &[128, 128, 128, 255].repeat(32))
        .expect("the panorama uploads");
    let texture = crate::tests::unorm_texture(&opened.compositor, 8, 4, [128, 128, 128, 255]);
    let painted = opened
        .compositor
        .import_premultiplied(texture, None)
        .expect("a Unorm texture imports premultiplied");
    let lit_by = |compositor: &mut Compositor, image| {
        let shot = sky_sphere(
            compositor,
            &[],
            super::Environment {
                image: Some(image),
                ..grey
            },
        );
        rgb(&shot, 80, 16)
    };
    let from_upload = lit_by(&mut opened.compositor, &uploaded);
    let from_page = lit_by(&mut opened.compositor, &painted);
    assert!(
        luma(from_upload) > 10,
        "the grey lights it: {from_upload:?}"
    );
    for c in 0..3 {
        assert!(
            from_upload[c].abs_diff(from_page[c]) <= 3,
            "{from_upload:?} vs {from_page:?}"
        );
    }
}

/// ADR-0170 decision 3: a rough surface blurs a panorama's bright points into soft
/// light, not one sharp copy per tap of its blur. A half-rough metal sphere under a
/// black sky scattered with single bright texels shows the stars as a smooth glow: no
/// two neighbouring pixels across its middle differ much, though the stars light it.
#[test]
fn golden_model_a_rough_surface_blurs_a_starry_sky_smoothly() {
    let Some(mut opened) = open() else {
        return;
    };
    let (width, height) = (256u32, 128u32);
    let mut rgba = vec![0u8; (width * height * 4) as usize];
    for y in (5..height).step_by(16) {
        for x in (3..width).step_by(16) {
            let at = ((y * width + x) * 4) as usize;
            rgba[at..at + 4].copy_from_slice(&[255, 255, 255, 255]);
        }
    }
    for at in (3..rgba.len()).step_by(4) {
        rgba[at] = 255;
    }
    let stars = opened
        .compositor
        .upload_rgba8(width, height, &rgba)
        .expect("the panorama uploads");
    let sphere = Shape::Sphere
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 1.0,
            roughness: 0.5,
            ..Material::default()
        })
        .expect("the sphere builds");
    let uploaded = opened
        .compositor
        .upload_model(&sphere)
        .expect("the model uploads");
    let layer = opened.compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    let camera = Some(SceneCamera::framing(canvas()));
    let environment = super::Environment {
        sky: Color::WHITE,
        horizon: Color::WHITE,
        ground: Color::WHITE,
        intensity: 16.0,
        turn_deg: 0.0,
        tilt_deg: 0.0,
        roll_deg: 0.0,
        image: Some(&stars),
    };
    opened
        .compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera,
                lighting: Lighting::Scene,
                lights: Some(&[]),
                shadows: &[],
                environment: Some(environment),
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    let shot = render(&mut opened.compositor, &items);
    let row: Vec<u32> = (56..104).map(|x| luma(rgb(&shot, x, 50))).collect();
    let jump = row
        .windows(2)
        .map(|pair| pair[0].abs_diff(pair[1]))
        .max()
        .unwrap_or(0);
    let lit = row.iter().sum::<u32>() / row.len() as u32;
    assert!(lit > 6, "the stars light the sphere: {row:?}");
    assert!(
        jump < 24,
        "the stars blur smoothly: a jump of {jump} in {row:?}"
    );
}

/// ADR-0151 decision 4: a model cut at a floor draws nothing at or below it, in its
/// picture or its view depth, so a scene drawn mirrored in its floor shows only what
/// stands above it. The cube spans y 30 to 70; a floor at 50 keeps its upper half.
#[test]
fn golden_model_a_floor_cuts_what_is_below_it() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let uploaded = compositor
        .upload_model(&coloured_cube())
        .expect("the model uploads");
    let camera = SceneCamera::framing(canvas());
    let draw = ModelDraw {
        model: &uploaded,
        geometry: boxed(80.0, 50.0, 40.0),
        camera: Some(camera),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: Some(50.0),
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(&draw, &layer)
        .expect("the model draws");
    let items = [Item {
        camera: Some(camera),
        ..crate::tests::item(&layer, Placement::Layer(draw.geometry), Crop::NONE, 1.0)
    }];
    let shot = render(compositor, &items);
    assert_near(rgb(&shot, 80, 40), FRONT, (80, 40));
    assert_near(rgb(&shot, 80, 60), [0, 0, 0], (80, 60));
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model_depth(&draw, &depth)
        .expect("the depth draws");
    let read = |compositor: &mut Compositor| {
        let items = [crate::tests::item(
            &depth,
            Placement::IDENTITY,
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let seen = read(compositor);
    assert!(rgb(&seen, 80, 40)[0] > 0, "the upper half has depth");
    assert_eq!(rgb(&seen, 80, 60)[0], 0, "the lower half has none");
}

/// ADR-0263 decision 5: a shared pass's scene depth holds a fully drawn model's opaque
/// primitives, so the view depth draws only its blended ones. The left half of this
/// model is opaque and the right half blended at alpha 0.8.
#[test]
fn a_blended_depth_draw_leaves_out_the_opaque_primitives() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let half = |alpha_mode: AlphaMode, shift: f32, material: usize| {
        let plane = Shape::Plane
            .model(Material {
                unlit: true,
                alpha_mode,
                ..Material::default()
            })
            .expect("the plane builds");
        let mut primitive = plane.primitives()[0].clone();
        for vertex in &mut primitive.vertices {
            vertex.position[0] = vertex.position[0] * 0.5 + shift;
        }
        primitive.material = material;
        primitive
    };
    let material = |alpha_mode: AlphaMode, alpha: f32| Material {
        base_color: [1.0, 1.0, 1.0, alpha],
        unlit: true,
        alpha_mode,
        ..Material::default()
    };
    let model = Model::new(
        vec![
            half(AlphaMode::Opaque, -0.25, 0),
            half(AlphaMode::Blend, 0.25, 1),
        ],
        vec![
            material(AlphaMode::Opaque, 1.0),
            material(AlphaMode::Blend, 0.8),
        ],
        vec![],
    )
    .expect("the model builds");
    let uploaded = compositor.upload_model(&model).expect("the model uploads");
    assert!(uploaded.has_blended());
    let draw = ModelDraw {
        model: &uploaded,
        geometry: boxed(80.0, 50.0, 60.0),
        camera: Some(SceneCamera::framing(canvas())),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let mut depth_at = |blended_only: bool| {
        let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
        let empty = Scene {
            canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
            background: Color::TRANSPARENT,
            items: &[],
        };
        compositor
            .render_view_depth(&empty, &depth)
            .expect("the depth is emptied");
        if blended_only {
            compositor.draw_model_blended_depth(&draw, &depth)
        } else {
            compositor.draw_model_depth(&draw, &depth)
        }
        .expect("the depth draws");
        let items = [crate::tests::item(
            &depth,
            Placement::IDENTITY,
            Crop::NONE,
            1.0,
        )];
        let seen = render(compositor, &items);
        (rgb(&seen, 65, 50)[0], rgb(&seen, 95, 50)[0])
    };
    let (opaque, blended) = depth_at(false);
    assert!(opaque > 0 && blended > 0, "both halves have depth");
    let (opaque, blended) = depth_at(true);
    assert_eq!(opaque, 0, "the opaque half is left to the scene depth");
    assert!(blended > 0, "the blended half is drawn");
    let whole = compositor
        .upload_model(&unlit_shape(Shape::Cube, [1.0; 4], false))
        .expect("the model uploads");
    assert!(!whole.has_blended());
}

/// ADR-0151 decision 7: a rigged model is drawn where its pose places it. At rest its
/// one slot is the identity and the cube shows its front; posed half a turn about the
/// vertical, its back faces the viewer, lit the right way out, in the same box (a pose
/// never rescales it, since the box fits the rest pose).
#[test]
fn golden_model_a_pose_turns_a_rigged_model_on_the_gpu() {
    use jstream_media::model::rig::{Rest, Rig, RigNode, Slot};
    use std::sync::Arc;
    let Some(mut opened) = open() else {
        return;
    };
    let cube = coloured_cube();
    let mut primitive = cube.primitives()[0].clone();
    for v in &mut primitive.vertices {
        v.weights = [1.0, 0.0, 0.0, 0.0];
    }
    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let rig = Rig::new(
        vec![RigNode {
            parent: None,
            rest: Rest::Matrix(identity),
        }],
        vec![Slot {
            node: 0,
            inverse_bind: identity,
        }],
        vec![],
    )
    .expect("a rig");
    let rigged = Model::rigged(
        vec![primitive],
        cube.materials().to_vec(),
        vec![],
        Some(Arc::new(rig)),
    )
    .expect("the cube builds");
    let compositor = &mut opened.compositor;
    let uploaded = compositor.upload_model(&rigged).expect("the model uploads");
    let geometry = boxed(80.0, 50.0, 40.0);
    let shoot = |compositor: &mut Compositor| {
        let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_model(
                &ModelDraw {
                    model: &uploaded,
                    geometry,
                    camera: None,
                    lighting: Lighting::Studio,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the model draws");
        let items = [crate::tests::item(
            &layer,
            Placement::Layer(geometry),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let rest = shoot(compositor);
    assert_near(rgb(&rest, 80, 50), FRONT, (80, 50));
    let half_turn: [f32; 16] = [
        -1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, -1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    compositor.pose_model(&uploaded, &[half_turn]);
    let turned = shoot(compositor);
    for at in [(62, 32), (80, 50), (97, 67)] {
        assert_near(rgb(&turned, at.0, at.1), BACK, at);
    }
    let back = count(&turned, BACK);
    assert!(
        (1520..=1680).contains(&back),
        "{back} back pixels, want about 1600"
    );
    // A palette of another length is ignored.
    compositor.pose_model(&uploaded, &[identity_f32(), identity_f32()]);
    assert_near(rgb(&shoot(compositor), 80, 50), BACK, (80, 50));
    // One layer drawn again of the same pose is kept; of a new pose, drawn (ADR-0246).
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let draw = ModelDraw {
        model: &uploaded,
        geometry,
        camera: None,
        lighting: Lighting::Studio,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let draw_again = |compositor: &mut Compositor| {
        let was = layer.generation();
        compositor
            .draw_model(&draw, &layer)
            .expect("the model draws");
        layer.generation() != was
    };
    assert!(draw_again(compositor), "first drawn");
    compositor.pose_model(&uploaded, &[half_turn]);
    assert!(!draw_again(compositor), "the same pose written again");
    compositor.pose_model(&uploaded, &[identity_f32()]);
    assert!(draw_again(compositor), "a new pose");
}

/// ADR-0278: a primitive's morph targets are blended in on the GPU by the weights its
/// palette holds after its slots. A target that pulls the cube's every vertex halfway to
/// its middle across x and y leaves the front face its full size at weight 0 and a
/// quarter of it at weight 1, still in the middle.
#[test]
fn golden_model_morph_weights_reshape_a_rigged_model_on_the_gpu() {
    use jstream_media::model::Morph;
    use jstream_media::model::rig::{MorphWeights, Rest, Rig, RigNode, Slot};
    use std::sync::Arc;
    let Some(mut opened) = open() else {
        return;
    };
    let cube = coloured_cube();
    let mut primitive = cube.primitives()[0].clone();
    for v in &mut primitive.vertices {
        v.weights = [1.0, 0.0, 0.0, 0.0];
    }
    primitive.morph = Some(Morph {
        set: 0,
        targets: 1,
        deltas: primitive
            .vertices
            .iter()
            .map(|v| {
                [
                    [-0.5 * v.position[0], -0.5 * v.position[1], 0.0],
                    [0.0; 3],
                    [0.0; 3],
                ]
            })
            .collect(),
    });
    let identity = [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ];
    let rig = Rig::with_morphs(
        vec![RigNode {
            parent: None,
            rest: Rest::Matrix(identity),
        }],
        vec![Slot {
            node: 0,
            inverse_bind: identity,
        }],
        vec![MorphWeights {
            node: 0,
            rest: vec![0.0],
        }],
        vec![],
    )
    .expect("a rig");
    let rigged = Model::rigged(
        vec![primitive],
        cube.materials().to_vec(),
        vec![],
        Some(Arc::new(rig)),
    )
    .expect("the cube builds");
    let compositor = &mut opened.compositor;
    let uploaded = compositor.upload_model(&rigged).expect("the model uploads");
    let geometry = boxed(80.0, 50.0, 40.0);
    let shoot = |compositor: &mut Compositor| {
        let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_model(
                &ModelDraw {
                    model: &uploaded,
                    geometry,
                    camera: None,
                    lighting: Lighting::Studio,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the model draws");
        let items = [crate::tests::item(
            &layer,
            Placement::Layer(geometry),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let rest = shoot(compositor);
    let full = count(&rest, FRONT);
    assert_near(rgb(&rest, 64, 34), FRONT, (64, 34));
    let mut weighed = [0.0f32; 16];
    weighed[0] = 1.0;
    compositor.pose_model(&uploaded, &[identity_f32(), weighed]);
    let shrunk = shoot(compositor);
    let quarter = count(&shrunk, FRONT);
    assert_near(rgb(&shrunk, 80, 50), FRONT, (80, 50));
    assert!(
        rgb(&shrunk, 64, 34) != FRONT,
        "the corner is left once the face shrinks"
    );
    assert!(
        quarter * 5 > full && quarter * 3 < full,
        "{quarter} front pixels of {full}, want about a quarter"
    );
}

fn identity_f32() -> [f32; 16] {
    [
        1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 0.0, 0.0, 1.0,
    ]
}

/// Draws `uploaded` unlit, flat at the middle of the canvas, with `materials`' drives,
/// and reads back the middle pixel.
fn driven_middle(
    compositor: &mut Compositor,
    uploaded: &super::GpuModel,
    materials: &[super::MaterialDrive<'_>],
) -> [u8; 3] {
    let geometry = boxed(80.0, 50.0, 80.0);
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(
            &ModelDraw {
                model: uploaded,
                geometry,
                camera: None,
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials,
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Layer(geometry),
        Crop::NONE,
        1.0,
    )];
    rgb(&render(compositor, &items), 80, 50)
}

/// ADR-0171 decision 4: a draw changes the materials it names, by name or all of them,
/// lightening the base colour and scaling the glow, and the next draw that doesn't
/// drive them shows them as the file has them.
#[test]
fn golden_model_a_draw_drives_its_materials_by_name_and_only_for_itself() {
    let Some(mut opened) = open() else {
        return;
    };
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let panel = Material {
        name: "panel".into(),
        base_color: [0.05, 0.05, 0.05, 1.0],
        emissive: [0.2, 0.0, 0.0],
        unlit: true,
        ..plane.materials()[0].clone()
    };
    let model =
        Model::new(plane.primitives().to_vec(), vec![panel], vec![]).expect("the plane builds");
    let compositor = &mut opened.compositor;
    let uploaded = compositor.upload_model(&model).expect("the model uploads");
    let rest = driven_middle(compositor, &uploaded, &[]);
    let lighter = super::MaterialDrive {
        material: Some("panel"),
        color: 0.5,
        ..super::MaterialDrive::default()
    };
    let lit = driven_middle(compositor, &uploaded, &[lighter]);
    assert!(
        lit.iter().zip(rest).all(|(l, r)| *l > r + 60),
        "lightened {lit:?} from {rest:?}"
    );
    // Another material's name changes nothing.
    let elsewhere = super::MaterialDrive {
        material: Some("trim"),
        ..lighter
    };
    assert_near(
        driven_middle(compositor, &uploaded, &[elsewhere]),
        rest,
        (80, 50),
    );
    // Every material, with no name: the glow at three times its strength.
    let glow = super::MaterialDrive {
        emissive_strength: 2.0,
        ..super::MaterialDrive::default()
    };
    let glowing = driven_middle(compositor, &uploaded, &[glow]);
    assert!(glowing[0] > rest[0] + 40, "glow {glowing:?} from {rest:?}");
    assert_near([glowing[1], glowing[2], 0], [rest[1], rest[2], 0], (80, 50));
    // Nothing stored: an undriven draw is as the file has it.
    assert_near(driven_middle(compositor, &uploaded, &[]), rest, (80, 50));
}

#[test]
fn a_material_drive_adds_within_ranges_and_nothing_when_it_adds_nothing() {
    let mut values = [0.0; super::MATERIAL_VALUES];
    values[..24].copy_from_slice(&[
        0.5, 0.5, 0.5, 1.0, 2.0, 1.0, 0.0, 0.0, 0.3, 0.6, 1.0, 1.0, 0.0, 0.0, 0.0, 0.0, 0.0, 0.0,
        0.0, 0.0, 1.0, 1.0, 0.0, 0.0,
    ]);
    assert_eq!(super::driven_values(&values, "a", &[]), None);
    let drive = |d: super::MaterialDrive<'static>| {
        super::driven_values(&values, "a", &[d]).expect("it drives")
    };
    let none = super::MaterialDrive::default();
    // Metalness and roughness add, within 0 and 1.
    let rough = drive(super::MaterialDrive {
        metallic: 0.5,
        roughness: -2.0,
        ..none
    });
    assert!(
        (rough[8] - 0.8).abs() < 1e-6 && rough[9] == 0.0,
        "{rough:?}"
    );
    // The glow keeps its brightness above 1 and is scaled, never past 64.
    let strong = drive(super::MaterialDrive {
        emissive_strength: 100.0,
        ..none
    });
    assert!((strong[4] - 128.0).abs() < 1e-3, "{strong:?}");
    let off = drive(super::MaterialDrive {
        emissive_strength: -1.0,
        ..none
    });
    assert_eq!(&off[4..7], &[0.0, 0.0, 0.0]);
    // A set strength replaces the multiplier, the last one wins, and drives then add to
    // it (ADR-0260): 0 turns the glow off, 3 triples it.
    let set = |to: f32| super::MaterialDrive {
        set_emissive_strength: Some(to),
        ..none
    };
    let unlit = drive(set(0.0));
    assert_eq!(&unlit[4..7], &[0.0, 0.0, 0.0]);
    let tripled = super::driven_values(
        &values,
        "a",
        &[
            set(9.0),
            set(2.0),
            super::MaterialDrive {
                emissive_strength: 1.0,
                ..none
            },
        ],
    )
    .expect("it drives");
    assert!((tripled[4] - 6.0).abs() < 1e-5, "{tripled:?}");
    assert!((drive(set(1000.0))[4] - 128.0).abs() < 1e-3);
    // Black is as dark as a colour goes, and alpha stays.
    let dark = drive(super::MaterialDrive {
        color: -1.0,
        ..none
    });
    assert_eq!(&dark[0..4], &[0.0, 0.0, 0.0, 1.0]);
    // A drive for another material adds nothing.
    let other = super::MaterialDrive {
        material: Some("b"),
        color: 1.0,
        ..none
    };
    assert_eq!(super::driven_values(&values, "a", &[other]), None);
    // A set colour replaces the base colour in linear, before a drive adds to it, and a
    // set glow keeps the glow's brightness (ADR-0171 decision 5).
    let red = drive(super::MaterialDrive {
        set_color: Some([1.0, 0.0, 0.0]),
        ..none
    });
    assert_eq!(&red[0..4], &[1.0, 0.0, 0.0, 1.0]);
    let pink = drive(super::MaterialDrive {
        set_color: Some([1.0, 0.0, 0.0]),
        color: 0.5,
        ..none
    });
    assert!(pink[1] > 0.0 && pink[0] == 1.0, "{pink:?}");
    let green = drive(super::MaterialDrive {
        set_emissive: Some([0.0, 1.0, 0.0]),
        ..none
    });
    assert!(
        (green[5] - 2.0).abs() < 1e-3 && green[4] == 0.0 && green[6] == 0.0,
        "{green:?}"
    );
}

/// A framing camera (ADR-0094 decision 3) with depth of field focused `focus_px` along
/// its axis and `blur_px` far blur (ADR-0108).
fn focused_camera(focus_px: f32, blur_px: f32) -> SceneCamera {
    SceneCamera {
        focus_px: Finite32::new(focus_px),
        blur_px: finite(blur_px),
        ..SceneCamera::framing(canvas())
    }
}

/// The framing camera's distance to the canvas plane: its focal length in pixels.
fn framing_distance() -> f32 {
    SceneCamera::framing(canvas())
        .view(canvas())
        .expect("a view")
        .focal_px()
}

/// The red channel of row `y`.
fn red_row(shot: &Snapshot, y: u32) -> Vec<u8> {
    (0..WIDTH).map(|x| rgb(shot, x, y)[0]).collect()
}

/// One unlit model of two boxes, each `[centre, half size]` in model units with a colour:
/// cut from the built-in cube and moved.
fn two_boxes(boxes: [([f32; 3], [f32; 3], [u8; 3]); 2]) -> Model {
    let cube = Shape::Cube
        .model(Material {
            unlit: true,
            ..Material::default()
        })
        .expect("the cube builds");
    let primitives = boxes
        .iter()
        .map(|&(centre, half, colour)| {
            let mut primitive = cube.primitives()[0].clone();
            let linear = colour.map(|c| if c == 0 { 0.0 } else { 1.0 });
            for v in &mut primitive.vertices {
                // The built-in cube spans -0.5..0.5 on each axis.
                v.position = [0, 1, 2].map(|i| centre[i] + v.position[i] * 2.0 * half[i]);
                v.color = [linear[0], linear[1], linear[2], 1.0];
            }
            primitive
        })
        .collect();
    Model::new(primitives, cube.materials().to_vec(), vec![]).expect("the model builds")
}

/// The opaque primitives draw their depth first and are shaded where it is equal, so
/// the nearest shows whatever order they are in, and of two in one plane the first.
#[test]
fn golden_model_opaque_primitives_show_the_nearest_in_any_order_and_the_first_in_a_plane() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let geometry = boxed(80.0, 50.0, 60.0);
    let camera = Some(SceneCamera::framing(canvas()));
    let near = ([0.0, 0.0, 0.3], [0.5, 0.5, 0.01], [0, 0, 255]);
    let far = ([0.0, 0.0, -0.3], [1.0, 1.0, 0.01], [255, 0, 0]);
    let a = draw(
        compositor,
        &two_boxes([near, far]),
        geometry,
        camera,
        Lighting::Unlit,
    );
    let b = draw(
        compositor,
        &two_boxes([far, near]),
        geometry,
        camera,
        Lighting::Unlit,
    );
    assert_eq!(a.rgba(), b.rgba(), "the order of the primitives shows");
    assert_near(rgb(&a, 80, 50), [0, 0, 255], (80, 50));
    assert!(
        count(&a, [255, 0, 0]) > 500,
        "the far box shows around the near one"
    );
    // In one plane: the first primitive's colour, whole, not a mix of the two.
    let red = ([0.0, 0.0, 0.0], [1.0, 1.0, 0.01], [255, 0, 0]);
    let blue = ([0.0, 0.0, 0.0], [0.5, 0.5, 0.01], [0, 0, 255]);
    let first_red = draw(
        compositor,
        &two_boxes([red, blue]),
        geometry,
        camera,
        Lighting::Unlit,
    );
    assert_near(rgb(&first_red, 80, 50), [255, 0, 0], (80, 50));
    let first_blue = draw(
        compositor,
        &two_boxes([blue, red]),
        geometry,
        camera,
        Lighting::Unlit,
    );
    assert_near(rgb(&first_blue, 80, 50), [0, 0, 255], (80, 50));
}

/// ADR-0165 decision 2: a model whose surfaces sit at the focus draws as it does with no
/// depth of field.
#[test]
fn golden_model_in_focus_draws_as_without_depth_of_field() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // A thin slab facing the camera on the canvas plane, where the framing camera's
    // distance is its focal length.
    let model = two_boxes([
        ([0.0, 0.0, 0.0], [1.0, 1.0, 0.01], [255, 0, 0]),
        ([0.0, 0.0, 0.0], [0.5, 0.5, 0.01], [0, 0, 255]),
    ]);
    let geometry = boxed(80.0, 50.0, 60.0);
    let plain = draw(
        compositor,
        &model,
        geometry,
        Some(SceneCamera::framing(canvas())),
        Lighting::Unlit,
    );
    let focused = draw(
        compositor,
        &model,
        geometry,
        Some(focused_camera(framing_distance(), 16.0)),
        Lighting::Unlit,
    );
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            assert_near(rgb(&focused, x, y), rgb(&plain, x, y), (x, y));
        }
    }
}

/// ADR-0165 decisions 1 and 2: a model far from the focus is soft. Its light is kept,
/// its silhouette spreads past where it was, and its edge ramps over several pixels.
#[test]
fn golden_model_out_of_focus_is_soft_and_keeps_its_light() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let model = two_boxes([
        ([0.0, 0.0, 0.0], [1.0, 1.0, 0.01], [255, 0, 0]),
        ([0.0, 0.0, 0.0], [0.1, 0.1, 0.01], [255, 0, 0]),
    ]);
    let geometry = boxed(80.0, 50.0, 40.0);
    let plain = draw(
        compositor,
        &model,
        geometry,
        Some(SceneCamera::framing(canvas())),
        Lighting::Unlit,
    );
    // Focused four times as far: the slab blurs by 16 * 3/4 = 12 px.
    let soft = draw(
        compositor,
        &model,
        geometry,
        Some(focused_camera(framing_distance() * 4.0, 16.0)),
        Lighting::Unlit,
    );
    let light = |shot: &Snapshot| -> f64 {
        (0..HEIGHT)
            .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
            .map(|(x, y)| {
                let c = f64::from(rgb(shot, x, y)[0]) / 255.0;
                // sRGB to linear, roughly: the light a pixel holds.
                c.powf(2.2)
            })
            .sum()
    };
    let (before, after) = (light(&plain), light(&soft));
    assert!(
        (after - before).abs() < before * 0.12,
        "light before {before}, after {after}"
    );
    let row = red_row(&plain, 50);
    let left = row
        .iter()
        .position(|&r| r > 128)
        .expect("the slab is drawn");
    let soft_row = red_row(&soft, 50);
    // The silhouette spreads outward: four pixels outside the sharp edge, some red.
    assert!(
        soft_row[left - 4] > 20,
        "outside the edge: {:?}",
        &soft_row[..left + 8]
    );
    // And the edge ramps: at least eight pixels between dark and full red.
    let ramp = soft_row[..80]
        .iter()
        .filter(|&&r| r > 10 && r < 245)
        .count();
    assert!(ramp >= 8, "row: {soft_row:?}");
    // The sharp draw's edge is one pixel.
    let sharp_ramp = row[..80].iter().filter(|&&r| r > 10 && r < 245).count();
    assert!(sharp_ramp <= 2, "row: {row:?}");
}

/// ADR-0165 decision 2, occlusion: within one model, a sharp near part keeps its edge
/// over a soft far part, and a soft near part spreads over a sharp far part.
#[test]
fn golden_model_a_near_part_blurs_over_a_far_one_but_never_the_reverse() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // A wide blue slab at the back, a small red block at the front, both one model. The
    // box fits the model's 2 units across into 80 px, so a unit is 40 px.
    let model = two_boxes([
        ([0.0, 0.0, -0.95], [1.0, 1.0, 0.05], [0, 0, 255]),
        ([0.0, 0.0, 0.95], [0.25, 0.25, 0.05], [255, 0, 0]),
    ]);
    let geometry = boxed(80.0, 50.0, 80.0);
    let f = framing_distance();
    let (near, far) = (f - 40.0, f + 36.0);
    let plain = draw(
        compositor,
        &model,
        geometry,
        Some(SceneCamera::framing(canvas())),
        Lighting::Unlit,
    );
    let row = red_row(&plain, 50);
    let edge = row
        .iter()
        .position(|&r| r > 128)
        .expect("the block is drawn");
    // Focused on the block: the slab is soft, the block's edge stays sharp, and no blue
    // runs into the block nor red out of it.
    let on_near = draw(
        compositor,
        &model,
        geometry,
        Some(focused_camera(near, 24.0)),
        Lighting::Unlit,
    );
    let inside = rgb(&on_near, edge as u32 + 1, 50);
    assert_near(inside, [255, 0, 0], (edge as u32 + 1, 50));
    let outside = rgb(&on_near, edge as u32 - 3, 50);
    assert!(
        outside[0] < 16,
        "red ran out of the sharp block: {outside:?}"
    );
    // Focused on the slab: the block spreads over it.
    let on_far = draw(
        compositor,
        &model,
        geometry,
        Some(focused_camera(far, 24.0)),
        Lighting::Unlit,
    );
    let outside = rgb(&on_far, edge as u32 - 3, 50);
    assert!(outside[0] > 40, "the soft block didn't spread: {outside:?}");
    // Past the block's blur, the in-focus slab is untouched. The blur's rim on this row
    // is at x = 54, and a wide blur's rim is soft by a few pixels (ADR-0193).
    assert_near(rgb(&on_far, 40, 20), rgb(&plain, 40, 20), (40, 20));
}
/// ADR-0165: one non-finite pixel in a model's layer (a NaN from a degenerate normal, or a
/// channel past the half-float range) stays one pixel. The gather spreads each pixel over
/// up to 48 others, and the smoothing and the resolve over more, so unchecked it would mark a whole disc of
/// a defocused model with black dots.
#[test]
fn golden_model_depth_of_field_keeps_a_non_finite_pixel_to_itself() {
    let Some(mut opened) = open() else {
        return;
    };
    let camera = focused_camera(framing_distance() * 4.0, 16.0);
    let view = camera.view(canvas()).expect("a view");
    let (cx, cy) = (WIDTH / 2, HEIGHT / 2);
    let colour = vec![[0.5, 0.5, 0.5, 1.0]; (WIDTH * HEIGHT) as usize];
    // Every pixel at the framing distance, 1 / w = 1: a circle of confusion of 48 px.
    let depth = vec![[1.0, 0.0, 0.0, 1.0]; (WIDTH * HEIGHT) as usize];
    let maker = opened.compositor.maker();
    let colour =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &colour).expect("the colour uploads");
    let depth =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &depth).expect("the depth uploads");
    // The centre texel becomes a half-float NaN in every channel.
    maker.gpu.queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: colour.texture(),
            mip_level: 0,
            origin: wgpu::Origin3d { x: cx, y: cy, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        &[0x00, 0x7e].repeat(4),
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(8),
            rows_per_image: Some(1),
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    let mut focus = crate::filter::VideoFilter::of(
        super::focus::KIND,
        Box::new(super::focus::ModelFocus::default()),
    );
    focus.set_depth(Some(crate::filter::ViewDepth {
        view: Some(view),
        ..crate::filter::ViewDepth::new(std::sync::Arc::new(depth), view.focal_px())
    }));
    let out = opened
        .compositor
        .apply_filter(&mut focus, &colour, crate::filter::FilterClock::default())
        .expect("the passes draw");
    let shot = crate::filter::testing::read(&mut opened, &out);
    let reference = rgb(&shot, 4, 4);
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            if (x, y) == (cx, cy) {
                continue;
            }
            let got = rgb(&shot, x, y);
            for c in 0..3 {
                assert!(
                    got[c].abs_diff(reference[c]) <= 24,
                    "pixel ({x}, {y}) is {got:?}, the even grey around it {reference:?}"
                );
            }
        }
    }
}

/// ADR-0193: the gather of what spreads wide is drawn at half the layer's size, and a
/// blur too slight for that size is still drawn at the layer's own. Stripes one pixel
/// wide, 0.6 px out of focus, are softened and still there.
#[test]
fn golden_model_depth_of_field_gathers_at_half_size_and_keeps_a_slight_blur_fine() {
    let Some(mut opened) = open() else {
        return;
    };
    // Every pixel at the framing distance, 1 / w = 1, and the focus four times as far:
    // a circle of confusion of three times the camera's blur.
    let camera = focused_camera(framing_distance() * 4.0, 0.2);
    let view = camera.view(canvas()).expect("a view");
    let colour: Vec<[f32; 4]> = (0..WIDTH * HEIGHT)
        .map(|at| {
            let v = if (at % WIDTH).is_multiple_of(2) {
                0.1
            } else {
                0.9
            };
            [v, v, v, 1.0]
        })
        .collect();
    let depth = vec![[1.0, 0.0, 0.0, 1.0]; (WIDTH * HEIGHT) as usize];
    let maker = opened.compositor.maker();
    let colour =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &colour).expect("the colour uploads");
    let depth =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &depth).expect("the depth uploads");
    let mut focus = crate::filter::VideoFilter::of(
        super::focus::KIND,
        Box::new(super::focus::ModelFocus::default()),
    );
    focus.set_depth(Some(crate::filter::ViewDepth {
        view: Some(view),
        ..crate::filter::ViewDepth::new(std::sync::Arc::new(depth), view.focal_px())
    }));
    let out = opened
        .compositor
        .apply_filter(&mut focus, &colour, crate::filter::FilterClock::default())
        .expect("the passes draw");
    // The scratch layers in the order the passes take them: tiles, reach, packed, then
    // the gathered layer and its smoothed copy.
    for gathered in &focus.scratch().kept()[3..5] {
        assert_eq!(
            (gathered.width(), gathered.height()),
            (WIDTH / 2, HEIGHT / 2)
        );
    }
    let sharp = crate::filter::testing::read(&mut opened, &colour);
    let shot = crate::filter::testing::read(&mut opened, &out);
    let contrast = |shot: &Snapshot| {
        i32::from(rgb(shot, WIDTH / 2 + 1, HEIGHT / 2)[0])
            - i32::from(rgb(shot, WIDTH / 2, HEIGHT / 2)[0])
    };
    let (before, after) = (contrast(&sharp), contrast(&shot));
    assert!(
        after > 12 && after < before - 40,
        "stripes {before} apart before, {after} after"
    );
}

/// ADR-0165, ADR-0287: a layer the model covers whole stays opaque out of focus, at its
/// edges too. The blurred layer of a scene's shared models is placed over the scene, so
/// a pixel left a percent short of opaque lets a bright backdrop, a sky's stars, speckle
/// a dark surface. A surface receding through blurs of 1 to 20 px, where the gather
/// spreads a pixel over only a few taps, and the frame's edge, where taps fall outside,
/// are where the passes ran short.
#[test]
fn golden_model_depth_of_field_leaves_a_covered_layer_opaque() {
    let Some(mut opened) = open() else {
        return;
    };
    // The focus four times the framing distance: a pixel at `1 / w` blurs by
    // 4 * |1 - 4 / w| px, from under one pixel at the left to 20 px at the right.
    let camera = focused_camera(framing_distance() * 4.0, 4.0);
    let view = camera.view(canvas()).expect("a view");
    let colour = vec![[0.02, 0.02, 0.02, 1.0]; (WIDTH * HEIGHT) as usize];
    let depth: Vec<[f32; 4]> = (0..WIDTH * HEIGHT)
        .map(|at| {
            let t = (at % WIDTH) as f32 / (WIDTH - 1) as f32;
            [0.2 + 1.3 * t, 0.0, 0.0, 1.0]
        })
        .collect();
    let maker = opened.compositor.maker();
    let colour =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &colour).expect("the colour uploads");
    let depth =
        crate::image::upload_unit_f16(&maker, WIDTH, HEIGHT, &depth).expect("the depth uploads");
    let mut focus = crate::filter::VideoFilter::of(
        super::focus::KIND,
        Box::new(super::focus::ModelFocus::default()),
    );
    focus.set_depth(Some(crate::filter::ViewDepth {
        view: Some(view),
        ..crate::filter::ViewDepth::new(std::sync::Arc::new(depth), view.focal_px())
    }));
    let out = opened
        .compositor
        .apply_filter(&mut focus, &colour, crate::filter::FilterClock::default())
        .expect("the passes draw");
    let shot = crate::filter::testing::read(&mut opened, &out);
    let short: Vec<(u32, u32, u8)> = (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter_map(|(x, y)| {
            let alpha = shot.pixel(x, y).expect("inside")[3];
            (alpha < 255).then_some((x, y, alpha))
        })
        .collect();
    assert!(
        short.is_empty(),
        "{} pixels short of opaque, first {:?}",
        short.len(),
        &short[..short.len().min(8)]
    );
}

/// Draws an unlit white plane with `texture` (ADR-0107 decision 5) and reads it back.
fn textured_plane(
    compositor: &mut Compositor,
    texture: Option<super::LiveTexture<'_>>,
) -> Snapshot {
    textured_plane_driven(compositor, texture, &[])
}

/// [`textured_plane`], its materials driven by `materials` (ADR-0171 decision 4).
fn textured_plane_driven(
    compositor: &mut Compositor,
    texture: Option<super::LiveTexture<'_>>,
    materials: &[super::MaterialDrive<'_>],
) -> Snapshot {
    let plane = Shape::Plane
        .model(Material {
            unlit: true,
            ..Material::default()
        })
        .expect("the plane builds");
    let uploaded = compositor.upload_model(&plane).expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera: None,
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                textures: texture.as_slice(),
                materials,
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Layer(geometry),
        Crop::NONE,
        1.0,
    )];
    render(compositor, &items)
}

/// A plane of `material` drawn with `lighting` and live textures `textures`.
fn material_plane(
    compositor: &mut Compositor,
    material: Material,
    lighting: Lighting,
    textures: &[super::LiveTexture<'_>],
) -> Snapshot {
    let plane = Shape::Plane.model(material).expect("the plane builds");
    let uploaded = compositor.upload_model(&plane).expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera: None,
                lighting,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                textures,
                materials: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Layer(geometry),
        Crop::NONE,
        1.0,
    )];
    render(compositor, &items)
}

/// An 8 × 8 picture of `top` over its top half and `bottom` under it.
fn halves(compositor: &mut Compositor, top: [u8; 4], bottom: [u8; 4]) -> Image {
    let rgba: Vec<u8> = (0..8)
        .flat_map(|y| (0..8).flat_map(move |_| if y < 4 { top } else { bottom }))
        .collect();
    compositor
        .upload_rgba8(8, 8, &rgba)
        .expect("the picture uploads")
}

/// ADR-0309: a live texture in place of the emissive map glows from the part, at full
/// strength on a material that doesn't glow, over a black base colour; and leaves the
/// base colour as it was.
#[test]
fn golden_model_a_live_emissive_map_glows() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let picture = halves(compositor, [255, 0, 0, 255], [0, 0, 255, 255]);
    let black = Material {
        base_color: [0.0, 0.0, 0.0, 1.0],
        unlit: true,
        ..Material::default()
    };
    let live = |map| super::LiveTexture {
        image: Some(&picture),
        on: None,
        region: None,
        map,
    };
    let glowing = material_plane(
        compositor,
        black.clone(),
        Lighting::Unlit,
        &[live(super::TextureMap::Emissive)],
    );
    assert_near(rgb(&glowing, 80, 30), [255, 0, 0], (80, 30));
    assert_near(rgb(&glowing, 80, 70), [0, 0, 255], (80, 70));
    let plain = material_plane(compositor, black, Lighting::Unlit, &[]);
    assert_near(rgb(&plain, 80, 30), [0, 0, 0], (80, 30));
}

/// ADR-0309: a live texture in place of the normal map is read as a normal map's image
/// holds it: a flat one (128, 128, 255) lights the part as no normal map does, and one
/// tilted shades it otherwise; a base colour picture and a normal map picture on the
/// same part each take their own map.
#[test]
fn golden_model_a_live_normal_map_shapes_the_light() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let grey = Material {
        base_color: [0.5, 0.5, 0.5, 1.0],
        roughness: 1.0,
        metallic: 0.0,
        ..Material::default()
    };
    let flat = halves(compositor, [128, 128, 255, 255], [128, 128, 255, 255]);
    let tilted = halves(compositor, [255, 128, 128, 255], [0, 128, 128, 255]);
    let normal = |image| super::LiveTexture {
        image: Some(image),
        on: None,
        region: None,
        map: super::TextureMap::Normal,
    };
    let bare = material_plane(compositor, grey.clone(), Lighting::Studio, &[]);
    let level = material_plane(compositor, grey.clone(), Lighting::Studio, &[normal(&flat)]);
    let shaped = material_plane(
        compositor,
        grey.clone(),
        Lighting::Studio,
        &[normal(&tilted)],
    );
    let (a, b) = (rgb(&bare, 80, 30), rgb(&level, 80, 30));
    assert!(
        a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 6),
        "a flat normal map lights as none does: {a:?} against {b:?}"
    );
    let (top, bottom) = (rgb(&shaped, 80, 30), rgb(&shaped, 80, 70));
    let sum = |c: [u8; 3]| c.iter().map(|v| u32::from(*v)).sum::<u32>();
    assert!(
        sum(top).abs_diff(sum(bottom)) > 30,
        "normals tilted apart shade apart: {top:?} against {bottom:?}"
    );
    // Both maps at once, each in its own place.
    let red = halves(compositor, [255, 0, 0, 255], [255, 0, 0, 255]);
    let both = material_plane(
        compositor,
        grey,
        Lighting::Studio,
        &[
            normal(&flat),
            super::LiveTexture {
                image: Some(&red),
                on: None,
                region: None,
                map: super::TextureMap::BaseColor,
            },
        ],
    );
    let [r, g, b] = rgb(&both, 80, 50);
    assert!(
        r > 2 * g.max(b) && r > 40,
        "red base colour: {:?}",
        [r, g, b]
    );
}

/// ADR-0107 decision 5: a live texture replaces the base colour of the material it
/// names, or of every material, and follows its picture as that changes; one for
/// another material leaves the model's own, and a picture that isn't there reads
/// transparent.
#[test]
fn golden_model_a_live_texture_replaces_the_base_colour() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // 8x8 texels: red over its top half, blue under it.
    let rgba: Vec<u8> = (0..8)
        .flat_map(|y| {
            (0..8).flat_map(move |_| {
                if y < 4 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
        })
        .collect();
    let picture = compositor
        .upload_rgba8(8, 8, &rgba)
        .expect("the picture uploads");
    let live = |on| super::LiveTexture {
        image: Some(&picture),
        on,
        region: None,
        map: super::TextureMap::BaseColor,
    };
    let shot = textured_plane(compositor, Some(live(None)));
    assert_near(rgb(&shot, 80, 30), [255, 0, 0], (80, 30));
    assert_near(rgb(&shot, 80, 70), [0, 0, 255], (80, 70));
    let named = textured_plane(compositor, Some(live(Some("shape"))));
    assert_near(rgb(&named, 80, 30), [255, 0, 0], (80, 30));
    let other = textured_plane(compositor, Some(live(Some("another"))));
    assert_near(rgb(&other, 80, 30), [255, 255, 255], (80, 30));
    let missing = textured_plane(
        compositor,
        Some(super::LiveTexture {
            image: None,
            on: None,
            region: None,
            map: super::TextureMap::BaseColor,
        }),
    );
    assert_near(rgb(&missing, 80, 50), [0, 0, 0], (80, 50));
    // A drive reaches a live-textured material too (ADR-0171 decision 4), and the next
    // draw that doesn't drive it shows the picture as it is.
    let dark = super::MaterialDrive {
        color: -1.0,
        ..super::MaterialDrive::default()
    };
    let driven = textured_plane_driven(compositor, Some(live(None)), &[dark]);
    assert_near(rgb(&driven, 80, 30), [0, 0, 0], (80, 30));
    let again = textured_plane(compositor, Some(live(None)));
    assert_near(rgb(&again, 80, 30), [255, 0, 0], (80, 30));
    // A layer drawn again: its mip chain is rebuilt, and the model shows the new picture.
    let layer = compositor.layer(16, 16).expect("a layer");
    for colour in [Color::rgb(0.0, 1.0, 0.0), Color::rgb(1.0, 0.0, 1.0)] {
        compositor
            .render_into(
                &Scene {
                    canvas: FrameSize::new(16, 16).expect("non-zero"),
                    background: colour,
                    items: &[],
                },
                &layer,
            )
            .expect("the layer draws");
        let shot = textured_plane(
            compositor,
            Some(super::LiveTexture {
                image: Some(&layer),
                on: None,
                region: None,
                map: super::TextureMap::BaseColor,
            }),
        );
        let want = if colour.g > 0.5 {
            [0, 255, 0]
        } else {
            [255, 0, 255]
        };
        assert_near(rgb(&shot, 80, 50), want, (80, 50));
    }
}

/// ADR-0250: a model takes several live textures, each on the parts it names by their
/// node's or mesh's name though they share one material, and one that names nothing on
/// the rest; each records the resolution its own parts need.
#[test]
fn a_model_shows_a_live_texture_on_each_part_it_names() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let plane = Shape::Plane
        .model(Material {
            unlit: true,
            ..Material::default()
        })
        .expect("the plane builds");
    // The plane's left and right halves, one material, named apart.
    let half = |shift: f32, name: &str| {
        let mut part = plane.primitives()[0].clone();
        for vertex in &mut part.vertices {
            vertex.position[0] = vertex.position[0] * 0.5 + shift;
        }
        part.names = vec![name.to_owned()];
        part
    };
    let model = Model::new(
        vec![half(-0.25, "left"), half(0.25, "right")],
        plane.materials().to_vec(),
        vec![],
    )
    .expect("the halves build");
    let uploaded = compositor.upload_model(&model).expect("the model uploads");
    let solid = |rgba: [u8; 4]| {
        let texels: Vec<u8> = (0..64).flat_map(|_| rgba).collect();
        compositor
            .upload_rgba8(8, 8, &texels)
            .expect("the picture uploads")
    };
    let (red, blue) = (solid([255, 0, 0, 255]), solid([0, 0, 255, 255]));
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    let textures = [
        super::LiveTexture {
            image: Some(&red),
            on: Some("right"),
            region: None,
            map: super::TextureMap::BaseColor,
        },
        super::LiveTexture {
            image: Some(&blue),
            on: None,
            region: None,
            map: super::TextureMap::BaseColor,
        },
    ];
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera: None,
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                textures: &textures,
                materials: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Layer(geometry),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &items);
    assert_near(rgb(&shot, 60, 50), [0, 0, 255], (60, 50));
    assert_near(rgb(&shot, 100, 50), [255, 0, 0], (100, 50));
    // Each half is 40 pixels wide for 8 texels: both need all of theirs.
    for picture in [&red, &blue] {
        let need = picture.take_need();
        assert!(need >= 1.0, "{need}");
    }
}

/// ADR-0250: a live texture with a region spans only that part of its parts' texture
/// coordinates: over the plane's lower half, its picture's top half shows above its
/// bottom half; and its need counts the picture spread over less.
#[test]
fn a_live_texture_spans_its_region() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // 8x8 texels: red over its top half, blue under it.
    let rgba: Vec<u8> = (0..8)
        .flat_map(|y| {
            (0..8).flat_map(move |_| {
                if y < 4 {
                    [255, 0, 0, 255]
                } else {
                    [0, 0, 255, 255]
                }
            })
        })
        .collect();
    let picture = compositor
        .upload_rgba8(8, 8, &rgba)
        .expect("the picture uploads");
    let shot = textured_plane(
        compositor,
        Some(super::LiveTexture {
            image: Some(&picture),
            on: None,
            region: Some([0.0, 0.5, 1.0, 0.5]),
            map: super::TextureMap::BaseColor,
        }),
    );
    // The plane spans rows 10 to 90: its lower half, rows 50 to 90, is the picture.
    assert_near(rgb(&shot, 80, 60), [255, 0, 0], (80, 60));
    assert_near(rgb(&shot, 80, 85), [0, 0, 255], (80, 85));
    let spread = picture.take_need();
    textured_plane(
        compositor,
        Some(super::LiveTexture {
            image: Some(&picture),
            on: None,
            region: None,
            map: super::TextureMap::BaseColor,
        }),
    );
    let whole = picture.take_need();
    assert!(spread < whole, "{spread} over its region, {whole} over all");
}

/// ADR-0249: a live texture's draw records how much of its picture's resolution the
/// model needs where it is drawn largest: a 512² picture over a unit plane drawn 80
/// pixels wide needs 80 of its 512 texels each way.
#[test]
fn a_live_texture_records_the_resolution_its_model_needs() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let rgba = vec![255u8; 512 * 512 * 4];
    let picture = compositor
        .upload_rgba8(512, 512, &rgba)
        .expect("the picture uploads");
    let _ = picture.take_need();
    textured_plane(
        compositor,
        Some(super::LiveTexture {
            image: Some(&picture),
            on: None,
            region: None,
            map: super::TextureMap::BaseColor,
        }),
    );
    let need = picture.take_need();
    assert!((need - 80.0 / 512.0).abs() < 0.01, "{need}");
}

/// ADR-0107 decision 5: a studio-lit mirror reflects its `reflection` picture in place
/// of the studio gradient, and an unlit model ignores it.
#[test]
fn golden_model_a_reflection_replaces_the_studio_environment() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mirror = Shape::Sphere
        .model(Material {
            metallic: 1.0,
            roughness: 0.05,
            ..Material::default()
        })
        .expect("the sphere builds");
    let uploaded = compositor.upload_model(&mirror).expect("the model uploads");
    let green = compositor
        .upload_rgba8(8, 4, &[0, 255, 0, 255].repeat(32))
        .expect("the panorama uploads");
    let geometry = boxed(80.0, 50.0, 80.0);
    let seen = |compositor: &mut Compositor, lighting, reflection| {
        let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_model(
                &ModelDraw {
                    model: &uploaded,
                    geometry,
                    camera: None,
                    lighting,
                    lights: None,
                    shadows: &[],
                    environment: None,
                    floor: None,
                    textures: &[],
                    materials: &[],
                    reflection,
                    probe: None,
                },
                &layer,
            )
            .expect("the model draws");
        let items = [crate::tests::item(
            &layer,
            Placement::Layer(geometry),
            Crop::NONE,
            1.0,
        )];
        rgb(&render(compositor, &items), 80, 50)
    };
    let studio = seen(compositor, Lighting::Studio, None);
    let reflecting = seen(compositor, Lighting::Studio, Some(&green));
    assert!(
        studio[0].abs_diff(studio[1]) < 30,
        "the studio gradient is grey: {studio:?}"
    );
    assert!(
        reflecting[1] > reflecting[0] + 60 && reflecting[1] > reflecting[2] + 60,
        "the mirror reflects green: {reflecting:?}"
    );
    let unlit = seen(compositor, Lighting::Unlit, Some(&green));
    assert_near(unlit, [255, 255, 255], (80, 50));
}

/// Draws a white mirror sphere as [`sky_sphere`] does, under a uniform grey sky, with
/// `probe` around it.
fn probed_sphere(compositor: &mut Compositor, probe: Option<super::ProbeLookup<'_>>) -> Snapshot {
    let mirror = Shape::Sphere
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 1.0,
            roughness: 0.05,
            ..Material::default()
        })
        .expect("the sphere builds");
    let uploaded = compositor.upload_model(&mirror).expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let geometry = boxed(80.0, 50.0, 80.0);
    let camera = Some(SceneCamera::framing(canvas()));
    let grey = Color {
        r: 0.5,
        g: 0.5,
        b: 0.5,
        a: 1.0,
    };
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera,
                lighting: Lighting::Scene,
                lights: Some(&[]),
                shadows: &[],
                environment: Some(super::Environment {
                    sky: grey,
                    horizon: grey,
                    ground: grey,
                    intensity: 1.0,
                    turn_deg: 0.0,
                    tilt_deg: 0.0,
                    roll_deg: 0.0,
                    image: None,
                }),
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    render(compositor, &items)
}

/// A panorama layer of one colour, as a probe's capture.
fn capture(compositor: &mut Compositor, rgba: [u8; 4]) -> crate::Image {
    let colour = crate::tests::solid(compositor, 8, 4, rgba);
    let items = [crate::tests::item(
        &colour,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let scene = Scene {
        canvas: FrameSize::new(8, 4).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &items,
    };
    compositor
        .render_image(&scene)
        .expect("the capture renders")
}

/// ADR-0170 decisions 3 and 5: a mirror inside a probe's box reflects the probe's
/// capture in place of the sky; outside every box, and where the capture saw nothing,
/// the sky shows as without one.
#[test]
fn golden_model_a_probe_replaces_the_environment_inside_its_box() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let red = capture(compositor, [255, 0, 0, 255]);
    let empty = capture(compositor, [0, 0, 0, 0]);
    let around = |image| super::ProbeLookup {
        image,
        centre: [80.0, 50.0, 0.0],
        half: [100_000.0; 3],
        fade: 1.0,
    };
    let sky = rgb(&probed_sphere(compositor, None), 80, 50);
    let inside = rgb(&probed_sphere(compositor, Some(around(&red))), 80, 50);
    assert!(
        inside[0] > inside[1] + 60 && inside[0] > inside[2] + 60,
        "the capture's red is reflected: {inside:?} (sky {sky:?})"
    );
    let far = super::ProbeLookup {
        centre: [1_000_000.0, 0.0, 0.0],
        half: [10.0; 3],
        ..around(&red)
    };
    assert_near(
        rgb(&probed_sphere(compositor, Some(far)), 80, 50),
        sky,
        (80, 50),
    );
    assert_near(
        rgb(&probed_sphere(compositor, Some(around(&empty))), 80, 50),
        sky,
        (80, 50),
    );
}

/// ADR-0107 decision 7: a card drawn after a model, but behind it, is hidden where the
/// model is nearer once the model's layer carries its depth; without the depth the card
/// is drawn over it, as before. Where the model isn't, the card shows either way.
#[test]
fn golden_model_a_card_behind_a_model_is_hidden_by_its_depth() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera {
        depth_sort: false,
        ..SceneCamera::framing(canvas())
    };
    let white = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    let mut geometry = boxed(80.0, 50.0, 30.0);
    geometry.depth_px = finite(40.0);
    let draw = ModelDraw {
        model: &cube,
        geometry,
        camera: Some(camera),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        textures: &[],
        reflection: None,
        probe: None,
        materials: &[],
    };
    compositor
        .draw_model(&draw, &layer)
        .expect("the model draws");
    compositor
        .render_view_depth(
            &Scene {
                canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
                background: Color::TRANSPARENT,
                items: &[],
            },
            &depth,
        )
        .expect("the depth clears");
    compositor
        .draw_model_depth(&draw, &depth)
        .expect("the model's depth draws");
    for with_depth in [false, true] {
        // The card is last in stacking order and the camera doesn't sort, so only the
        // model's depth can hide it.
        let items = [
            Item {
                camera: Some(camera),
                depth: with_depth.then_some(&depth),
                ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
            },
            Item {
                camera: Some(camera),
                ..crate::tests::item(
                    &white,
                    Placement::Geometry(boxed(80.0, 50.0, 90.0)),
                    Crop::NONE,
                    1.0,
                )
            },
        ];
        let shot = render(compositor, &items);
        let want = if with_depth { FRONT } else { [255, 255, 255] };
        assert_near(rgb(&shot, 80, 50), want, (80, 50));
        assert_near(rgb(&shot, 120, 50), [255, 255, 255], (120, 50));
    }
}

/// Every compositor on a device shares the pipelines made on it (`pipelines.rs`): a
/// second one, as each output start opens, compiles nothing the first compiled, and
/// draws a model and a sky as the first did, with its own layouts and bind groups.
#[test]
fn a_second_compositor_on_the_device_makes_no_pipeline_again() {
    let Some(mut opened) = open() else {
        return;
    };
    let camera = SceneCamera::framing(canvas());
    let shoot = |compositor: &mut Compositor| {
        let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        let sky = crate::sky::SkyDraw {
            environment: super::Environment {
                sky: Color::rgb(0.0, 0.0, 1.0),
                horizon: Color::rgb(1.0, 1.0, 1.0),
                ground: Color::rgb(0.0, 1.0, 0.0),
                intensity: 1.0,
                turn_deg: 0.0,
                tilt_deg: 0.0,
                roll_deg: 0.0,
                image: None,
            },
            camera,
            stars: 0.0,
            star_brightness: 1.0,
            opacity: 1.0,
            deep: crate::sky::DeepSky::NONE,
            warp: 0.0,
            travel: 0.0,
            dropping: 0.0,
            pictures: [None; crate::sky::MAX_SKY_PICTURES],
        };
        compositor.draw_sky(&sky, &layer).expect("the sky draws");
        let sky = render(
            compositor,
            &[crate::tests::item(
                &layer,
                Placement::Legacy(crate::LegacyTransform::IDENTITY),
                Crop::NONE,
                1.0,
            )],
        );
        let cube = draw(
            compositor,
            &coloured_cube(),
            boxed(80.0, 50.0, 40.0),
            Some(camera),
            Lighting::Studio,
        );
        (sky, cube)
    };
    let first = shoot(&mut opened.compositor);
    let made = opened.compositor.pipelines_made();
    assert!(made > 0, "the first compositor made its pipelines");
    let mut other = opened.compositor.sibling();
    let second = shoot(&mut other);
    assert_eq!(
        opened.compositor.pipelines_made(),
        made,
        "the second compositor found every pipeline made"
    );
    assert_eq!(first.0.rgba(), second.0.rgba(), "the same sky");
    assert_eq!(first.1.rgba(), second.1.rgba(), "the same cube");
    assert!(count(&first.1, FRONT) > 100, "the cube shows");
}

/// An environment's axes undo its item's orientation in ADR-0022's order (ADR-0182): a
/// direction the item's rotation takes `v` to reads the sky at `v`, and a turn alone
/// spins as the shaders spun it before.
#[test]
fn an_environments_axes_undo_its_items_turn_tilt_and_roll() {
    let environment = |turn: f32, tilt: f32, roll: f32| super::Environment {
        sky: Color::TRANSPARENT,
        horizon: Color::TRANSPARENT,
        ground: Color::TRANSPARENT,
        intensity: 1.0,
        turn_deg: turn,
        tilt_deg: tilt,
        roll_deg: roll,
        image: None,
    };
    // ADR-0022's rotation of `v` by `[rotation, turn, tilt]`: about z, then y, then x.
    let rotate = |[rotation, turn, tilt]: [f32; 3], [x, y, z]: [f64; 3]| {
        let rad = |d: f32| f64::from(d).to_radians();
        let (s, c) = rad(rotation).sin_cos();
        let (x, y) = (x * c - y * s, x * s + y * c);
        let (s, c) = rad(turn).sin_cos();
        let (x, z) = (x * c + z * s, -x * s + z * c);
        let (s, c) = rad(tilt).sin_cos();
        let (y, z) = (y * c - z * s, y * s + z * c);
        [x, y, z]
    };
    let close = |a: [f32; 3], b: [f64; 3]| {
        a.iter()
            .zip(b)
            .all(|(p, q)| (f64::from(*p) - q).abs() < 1e-5)
    };
    let v = [[0.3, -0.5, 0.8], [1.0, 0.0, 0.0], [0.0, 0.6, -0.8]];
    for angles in [
        [0.0, 0.0, 0.0],
        [30.0, 0.0, 0.0],
        [0.0, 25.0, 0.0],
        [0.0, 0.0, -40.0],
        [15.0, -70.0, 120.0],
    ] {
        let [roll, turn, tilt] = angles;
        let axes = environment(turn, tilt, roll).sky_axes(v.map(|w| rotate(angles, w)));
        for (got, want) in axes.iter().zip(v) {
            assert!(close(*got, want), "{angles:?}: {got:?} is not {want:?}");
        }
    }
    // A turn alone, as the shaders turned a direction before: (c x - s z, y, s x + c z).
    let (s, c) = 35.0_f64.to_radians().sin_cos();
    let [x, y, z] = [0.2, -0.4, -0.9];
    let spun = environment(35.0, 0.0, 0.0).sky_axes([[x, y, z]; 3])[0];
    assert!(close(spun, [c * x - s * z, y, s * x + c * z]), "{spun:?}");
}

/// `layer` placed 1:1 over nothing, read back: its alpha as it holds it.
fn read_layer(compositor: &mut Compositor, layer: &crate::Image) -> Snapshot {
    let items = [crate::tests::item(
        layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let scene = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &items,
    };
    compositor
        .render(&scene, true)
        .expect("the scene renders")
        .pixels()
        .expect("readback was requested")
        .clone()
}

/// ADR-0170 decision 4: a scene-lit model's surface buffer holds where it is, facing
/// the viewer at its centre, and marks its reflection replaceable; a studio-lit one
/// still covers the targets, so nothing behind it shows through, but marks nothing; the
/// nearer of two models wins wherever both are.
#[test]
fn a_models_surface_marks_where_a_reflection_may_be_replaced() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    // As the engine draws it: only a scene-lit model has the scene's lights.
    let at = |geometry, lighting| ModelDraw {
        model: &sphere,
        geometry,
        camera,
        lighting,
        lights: (lighting == Lighting::Scene).then_some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let targets = std::array::from_fn::<_, 3, _>(|n| {
        compositor
            .surface_layer(WIDTH, HEIGHT, n)
            .expect("a surface layer")
    });
    let surface = [&targets[0], &targets[1], &targets[2]];
    compositor.clear_surface(surface).expect("it clears");
    compositor
        .draw_model_surface(&at(boxed(80.0, 50.0, 60.0), Lighting::Scene), surface)
        .expect("the surface draws");
    let reflected = read_layer(compositor, &targets[0]);
    assert_eq!(
        reflected.pixel(80, 50).expect("inside")[3],
        255,
        "replaceable"
    );
    assert_eq!(
        reflected.pixel(2, 2).expect("inside")[3],
        0,
        "no model there"
    );
    // Its normal, folded onto the octahedron (ADR-0311), is (0, 0) facing the viewer,
    // with its 1 / w beside it.
    let normal = read_layer(compositor, &targets[0]);
    let centre = normal.pixel(80, 50).expect("inside");
    assert!(
        centre[0] < 40 && centre[1] < 40 && centre[2] > 0,
        "faces the viewer: {centre:?}"
    );

    // A studio-lit sphere in front of it covers it, and marks nothing.
    let mut front = boxed(80.0, 50.0, 30.0);
    front.depth_px = finite(40.0);
    compositor
        .draw_model_surface(&at(front, Lighting::Studio), surface)
        .expect("the surface draws");
    let reflected = read_layer(compositor, &targets[0]);
    assert_eq!(
        reflected.pixel(80, 50).expect("inside")[3],
        0,
        "the nearer wins"
    );
    assert_eq!(
        reflected.pixel(56, 50).expect("inside")[3],
        255,
        "the farther around it"
    );
    // Cleared, nothing is marked.
    compositor.clear_surface(surface).expect("it clears");
    let reflected = read_layer(compositor, &targets[0]);
    assert_eq!(reflected.pixel(80, 50).expect("inside")[3], 0, "cleared");
}

/// A model's surface drawn with its layer and merged into its scene's buffer is the
/// surface a second draw of it gives, and the nearer of two merged models wins
/// (ADR-0170 decision 4).
#[test]
fn a_surface_drawn_with_the_layer_merges_as_a_second_draw_would() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    let at = |geometry, lighting| ModelDraw {
        model: &sphere,
        geometry,
        camera,
        lighting,
        lights: (lighting == Lighting::Scene).then_some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let make = |compositor: &mut Compositor| {
        std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        })
    };
    let back = at(boxed(80.0, 50.0, 60.0), Lighting::Scene);
    let mut near = boxed(80.0, 50.0, 30.0);
    near.depth_px = finite(40.0);
    let front = at(near, Lighting::Studio);

    // Drawn a second time, each into the buffer.
    let redrawn = make(compositor);
    let redrawn = [&redrawn[0], &redrawn[1], &redrawn[2]];
    compositor.clear_surface(redrawn).expect("it clears");
    for draw in [&back, &front] {
        compositor
            .draw_model_surface(draw, redrawn)
            .expect("the surface draws");
    }

    // Drawn with their layers, then merged.
    let merged = make(compositor);
    let merged = [&merged[0], &merged[1], &merged[2]];
    let beside = [make(compositor), make(compositor)];
    let colour = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    for (draw, layers) in [&back, &front].into_iter().zip(&beside) {
        compositor
            .draw_model_with_surface(draw, &colour, [&layers[0], &layers[1], &layers[2]])
            .expect("the model draws");
    }
    compositor.clear_surface(merged).expect("it clears");
    for layers in &beside {
        compositor
            .merge_model_surface([&layers[0], &layers[1], &layers[2]], merged)
            .expect("it merges");
    }

    for n in 0..3 {
        let want = read_layer(compositor, redrawn[n]);
        let got = read_layer(compositor, merged[n]);
        for (x, y) in [(80, 50), (56, 50), (104, 50), (80, 30), (2, 2)] {
            let (a, b) = (
                want.pixel(x, y).expect("inside"),
                got.pixel(x, y).expect("inside"),
            );
            assert!(
                a.iter().zip(b).all(|(a, b)| a.abs_diff(b) <= 2),
                "layer {n} at ({x}, {y}): {a:?} redrawn, {b:?} merged"
            );
        }
    }
    let reflected = read_layer(compositor, merged[0]);
    assert_eq!(
        reflected.pixel(80, 50).expect("inside")[3],
        0,
        "the nearer wins"
    );
    assert_eq!(
        reflected.pixel(56, 50).expect("inside")[3],
        255,
        "the farther around it"
    );
}

/// A model's surface drawn on its own reads its live texture as its layer does: a white
/// metal sphere showing a red picture weighs its reflection by a red BRDF in both
/// (ADR-0170 decision 4, ADR-0107 decision 5).
#[test]
fn a_surface_reads_the_live_texture_its_layer_shows() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let metal = Shape::Sphere
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 1.0,
            roughness: 0.2,
            ..Material::default()
        })
        .expect("the sphere builds");
    let sphere = compositor.upload_model(&metal).expect("the model uploads");
    let red = compositor
        .upload_rgba8(8, 8, &[255, 0, 0, 255].repeat(64))
        .expect("the picture uploads");
    let lights = [ambient(1.0)];
    let draw = ModelDraw {
        model: &sphere,
        geometry: boxed(80.0, 50.0, 60.0),
        camera,
        lighting: Lighting::Scene,
        lights: Some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[super::LiveTexture {
            image: Some(&red),
            on: None,
            region: None,
            map: super::TextureMap::BaseColor,
        }],
        reflection: None,
        probe: None,
    };
    let make = |compositor: &mut Compositor| {
        std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        })
    };
    let alone = make(compositor);
    let alone = [&alone[0], &alone[1], &alone[2]];
    compositor.clear_surface(alone).expect("it clears");
    compositor
        .draw_model_surface(&draw, alone)
        .expect("the surface draws");
    let beside = make(compositor);
    let colour = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model_with_surface(&draw, &colour, [&beside[0], &beside[1], &beside[2]])
        .expect("the model draws");
    let alone = read_layer(compositor, alone[1])
        .pixel(80, 50)
        .expect("inside");
    let with = read_layer(compositor, &beside[1])
        .pixel(80, 50)
        .expect("inside");
    assert!(
        alone[0] > alone[1].saturating_add(40),
        "the BRDF of a red metal is red: {alone:?}"
    );
    assert!(
        alone.iter().zip(with).all(|(a, b)| a.abs_diff(b) <= 2),
        "drawn alone {alone:?}, with the layer {with:?}"
    );
}

/// [`draw`], into a layer `percent` of the canvas's width and of its height that stands
/// for the whole canvas (ADR-0197), placed over it.
fn draw_at(
    compositor: &mut Compositor,
    model: &Model,
    geometry: ItemGeometry,
    camera: Option<SceneCamera>,
    percent: u32,
) -> Snapshot {
    let uploaded = compositor.upload_model(model).expect("the model uploads");
    let mut layer = compositor
        .layer(WIDTH * percent / 100, HEIGHT * percent / 100)
        .expect("a layer");
    layer.set_extent(FrameSize::new(WIDTH, HEIGHT).expect("non-zero"));
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry,
                camera,
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    let items = [Item {
        camera,
        ..crate::tests::item(&layer, Placement::Layer(geometry), Crop::NONE, 1.0)
    }];
    render(compositor, &items)
}

/// ADR-0197: a model drawn into a layer with half the canvas's pixels each way, which
/// stands for the whole canvas, shows where it does at full size: the same inside, and
/// an edge within two pixels of the sharp one.
#[test]
fn golden_model_drawn_with_fewer_pixels_shows_in_the_same_place() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let model = two_boxes([
        ([0.0, 0.0, 0.0], [1.0, 1.0, 0.01], [255, 0, 0]),
        ([0.0, 0.0, 0.0], [0.1, 0.1, 0.01], [255, 0, 0]),
    ]);
    let geometry = boxed(80.0, 50.0, 40.0);
    let camera = Some(SceneCamera::framing(canvas()));
    let full = draw_at(compositor, &model, geometry, camera, 100);
    let plain = draw(compositor, &model, geometry, camera, Lighting::Unlit);
    assert_eq!(full.rgba(), plain.rgba(), "at 100 nothing changes");
    let half = draw_at(compositor, &model, geometry, camera, 50);
    let edges = |shot: &Snapshot| {
        let row = red_row(shot, 50);
        let left = row
            .iter()
            .position(|&r| r > 128)
            .expect("the slab is drawn");
        let right = row
            .iter()
            .rposition(|&r| r > 128)
            .expect("the slab is drawn");
        (left, right)
    };
    let (sharp, soft) = (edges(&full), edges(&half));
    assert!(
        sharp.0.abs_diff(soft.0) <= 2 && sharp.1.abs_diff(soft.1) <= 2,
        "edges at full size {sharp:?}, at half {soft:?}"
    );
    assert_near(rgb(&half, 80, 50), rgb(&full, 80, 50), (80, 50));
    assert_near(rgb(&half, 10, 10), [0, 0, 0], (10, 10));
}

/// ADR-0197 with ADR-0165: depth of field on a model drawn with half the pixels blurs
/// over as much of the picture as at full size, not twice as much.
#[test]
fn golden_model_drawn_with_fewer_pixels_is_as_soft_out_of_focus() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let model = two_boxes([
        ([0.0, 0.0, 0.0], [1.0, 1.0, 0.01], [255, 0, 0]),
        ([0.0, 0.0, 0.0], [0.1, 0.1, 0.01], [255, 0, 0]),
    ]);
    let geometry = boxed(80.0, 50.0, 40.0);
    // Focused four times as far: the slab blurs by 16 * 3/4 = 12 canvas pixels.
    let camera = Some(focused_camera(framing_distance() * 4.0, 16.0));
    let ramp = |shot: &Snapshot| {
        red_row(shot, 50)[..80]
            .iter()
            .filter(|&&r| r > 10 && r < 245)
            .count()
    };
    let full = ramp(&draw_at(compositor, &model, geometry, camera, 100));
    let half = ramp(&draw_at(compositor, &model, geometry, camera, 50));
    assert!(full >= 8, "the edge ramps at full size: {full} pixels");
    assert!(
        half.abs_diff(full) <= full / 3 + 2,
        "the edge ramps over {half} canvas pixels at half size, {full} at full"
    );
}

/// Pixels of `shot` that are neither the cube's front red nor the black around it: the
/// edge's blends.
fn blended_reds(shot: &Snapshot) -> usize {
    (0..HEIGHT)
        .flat_map(|y| (0..WIDTH).map(move |x| (x, y)))
        .filter(|&(x, y)| {
            let [r, g, b] = rgb(shot, x, y);
            (24..232).contains(&r) && g < 8 && b < 8
        })
        .count()
}

/// ADR-0242 decision 1: multisampled, a model's slanted edges are smoothed in its layer,
/// each edge texel the model's share of it, and its inside is drawn as without.
#[test]
fn golden_model_multisampling_smooths_a_slanted_edge() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut geometry = boxed(80.0, 50.0, 50.0);
    geometry.rotation_deg = finite(17.0);
    let cube = coloured_cube();
    assert_eq!(compositor.model_antialiasing(), 1, "a new compositor");
    let aliased = draw(compositor, &cube, geometry, None, Lighting::Studio);
    assert_eq!(compositor.set_model_antialiasing(4), 4);
    let smoothed = draw(compositor, &cube, geometry, None, Lighting::Studio);
    let (before, after) = (blended_reds(&aliased), blended_reds(&smoothed));
    assert!(before <= 4, "{before} blended edge pixels drawn aliased");
    // The box's edges are about 200 pixels long.
    assert!(
        after >= 100,
        "{after} blended edge pixels drawn with 4 samples"
    );
    assert_near(rgb(&smoothed, 80, 50), FRONT, (80, 50));
    assert_near(rgb(&smoothed, 4, 4), [0, 0, 0], (4, 4));
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    let again = draw(compositor, &cube, geometry, None, Lighting::Studio);
    assert_eq!(blended_reds(&again), before, "off again draws as before");
}

/// ADR-0242 decision 2: a count the device can't draw steps down to the most it can,
/// and none is less than one.
#[test]
fn a_sample_count_steps_down_to_one_the_device_draws() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    assert_eq!(compositor.set_model_antialiasing(0), 1);
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    // Every device draws four.
    assert_eq!(compositor.set_model_antialiasing(4), 4);
    assert!(matches!(compositor.set_model_antialiasing(3), 1 | 2));
    assert!(matches!(compositor.set_model_antialiasing(64), 4 | 8));
    assert!(matches!(compositor.model_antialiasing(), 4 | 8));
}

/// ADR-0242 decision 3: multisampled, a model's surface drawn with its layer holds what
/// it holds single-sampled inside the model, one sample of each texel resolved, not a
/// blend, and nothing where the model isn't.
#[test]
fn a_multisampled_surface_matches_the_single_sampled_one_inside() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    let draw = ModelDraw {
        model: &sphere,
        geometry: boxed(80.0, 50.0, 60.0),
        camera,
        lighting: Lighting::Scene,
        lights: Some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let mut drawn = Vec::new();
    for samples in [1, 4] {
        assert_eq!(compositor.set_model_antialiasing(samples), samples);
        let beside = std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        });
        let colour = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_model_with_surface(&draw, &colour, [&beside[0], &beside[1], &beside[2]])
            .expect("the model draws");
        drawn.push(beside.each_ref().map(|layer| read_layer(compositor, layer)));
    }
    for (n, (single, multi)) in drawn[0].iter().zip(&drawn[1]).enumerate() {
        for (x, y) in [(80, 50), (70, 45), (90, 58), (2, 2), (150, 90)] {
            let (one, four) = (
                single.pixel(x, y).expect("inside"),
                multi.pixel(x, y).expect("inside"),
            );
            assert!(
                one.iter().zip(four).all(|(a, b)| a.abs_diff(b) <= 2),
                "layer {n} at ({x}, {y}): {one:?} single-sampled, {four:?} with 4"
            );
        }
    }
}

/// A model's view depth read from its layer's own tested depth
/// (`Compositor::draw_model_and_depth`) is the one `draw_model_depth` draws into an
/// emptied depth layer: for a turned cube seen at a distance, and for a blended plane
/// at least half opaque, which the layer's pass tests but writes no depth for; drawn
/// single-sampled the same texel for texel, multisampled within a level inside (the
/// mean of its samples) and differing more only along edges, where a texel the model
/// covers under three quarters of holds none. Its box is the layer's.
#[test]
fn a_view_depth_read_from_the_layer_is_the_one_drawn_again() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let plane = Shape::Plane
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 0.75],
            alpha_mode: AlphaMode::Blend,
            unlit: true,
            ..Material::default()
        })
        .expect("the plane builds");
    let camera = SceneCamera::framing(canvas());
    let mut geometry = boxed(80.0, 50.0, 50.0);
    geometry.depth_px = finite(-150.0);
    geometry.turn_deg = finite(35.0);
    geometry.tilt_deg = finite(20.0);
    let empty = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    let read = |compositor: &mut Compositor, depth: &crate::Image| {
        let items = [crate::tests::item(
            depth,
            Placement::IDENTITY,
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    for (name, model) in [("cube", coloured_cube()), ("blended plane", plane)] {
        let uploaded = compositor.upload_model(&model).expect("the model uploads");
        let draw = ModelDraw {
            model: &uploaded,
            geometry,
            camera: Some(camera),
            lighting: Lighting::Unlit,
            lights: None,
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        };
        for samples in [1, 4] {
            let samples = compositor.set_model_antialiasing(samples);
            let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
            let drawn_again = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_model(&draw, &layer)
                .expect("the model draws");
            compositor
                .render_view_depth(&empty, &drawn_again)
                .expect("it clears");
            compositor
                .draw_model_depth(&draw, &drawn_again)
                .expect("the depth draws");
            let read_back = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_model_and_depth(&draw, &layer, None, &read_back)
                .expect("the model and its depth draw");
            assert_eq!(read_back.content(), layer.content(), "{name}: its box");
            let (want, got) = (read(compositor, &drawn_again), read(compositor, &read_back));
            let centre = rgb(&want, 80, 50);
            assert!(centre[0] > 40, "{name}: the depth is drawn: {centre:?}");
            // Multisampled, a texel holds the mean of its samples, its centre's depth on
            // a plane: a level apart at most.
            let near = rgb(&got, 80, 50)[0].abs_diff(centre[0]);
            assert!(
                near <= u8::from(samples > 1),
                "{name} at {samples}x: the centre, {centre:?} against {:?}",
                rgb(&got, 80, 50)
            );
            let mut differing = 0;
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let (a, b) = (rgb(&want, x, y)[0], rgb(&got, x, y)[0]);
                    if a.abs_diff(b) > 1 {
                        differing += 1;
                    }
                }
            }
            let allowed = if samples == 1 {
                0
            } else {
                2 * (WIDTH + HEIGHT)
            };
            assert!(
                differing <= allowed,
                "{name} at {samples}x: {differing} texels differ"
            );
        }
    }
}

/// A model's textures go up as the loader holds them where the device samples BC
/// textures (ADR-0269): an opaque colour texture as BC1, one with alpha as BC3, a linear
/// one too, a normal map as BC5, and one left uncompressed (whose sides aren't whole
/// blocks of 4, or that compression was off for) as RGBA8. A device without BC is given
/// them all decoded to RGBA8. A compressed texture draws as its texels: a plane of one
/// colour per quadrant reads each.
#[test]
fn golden_model_textures_go_up_as_the_loader_compressed_them() {
    let Some(mut opened) = open() else {
        return;
    };
    let quadrants = |side: u32, alpha: u8| -> Vec<u8> {
        (0..side)
            .flat_map(|y| {
                (0..side).flat_map(move |x| match (x < side / 2, y < side / 2) {
                    (true, true) => [255, 0, 0, alpha],
                    (false, true) => [0, 255, 0, alpha],
                    (true, false) => [0, 0, 255, alpha],
                    (false, false) => [255, 255, 255, alpha],
                })
            })
            .collect()
    };
    let compressed = |mut texture: ModelTexture, usage: TextureUse| {
        texture.compress(usage);
        texture
    };
    let textures = vec![
        compressed(
            ModelTexture::new(16, 16, quadrants(16, 255), TextureColor::Srgb).expect("a texture"),
            TextureUse::Color,
        ),
        compressed(
            ModelTexture::new(16, 16, quadrants(16, 128), TextureColor::Srgb).expect("a texture"),
            TextureUse::Color,
        ),
        compressed(
            ModelTexture::new(16, 16, quadrants(16, 255), TextureColor::Linear).expect("a texture"),
            TextureUse::Color,
        ),
        compressed(
            ModelTexture::new(
                16,
                16,
                [128, 128, 255, 255].repeat(256),
                TextureColor::Linear,
            )
            .expect("a texture"),
            TextureUse::Normal,
        ),
        compressed(
            ModelTexture::new(6, 6, quadrants(6, 255), TextureColor::Srgb).expect("a texture"),
            TextureUse::Color,
        ),
        ModelTexture::new(16, 16, quadrants(16, 255), TextureColor::Srgb).expect("a texture"),
    ];
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let textured = |base: usize| Material {
        base_color_texture: Some(TextureRef::new(base)),
        unlit: true,
        ..plane.materials()[0].clone()
    };
    let materials = vec![
        Material {
            metallic_roughness_texture: Some(TextureRef::new(2)),
            normal_texture: Some(TextureRef::new(3)),
            ..textured(0)
        },
        textured(1),
        textured(4),
        textured(5),
    ];
    let model =
        Model::new(plane.primitives().to_vec(), materials, textures).expect("the plane builds");
    let uploaded = opened
        .compositor
        .upload_model(&model)
        .expect("the model uploads");
    use wgpu::TextureFormat as F;
    let bc = opened
        .compositor
        .device()
        .features()
        .contains(wgpu::Features::TEXTURE_COMPRESSION_BC);
    let expected = if bc {
        [
            F::Bc1RgbaUnormSrgb,
            F::Bc3RgbaUnormSrgb,
            F::Bc1RgbaUnorm,
            F::Bc5RgUnorm,
            F::Rgba8UnormSrgb,
            F::Rgba8UnormSrgb,
        ]
    } else {
        [
            F::Rgba8UnormSrgb,
            F::Rgba8UnormSrgb,
            F::Rgba8Unorm,
            F::Rgba8Unorm,
            F::Rgba8UnormSrgb,
            F::Rgba8UnormSrgb,
        ]
    };
    assert_eq!(uploaded.texture_formats(), expected, "BC sampled: {bc}");
    let single = Model::new(
        plane.primitives().to_vec(),
        vec![textured(0)],
        vec![compressed(
            ModelTexture::new(16, 16, quadrants(16, 255), TextureColor::Srgb).expect("a texture"),
            TextureUse::Color,
        )],
    )
    .expect("the plane builds");
    let shot = draw(
        &mut opened.compositor,
        &single,
        boxed(80.0, 50.0, 80.0),
        None,
        Lighting::Studio,
    );
    assert_near(rgb(&shot, 60, 30), [255, 0, 0], (60, 30));
    assert_near(rgb(&shot, 100, 30), [0, 255, 0], (100, 30));
    assert_near(rgb(&shot, 60, 70), [0, 0, 255], (60, 70));
    assert_near(rgb(&shot, 100, 70), [255, 255, 255], (100, 70));
}

/// A model texture the GPU has no memory for is uploaded without its largest level,
/// then the next, until it fits, and draws as its texels, softer; one with no level that
/// fits fails the upload. Here the GPU takes at most 8 × 8 texels, then none.
#[test]
fn a_texture_short_of_memory_is_uploaded_without_its_largest_levels() {
    let Some(mut opened) = open() else {
        return;
    };
    let quadrants = |side: u32| -> Vec<u8> {
        (0..side)
            .flat_map(|y| {
                (0..side).flat_map(move |x| match (x < side / 2, y < side / 2) {
                    (true, true) => [255, 0, 0, 255],
                    (false, true) => [0, 255, 0, 255],
                    (true, false) => [0, 0, 255, 255],
                    (false, false) => [255, 255, 255, 255],
                })
            })
            .collect()
    };
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let textured = Material {
        base_color_texture: Some(TextureRef::new(0)),
        unlit: true,
        ..plane.materials()[0].clone()
    };
    let with = |texture: ModelTexture| {
        Model::new(
            plane.primitives().to_vec(),
            vec![textured.clone()],
            vec![texture],
        )
        .expect("the plane builds")
    };
    let mipped =
        with(ModelTexture::new(32, 32, quadrants(32), TextureColor::Srgb).expect("a texture"));
    super::TEXTURE_MEMORY_TEXELS.with(|most| most.set(Some(64)));
    let uploaded = opened.compositor.upload_model(&mipped);
    let shot = draw(
        &mut opened.compositor,
        &mipped,
        boxed(80.0, 50.0, 80.0),
        None,
        Lighting::Studio,
    );
    super::TEXTURE_MEMORY_TEXELS.with(|most| most.set(Some(0)));
    let unfit = opened.compositor.upload_model(&mipped);
    super::TEXTURE_MEMORY_TEXELS.with(|most| most.set(None));
    let uploaded = uploaded.expect("the model uploads");
    assert_eq!(uploaded.texture_sizes(), [(8, 8)], "two levels left out");
    assert_near(rgb(&shot, 60, 30), [255, 0, 0], (60, 30));
    assert_near(rgb(&shot, 100, 30), [0, 255, 0], (100, 30));
    assert_near(rgb(&shot, 60, 70), [0, 0, 255], (60, 70));
    assert_near(rgb(&shot, 100, 70), [255, 255, 255], (100, 70));
    assert!(unfit.is_err(), "no level fits");
}

/// A model's layer drawn again of the same draw is left as it is, its view depth too,
/// and holds the same pixels (ADR-0246): neither is marked as changed. A new placement,
/// a material's drive, another sample count, or a write into the layer since, draws it
/// again.
#[test]
fn a_layer_still_holding_the_same_model_draw_is_kept() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    compositor.set_model_antialiasing(1);
    let uploaded = compositor
        .upload_model(&coloured_cube())
        .expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    let camera = SceneCamera::framing(canvas());
    let mut turned = boxed(80.0, 50.0, 50.0);
    turned.turn_deg = finite(30.0);
    let brighter = [super::MaterialDrive {
        color: 0.5,
        ..super::MaterialDrive::default()
    }];
    let draw = |geometry, materials| ModelDraw {
        model: &uploaded,
        geometry,
        camera: Some(camera),
        lighting: Lighting::Studio,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials,
        textures: &[],
        reflection: None,
        probe: None,
    };
    // Whether drawing `draw` wrote the layer and its view depth: both or neither.
    let drawn = |compositor: &mut Compositor, draw: &ModelDraw<'_>| {
        let was = (layer.generation(), depth.generation());
        compositor
            .draw_model_and_depth(draw, &layer, None, &depth)
            .expect("the model draws");
        let wrote = (layer.generation() != was.0, depth.generation() != was.1);
        assert_eq!(wrote.0, wrote.1, "the layer and its depth go together");
        wrote.0
    };
    let shown = |compositor: &mut Compositor| {
        let items = [crate::tests::item(
            &layer,
            Placement::IDENTITY,
            Crop::NONE,
            1.0,
        )];
        rgb(&render(compositor, &items), 80, 50)
    };
    let still = draw(boxed(80.0, 50.0, 50.0), &[]);
    assert!(drawn(compositor, &still), "first drawn");
    let first = shown(compositor);
    assert!(!drawn(compositor, &still), "the same draw again");
    assert_eq!(shown(compositor), first, "it holds the same pixels");
    assert!(drawn(compositor, &draw(turned, &[])), "turned");
    assert!(!drawn(compositor, &draw(turned, &[])), "turned again");
    assert!(drawn(compositor, &draw(turned, &brighter)), "driven");
    assert!(!drawn(compositor, &draw(turned, &brighter)), "driven again");
    layer.mark_changed();
    assert!(drawn(compositor, &draw(turned, &brighter)), "written since");
    if compositor.set_model_antialiasing(4) == 4 {
        assert!(drawn(compositor, &draw(turned, &brighter)), "multisampled");
        assert!(
            !drawn(compositor, &draw(turned, &brighter)),
            "multisampled again"
        );
    }
    // Without its view depth it is another draw.
    let was = layer.generation();
    compositor
        .draw_model(&draw(turned, &brighter), &layer)
        .expect("the model draws");
    assert_ne!(layer.generation(), was, "drawn without its depth");
}

/// `warm_3d` makes the probe's and the reflected panorama's pipelines among the
/// device's, so a compositor that warms them on another thread (the snapshot thread's
/// prime) makes them for the program stage too.
#[test]
fn warming_3d_makes_the_probe_and_blur_pipelines_for_the_device() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    for label in ["jstream-render-probe", "jstream-render-panorama-blur"] {
        assert!(!compositor.device_keeps_pipeline(label), "{label} before");
    }
    compositor.warm_3d();
    for label in ["jstream-render-probe", "jstream-render-panorama-blur"] {
        assert!(compositor.device_keeps_pipeline(label), "{label} after");
    }
}

/// `warm_3d` makes a model layer's pipelines at the samples set and at one, so a first
/// draw at either compiles nothing, multisampled or not, with its view depth.
#[test]
fn warming_3d_makes_the_model_layers_pipelines_at_its_samples() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    if compositor.set_model_antialiasing(4) != 4 {
        return;
    }
    let uploaded = compositor
        .upload_model(&coloured_cube())
        .expect("the model uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor.warm_3d();
    let made = compositor.pipelines_made();
    let draw = ModelDraw {
        model: &uploaded,
        geometry: boxed(80.0, 50.0, 50.0),
        camera: Some(SceneCamera::framing(canvas())),
        lighting: Lighting::Studio,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    for samples in [4, 1] {
        compositor.set_model_antialiasing(samples);
        compositor
            .draw_model_and_depth(&draw, &layer, None, &depth)
            .expect("the model draws");
        assert_eq!(
            compositor.pipelines_made(),
            made,
            "drawn at {samples}x, nothing more made"
        );
    }
}

/// `warm_3d` makes a model layer's pipelines for every [`super::Cull`] too, so the first
/// draw of a double-sided material or of a mirrored model, which takes the front-culled
/// or unculled ones, compiles nothing on the drawing thread. On the alpha.18 smoke run
/// the program stage made them when the scene's models first drew, after the prime.
#[test]
fn warming_3d_makes_the_mirrored_and_double_sided_pipelines() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let samples = compositor.set_model_antialiasing(4);
    let cube = compositor
        .upload_model(&coloured_cube())
        .expect("the cube uploads");
    let two_sided = Shape::Plane
        .model(Material {
            double_sided: true,
            ..Material::default()
        })
        .expect("the plane builds");
    let plane = compositor
        .upload_model(&two_sided)
        .expect("the plane uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor.warm_3d();
    let made = compositor.pipelines_made();
    let mut mirrored = boxed(80.0, 50.0, 50.0);
    mirrored.flip_h = true;
    for (model, geometry, what) in [
        (&cube, mirrored, "a mirrored cube"),
        (&plane, boxed(80.0, 50.0, 50.0), "a double-sided plane"),
        (&plane, mirrored, "a mirrored double-sided plane"),
    ] {
        let draw = ModelDraw {
            model,
            geometry,
            camera: Some(SceneCamera::framing(canvas())),
            lighting: Lighting::Studio,
            lights: None,
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        };
        for samples in [samples, 1] {
            compositor.set_model_antialiasing(samples);
            compositor
                .draw_model_and_depth(&draw, &layer, None, &depth)
                .expect("the model draws");
            compositor
                .draw_model(&draw, &layer)
                .expect("the model draws");
            assert_eq!(
                compositor.pipelines_made(),
                made,
                "{what} drawn at {samples}x, nothing more made"
            );
        }
    }
}

/// The scene depth is kept for the last two sizes a shared pass drew (a canvas and a
/// probe's faces): the size drawn again is stamped whichever slot it was in, and the
/// spare goes once no pass has drawn it for `IDLE_TICKS` ticks, as the scene depth
/// itself does once no pass resumes over it.
#[test]
fn a_scene_depth_of_a_size_no_longer_drawn_is_let_go() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let canvas_layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let face = compositor.layer(32, 32).expect("a layer");
    let shared = |geometry| {
        vec![SharedModel {
            draw: ModelDraw {
                model: &sphere,
                geometry,
                camera: Some(SceneCamera::framing(canvas())),
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            opacity: 1.0,
            blend: crate::BlendMode::Normal,
            reflects: false,
        }]
    };
    let both = |compositor: &mut Compositor| {
        compositor
            .draw_shared_models(&face, &shared(boxed(16.0, 16.0, 20.0)))
            .expect("the face draws");
        compositor
            .draw_shared_models(&canvas_layer, &shared(boxed(80.0, 50.0, 60.0)))
            .expect("the canvas draws");
        compositor.end_tick();
    };
    // Each tick swaps the two sizes, so both slots are stamped as they are drawn.
    for _ in 0..IDLE_TICKS + 5 {
        both(compositor);
    }
    assert_eq!(
        compositor.held_scene_depths(),
        [Some((WIDTH, HEIGHT)), Some((32, 32))],
        "both sizes kept while drawn"
    );
    // The faces stop: the canvas's depth stays, the face's goes.
    for _ in 0..IDLE_TICKS + 1 {
        compositor
            .draw_shared_models(&canvas_layer, &shared(boxed(80.0, 50.0, 60.0)))
            .expect("the canvas draws");
        compositor.end_tick();
    }
    assert_eq!(
        compositor.held_scene_depths(),
        [Some((WIDTH, HEIGHT)), None],
        "the face's let go"
    );
}

/// What the compositor keeps for itself to draw models with is let go once no draw has
/// used it for `IDLE_TICKS` ticks: turning anti-aliasing up and down and drawing a
/// surface buffer (a scene's screen-space reflections) and then no more returns the
/// bytes it holds to what a plain single-sampled draw holds, rather than keeping every
/// count's and the surface's targets for good. A set of targets drawn with every tick
/// is kept, and the targets of a count no longer set go at once.
#[test]
fn turning_model_options_off_frees_their_targets() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    // A draw of the same again leaves the layer as it is (ADR-0246) and uses no
    // targets, so each tick moves the model a pixel.
    let draw = |tick: u64| ModelDraw {
        model: &sphere,
        geometry: boxed(80.0 + (tick % 2) as f32, 50.0, 60.0),
        camera: Some(SceneCamera::framing(canvas())),
        lighting: Lighting::Scene,
        lights: Some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let beside = std::array::from_fn::<_, 3, _>(|n| {
        compositor
            .surface_layer(WIDTH, HEIGHT, n)
            .expect("a surface layer")
    });
    let surface = [&beside[0], &beside[1], &beside[2]];
    let tick = std::cell::Cell::new(0);
    let plain = |compositor: &mut Compositor| {
        tick.set(tick.get() + 1);
        compositor
            .draw_model(&draw(tick.get()), &layer)
            .expect("the model draws");
        compositor.end_tick();
    };
    let reflecting = |compositor: &mut Compositor| {
        tick.set(tick.get() + 1);
        compositor
            .draw_model_with_surface(&draw(tick.get()), &layer, surface)
            .expect("the model draws");
        compositor.clear_surface(surface).expect("it clears");
        compositor
            .draw_model_surface(&draw(tick.get()), surface)
            .expect("the surface draws");
        compositor.end_tick();
    };
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    plain(compositor);
    let baseline = compositor.held_for_models();
    assert_eq!(compositor.held_msaa(), (0, 0), "single-sampled");

    // Anti-aliasing at every count the device draws, with a surface buffer.
    let mut counts = Vec::new();
    for asked in [2, 4, 8] {
        let samples = compositor.set_model_antialiasing(asked);
        if samples > 1 && !counts.contains(&samples) {
            counts.push(samples);
            reflecting(compositor);
            assert_eq!(
                compositor.held_msaa(),
                (1, 1),
                "{samples}x, the one count set"
            );
        }
    }
    assert!(counts.contains(&4), "every device draws four");
    let (bytes, held) = compositor.held_for_models();
    assert!(
        bytes > baseline.0,
        "{bytes} held at {counts:?}, {} before",
        baseline.0
    );
    assert!(held[0], "a surface depth");

    // Drawn every tick, the targets stay.
    for _ in 0..IDLE_TICKS + 5 {
        reflecting(compositor);
    }
    assert_eq!(compositor.held_msaa(), (1, 1), "kept while drawn with");
    // The surface buffer no longer drawn: its targets go, the layer's stay.
    for _ in 0..IDLE_TICKS + 1 {
        plain(compositor);
    }
    assert_eq!(compositor.held_msaa(), (1, 0), "the surface's let go");

    // Turned off and on again within a tick, as a probe's capture does: kept.
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    let last = *counts.last().expect("a count");
    assert_eq!(compositor.set_model_antialiasing(last), last);
    compositor.end_tick();
    assert_eq!(
        compositor.held_msaa(),
        (1, 0),
        "a passing change keeps them"
    );

    // Anti-aliasing off: the multisampled targets go as the tick ends.
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    plain(compositor);
    assert_eq!(compositor.held_msaa(), (0, 0), "no count's kept");
    assert_eq!(
        compositor.held_for_models(),
        baseline,
        "back to a plain draw's"
    );
}

/// Two cubes turned about the view axis, so each shows slanted edges, and far enough
/// apart that neither's edge meets the other's: the scene of the shared-pass
/// anti-aliasing tests (ADR-0264).
fn turned_pair<'a>(cube: &'a crate::GpuModel, camera: SceneCamera) -> [SharedModel<'a>; 2] {
    [40.0, 120.0].map(|x| {
        let mut geometry = boxed(x, 50.0, 40.0);
        geometry.rotation_deg = finite(20.0);
        SharedModel {
            draw: ModelDraw {
                model: cube,
                geometry,
                camera: Some(camera),
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            opacity: 1.0,
            blend: crate::BlendMode::Normal,
            reflects: false,
        }
    })
}

/// The texels of `shot` neither the background (black) nor the cube's front face
/// (red) nor within a level of either: a blend of the two at an edge.
fn edge_texels(shot: &Snapshot) -> usize {
    let mut blended = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH {
            let [r, g, b] = rgb(shot, x, y);
            if g <= 2 && b <= 2 && (8..=247).contains(&r) {
                blended += 1;
            }
        }
    }
    blended
}

/// ADR-0264 (#1866): a shared scene pass is drawn at the models' samples, so two models
/// in it have soft edges as one model alone in its own layer does, and none at one
/// sample. Inside the models it is the picture a single-sampled pass draws.
#[test]
fn a_shared_pass_is_multisampled_at_the_models_samples() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let shared = turned_pair(&cube, camera);
    let shown = |compositor: &mut Compositor, layer: &crate::Image| {
        let items = [crate::tests::item(
            layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let mut shots = Vec::new();
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            return;
        }
        let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_shared_models(&layer, &shared)
            .expect("the models draw");
        shots.push(shown(compositor, &layer));
    }
    // The left cube alone in its own layer, at 4.
    let alone = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(&shared[0].draw, &alone)
        .expect("the model draws");
    let alone = shown(compositor, &alone);
    let (single, multi) = (&shots[0], &shots[1]);
    assert_eq!(edge_texels(single), 0, "one sample leaves hard edges");
    let soft = edge_texels(multi);
    assert!(
        soft > 40,
        "4 samples soften the shared pass's edges: {soft}"
    );
    let mut differing = 0;
    for y in 0..HEIGHT {
        for x in 0..WIDTH / 2 {
            let (a, b) = (rgb(multi, x, y), rgb(&alone, x, y));
            if (0..3).any(|c| a[c].abs_diff(b[c]) > 3) {
                differing += 1;
            }
        }
    }
    assert!(
        differing <= 4,
        "the shared pass's edge is the lone model's: {differing} texels differ"
    );
    for (x, y) in [(40, 50), (120, 50), (4, 4), (80, 50)] {
        assert_near(rgb(multi, x, y), rgb(single, x, y), (x, y));
    }
}

/// ADR-0264: a multisampled shared pass drawn over what its target holds keeps that
/// picture where no model is, and a card behind a model still tests the scene depth
/// the pass resolved: the model hides it.
#[test]
fn a_multisampled_shared_pass_keeps_what_it_draws_over_and_hides_cards() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    if compositor.set_model_antialiasing(4) != 4 {
        return;
    }
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let blue = compositor
        .upload_rgba8(1, 1, &[0, 0, 255, 255])
        .expect("a pixel uploads");
    let white = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    // A blue "sky" over the whole layer first.
    let sky = [crate::tests::item(
        &blue,
        Placement::Geometry(boxed(80.0, 50.0, 400.0)),
        Crop::NONE,
        1.0,
    )];
    compositor
        .render_into(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &sky,
            },
            &layer,
        )
        .expect("the sky draws");
    let mut shared = turned_pair(&cube, camera);
    shared[0].draw.geometry.depth_px = finite(40.0);
    compositor
        .draw_shared_models_over(&layer, &shared)
        .expect("the models draw");
    // A white card behind the left cube.
    let card = [Item {
        camera: Some(camera),
        ..crate::tests::item(
            &white,
            Placement::Geometry(boxed(40.0, 50.0, 80.0)),
            Crop::NONE,
            1.0,
        )
    }];
    compositor
        .render_over(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &card,
            },
            &layer,
        )
        .expect("the card draws");
    let items = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &items);
    assert_near(rgb(&shot, 40, 50), FRONT, (40, 50));
    assert_near(rgb(&shot, 120, 50), FRONT, (120, 50));
    assert_near(rgb(&shot, 80, 10), [0, 0, 255], (80, 10));
    assert_near(rgb(&shot, 80, 90), [0, 0, 255], (80, 90));
    // The card shows where the cube isn't.
    assert_near(rgb(&shot, 70, 50), [255, 255, 255], (70, 50));
}

/// ADR-0264: a multisampled shared pass's surface buffer resolves to the one a
/// single-sampled pass writes, inside the models and where there are none.
#[test]
fn a_multisampled_shared_surface_matches_the_single_sampled_one_inside() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    let shared = [40.0, 120.0].map(|x| SharedModel {
        draw: ModelDraw {
            model: &sphere,
            geometry: boxed(x, 50.0, 50.0),
            camera: Some(camera),
            lighting: Lighting::Scene,
            lights: Some(&lights[..]),
            shadows: &[],
            environment: None,
            floor: None,
            materials: &[],
            textures: &[],
            reflection: None,
            probe: None,
        },
        opacity: 1.0,
        blend: crate::BlendMode::Normal,
        reflects: true,
    });
    let mut drawn = Vec::new();
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            return;
        }
        let beside = std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        });
        let colour = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_shared_models_over_with_surface(
                &colour,
                &shared,
                [&beside[0], &beside[1], &beside[2]],
            )
            .expect("the models draw");
        drawn.push(beside.each_ref().map(|layer| read_layer(compositor, layer)));
    }
    for (n, (single, multi)) in drawn[0].iter().zip(&drawn[1]).enumerate() {
        for (x, y) in [(40, 50), (30, 45), (120, 50), (128, 58), (2, 2), (80, 50)] {
            let (one, four) = (
                single.pixel(x, y).expect("inside"),
                multi.pixel(x, y).expect("inside"),
            );
            assert!(
                one.iter().zip(four).all(|(a, b)| a.abs_diff(b) <= 2),
                "layer {n} at ({x}, {y}): {one:?} single-sampled, {four:?} with 4"
            );
        }
    }
}

/// ADR-0265: FXAA over the shared pass softens its edges at one sample and on top of
/// multisampling, a lone model's own layer too, and leaves the models' insides and the
/// background as they were.
#[test]
fn fxaa_softens_the_models_edges_and_nothing_else() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let shared = turned_pair(&cube, camera);
    let shown = |compositor: &mut Compositor, layer: &crate::Image| {
        let items = [crate::tests::item(
            layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            return;
        }
        let mut shots = Vec::new();
        for post in [crate::PostAntialiasing::Off, crate::PostAntialiasing::Fxaa] {
            compositor.set_model_post_antialiasing(post);
            let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_shared_models(&layer, &shared)
                .expect("the models draw");
            let alone = compositor.layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_model(&shared[0].draw, &alone)
                .expect("the model draws");
            shots.push((shown(compositor, &layer), shown(compositor, &alone)));
        }
        let (off, fxaa) = (&shots[0], &shots[1]);
        for (name, a, b) in [("shared", &off.0, &fxaa.0), ("alone", &off.1, &fxaa.1)] {
            let (before, after) = (edge_texels(a), edge_texels(b));
            assert!(
                after > before + 20,
                "{name} at {samples}x: FXAA softens more edge texels, {before} then {after}"
            );
            for (x, y) in [(40, 50), (4, 4), (80, 50), (150, 95)] {
                assert_near(rgb(b, x, y), rgb(a, x, y), (x, y));
            }
        }
    }
}

/// ADR-0266: the temporal pass settles a still scene's edges on their mean coverage over
/// its jittered frames, keeps the models' insides and the sky as they are, and leaves no
/// ghost where a model was once it moves.
#[test]
fn temporal_antialiasing_softens_still_edges_and_leaves_no_ghost() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let blue = compositor
        .upload_rgba8(1, 1, &[0, 0, 255, 255])
        .expect("a pixel uploads");
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    let sky = [crate::tests::item(
        &blue,
        Placement::Geometry(boxed(80.0, 50.0, 400.0)),
        Crop::NONE,
        1.0,
    )];
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let frame = |compositor: &mut Compositor, shared: &[SharedModel<'_>]| {
        compositor
            .render_into(
                &Scene {
                    canvas,
                    background: Color::TRANSPARENT,
                    items: &sky,
                },
                &layer,
            )
            .expect("the sky draws");
        compositor
            .draw_shared_models_over(&layer, shared)
            .expect("the models draw");
        let items = [crate::tests::item(
            &layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    // A blend of the red front face and the blue sky at an edge.
    let soft = |shot: &Snapshot| {
        let mut blended = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let [r, g, b] = rgb(shot, x, y);
                if g <= 2 && (8..=247).contains(&r) && (8..=247).contains(&b) {
                    blended += 1;
                }
            }
        }
        blended
    };
    compositor.set_model_antialiasing(1);
    let shared = turned_pair(&cube, camera);
    let hard = frame(compositor, &shared);
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history: 90 });
    let mut shot = frame(compositor, &shared);
    for _ in 0..16 {
        shot = frame(compositor, &shared);
    }
    let (before, after) = (soft(&hard), soft(&shot));
    assert!(
        after > before + 40,
        "the temporal pass softens still edges: {before} then {after}"
    );
    for (x, y) in [(40, 50), (120, 50), (80, 10), (80, 90)] {
        assert_near(rgb(&shot, x, y), rgb(&hard, x, y), (x, y));
    }
    // The left cube moves 30 px right in one frame: where it was is sky again at once.
    let mut moved = turned_pair(&cube, camera);
    moved[0].draw.geometry = {
        let mut geometry = boxed(70.0, 50.0, 40.0);
        geometry.rotation_deg = finite(20.0);
        geometry
    };
    let shot = frame(compositor, &moved);
    let at = rgb(&shot, 30, 50);
    assert!(
        at[0] < 40 && at[2] > 215,
        "no ghost of the cube where it was: {at:?}"
    );
    assert_near(rgb(&shot, 70, 50), FRONT, (70, 50));
    // Settled again, a passing change of the pass (a probe's capture turns it off while
    // it draws) keeps the history: the next frame is as soft as before it.
    for _ in 0..16 {
        frame(compositor, &shared);
    }
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Off);
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history: 90 });
    let kept = soft(&frame(compositor, &shared));
    assert!(
        kept > before + 40,
        "the history outlives a passing change: {before} then {kept}"
    );
    // Off, nothing is smoothed.
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Off);
    assert_eq!(soft(&frame(compositor, &shared)), before);
}

/// A frame that draws two temporal targets (two 3D scenes on screen) still gives each
/// target's models their motion from that target's frame before (ADR-0266): each
/// target counts its own passes.
#[test]
fn temporal_motion_holds_with_two_targets_a_frame() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let first = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let second = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor.set_model_antialiasing(1);
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history: 90 });
    let still = turned_pair(&cube, camera);
    for step in 0..4u8 {
        // The first target's left cube moves 2 px each frame; the second's stand still.
        let mut moving = turned_pair(&cube, camera);
        moving[0].draw.geometry = {
            let mut geometry = boxed(40.0 + 2.0 * f32::from(step), 50.0, 40.0);
            geometry.rotation_deg = finite(20.0);
            geometry
        };
        compositor
            .draw_shared_models_over(&first, &moving)
            .expect("the first scene draws");
        compositor
            .draw_shared_models_over(&second, &still)
            .expect("the second scene draws");
    }
    assert_eq!(
        compositor.temporal_models_moving(),
        1,
        "the moving cube has motion, and only it"
    );
}

/// What the post-process and temporal passes keep (the FXAA scratch target, the motion
/// buffer and the histories) is let go once no draw has used it for `IDLE_TICKS` ticks,
/// as the model targets are (ADR-0265, ADR-0266).
#[test]
fn the_smoothing_targets_are_let_go_once_idle() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let shared = turned_pair(&cube, camera);
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    compositor
        .draw_shared_models_over(&layer, &shared)
        .expect("the models draw");
    compositor.end_tick();
    let baseline = compositor.held_for_models().0;
    for post in [
        crate::PostAntialiasing::Fxaa,
        crate::PostAntialiasing::Temporal { history: 90 },
    ] {
        compositor.set_model_post_antialiasing(post);
        compositor
            .draw_shared_models_over(&layer, &shared)
            .expect("the models draw");
        compositor.end_tick();
        assert!(
            compositor.held_for_models().0 > baseline,
            "{post:?} keeps its targets while drawn"
        );
        // Still set, but nothing draws: they go once idle.
        for _ in 0..=IDLE_TICKS {
            compositor.end_tick();
        }
        assert_eq!(
            compositor.held_for_models().0,
            baseline,
            "{post:?}'s targets let go once idle"
        );
    }
}

/// A target the temporal pass skipped compositor ticks of (its scene hidden while
/// another drew) starts its history and its models' motion again when it is drawn
/// again, rather than blend across the gap (ADR-0266); one drawn every tick keeps both.
#[test]
fn a_temporal_target_skipped_a_while_starts_again() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let shown = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let hidden = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor.set_model_antialiasing(1);
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history: 90 });
    let still = turned_pair(&cube, camera);
    let moving = |step: u8| {
        let mut pair = turned_pair(&cube, camera);
        pair[0].draw.geometry = {
            let mut geometry = boxed(40.0 + 2.0 * f32::from(step), 50.0, 40.0);
            geometry.rotation_deg = finite(20.0);
            geometry
        };
        pair
    };
    let tick = |compositor: &mut Compositor, step: Option<u8>| {
        compositor
            .draw_shared_models_over(&shown, &still)
            .expect("the shown scene draws");
        if let Some(step) = step {
            compositor
                .draw_shared_models_over(&hidden, &moving(step))
                .expect("the other scene draws");
        }
        compositor.end_tick();
    };
    for step in 0..4 {
        tick(compositor, Some(step));
    }
    let restarts = compositor.temporal_restarts();
    assert_eq!(
        compositor.temporal_models_moving(),
        1,
        "drawn every tick: motion"
    );
    // Hidden three ticks while the other scene draws on, then shown again.
    for _ in 0..3 {
        tick(compositor, None);
    }
    tick(compositor, Some(4));
    assert_eq!(
        compositor.temporal_restarts(),
        restarts + 1,
        "its history starts again, the other's doesn't"
    );
    assert_eq!(
        compositor.temporal_models_moving(),
        0,
        "no motion across the gap"
    );
    tick(compositor, Some(5));
    assert_eq!(
        compositor.temporal_restarts(),
        restarts + 1,
        "then it carries on"
    );
    assert_eq!(compositor.temporal_models_moving(), 1, "and moves again");
}

/// A shared pass's steps go to the GPU together, in one submit rather than two for each
/// model, and draw as they did one submit each: two items of one model with different
/// colour drives each show their own, since a batch is submitted before a step would
/// change what an earlier one drew the model's materials with (such a pair still takes
/// a submit a step); and a pass with more steps than a batch holds draws every model.
#[test]
fn a_shared_pass_submits_its_steps_together() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    if compositor.set_model_antialiasing(1) != 1 {
        return;
    }
    let camera = SceneCamera::framing(canvas());
    // White and unlit, so a drive's colour shows as it is.
    let white = Shape::Cube
        .model(Material {
            unlit: true,
            ..Material::default()
        })
        .expect("the cube builds");
    let cube = compositor.upload_model(&white).expect("uploads");
    let blue = [super::MaterialDrive {
        set_color: Some([0.0, 0.0, 1.0]),
        ..super::MaterialDrive::default()
    }];
    let mut shared = turned_pair(&cube, camera);
    shared[1].draw.materials = &blue;
    let shown = |compositor: &mut Compositor, layer: &crate::Image| {
        let items = [crate::tests::item(
            layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_shared_models(&layer, &shared)
        .expect("the models draw");
    let shot = shown(compositor, &layer);
    let [left, right] = [rgb(&shot, 40, 50), rgb(&shot, 120, 50)];
    assert!(
        left.iter().all(|&c| c > 150),
        "the undriven cube is white: {left:?}"
    );
    assert!(
        right[2] > 150 && right[0] < 60,
        "the driven cube is blue: {right:?}"
    );
    // Undriven, the pair is one submit.
    let plain = turned_pair(&cube, camera);
    let before = crate::submits_on_this_thread();
    compositor
        .draw_shared_models(&layer, &plain)
        .expect("the models draw");
    assert_eq!(crate::submits_on_this_thread() - before, 1, "one submit");
    // Many small cubes, two steps each, past what one batch holds: every one is drawn.
    let grid: Vec<SharedModel<'_>> = (0..80)
        .map(|i| {
            let (col, row) = (i % 16, i / 16);
            let mut model = turned_pair(&cube, camera)[0];
            model.draw.geometry = boxed(5.0 + 10.0 * col as f32, 10.0 + 20.0 * row as f32, 6.0);
            model
        })
        .collect();
    compositor
        .draw_shared_models(&layer, &grid)
        .expect("the models draw");
    let shot = shown(compositor, &layer);
    for i in 0..80u32 {
        let (x, y) = (5 + 10 * (i % 16), 10 + 20 * (i / 16));
        assert!(rgb(&shot, x, y)[0] > 100, "cube {i} at ({x}, {y}) is drawn");
    }
}

/// #1865: a shared pass records one render pass for each of its phases, not one for
/// each step: eight opaque models are two (every prepass, then every shading). Fading
/// every other one adds one for each of the four, which is drawn as one picture over a
/// copy of the scene depth (ADR-0303 decision 3). Each is still drawn.
#[test]
fn a_shared_pass_draws_each_phase_in_one_render_pass() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let grid = |faded: bool| -> Vec<SharedModel<'_>> {
        (0..8)
            .map(|i| {
                let mut model = turned_pair(&cube, camera)[0];
                model.draw.geometry = boxed(
                    20.0 + 40.0 * (i % 4) as f32,
                    25.0 + 50.0 * (i / 4) as f32,
                    16.0,
                );
                if faded && i % 2 == 1 {
                    model.opacity = 0.5;
                }
                model
            })
            .collect()
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let passes = || super::SHARED_RENDER_PASSES.with(std::cell::Cell::get);
    for (faded, expected) in [(false, 2), (true, 6)] {
        let models = grid(faded);
        let (before, submits) = (passes(), crate::submits_on_this_thread());
        compositor
            .draw_shared_models(&layer, &models)
            .expect("the models draw");
        assert_eq!(passes() - before, expected, "render passes, faded: {faded}");
        assert!(
            crate::submits_on_this_thread() - submits <= 2,
            "one submit for the steps"
        );
        let items = [crate::tests::item(
            &layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        let shot = render(compositor, &items);
        for i in 0..8u32 {
            let (x, y) = (20 + 40 * (i % 4), 25 + 50 * (i / 4));
            assert!(
                rgb(&shot, x, y).iter().any(|&c| c > 40),
                "cube {i} at ({x}, {y}) is drawn, faded: {faded}"
            );
        }
    }
}

/// ADR-0284: a still scene under the temporal pass settles and stays settled: once its
/// history has filled, no texel changes by more than 8 levels from one frame to the
/// next, though each frame's samples move (before the still texels' rule, 338 of the
/// edges' texels flickered a frame).
#[test]
fn a_still_scene_under_the_temporal_pass_does_not_shimmer() {
    const SETTLE: usize = 64;
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let blue = compositor
        .upload_rgba8(1, 1, &[0, 0, 255, 255])
        .expect("a pixel uploads");
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    let sky = [crate::tests::item(
        &blue,
        Placement::Geometry(boxed(80.0, 50.0, 400.0)),
        Crop::NONE,
        1.0,
    )];
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let frame = |compositor: &mut Compositor, shared: &[SharedModel<'_>]| {
        compositor
            .render_into(
                &Scene {
                    canvas,
                    background: Color::TRANSPARENT,
                    items: &sky,
                },
                &layer,
            )
            .expect("the sky draws");
        compositor
            .draw_shared_models_over(&layer, shared)
            .expect("the models draw");
        let items = [crate::tests::item(
            &layer,
            Placement::Legacy(crate::LegacyTransform::IDENTITY),
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let changed = |a: &Snapshot, b: &Snapshot| {
        let mut count = 0;
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let (p, q) = (rgb(a, x, y), rgb(b, x, y));
                if p.iter().zip(q).any(|(p, q)| p.abs_diff(q) > 8) {
                    count += 1;
                }
            }
        }
        count
    };
    compositor.set_model_antialiasing(1);
    let shared = turned_pair(&cube, camera);
    // The least history asked for too: a still texel keeps more than it asks.
    for history in [90, 70] {
        compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history });
        for _ in 0..SETTLE {
            frame(compositor, &shared);
        }
        let mut last = frame(compositor, &shared);
        let mut flicker = 0;
        for _ in 0..8 {
            let next = frame(compositor, &shared);
            flicker = flicker.max(changed(&last, &next));
            last = next;
        }
        assert_eq!(
            flicker, 0,
            "at {history}%, settled texels change by more than 8 levels"
        );
    }
}

/// ADR-0284: a model left out of its target's passes a while (off the target, as the
/// shared pass leaves such a model out) keeps no history at its texels when it comes
/// back, though its target's history carries on: a still texel keeps most of its
/// history, and no motion would read it in place.
#[test]
fn a_model_back_on_its_target_starts_its_texels_again() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor.set_model_antialiasing(1);
    compositor.set_model_post_antialiasing(crate::PostAntialiasing::Temporal { history: 90 });
    let pair = turned_pair(&cube, camera);
    let tick = |compositor: &mut Compositor, models: &[SharedModel<'_>]| {
        compositor
            .draw_shared_models_over(&layer, models)
            .expect("the scene draws");
        compositor.end_tick();
    };
    tick(compositor, &pair);
    assert_eq!(compositor.temporal_models_unseen(), 2, "both are new");
    for _ in 0..3 {
        tick(compositor, &pair);
    }
    assert_eq!(compositor.temporal_models_unseen(), 0);
    // The second cube is left out two ticks, then drawn again.
    for _ in 0..2 {
        tick(compositor, &pair[..1]);
    }
    let restarts = compositor.temporal_restarts();
    tick(compositor, &pair);
    assert_eq!(
        compositor.temporal_restarts(),
        restarts,
        "the history carries on"
    );
    assert_eq!(
        compositor.temporal_models_unseen(),
        1,
        "the cube back starts its texels again"
    );
    tick(compositor, &pair);
    assert_eq!(compositor.temporal_models_unseen(), 0, "then it carries on");
}

/// ADR-0286: a surface buffer's model draws between `begin_model_surfaces` and
/// `end_model_surfaces` are one submit and give the buffer that drawing them one by one
/// gives; a merge in the middle of them still lands in its place.
#[test]
fn a_batch_of_surface_draws_is_one_submit_and_draws_the_same() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = Some(SceneCamera::framing(canvas()));
    let sphere = compositor
        .upload_model(&grey_sphere())
        .expect("the model uploads");
    let lights = [ambient(1.0)];
    let at = |geometry, lighting| ModelDraw {
        model: &sphere,
        geometry,
        camera,
        lighting,
        lights: (lighting == Lighting::Scene).then_some(&lights[..]),
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let make = |compositor: &mut Compositor| {
        std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        })
    };
    let back = at(boxed(80.0, 50.0, 60.0), Lighting::Scene);
    let mut near = boxed(80.0, 50.0, 30.0);
    near.depth_px = finite(40.0);
    let front = at(near, Lighting::Studio);
    let side = at(boxed(30.0, 50.0, 30.0), Lighting::Scene);

    // One by one, the side sphere merged from its own layers.
    let beside = make(compositor);
    let beside = [&beside[0], &beside[1], &beside[2]];
    let colour = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model_with_surface(&side, &colour, beside)
        .expect("the model draws");
    let alone = make(compositor);
    let alone = [&alone[0], &alone[1], &alone[2]];
    compositor.clear_surface(alone).expect("it clears");
    compositor
        .draw_model_surface(&back, alone)
        .expect("the surface draws");
    compositor
        .merge_model_surface(beside, alone)
        .expect("it merges");
    compositor
        .draw_model_surface(&front, alone)
        .expect("the surface draws");

    // The same in a batch: the two draws record into one buffer.
    let batched = make(compositor);
    let batched = [&batched[0], &batched[1], &batched[2]];
    compositor.clear_surface(batched).expect("it clears");
    compositor.begin_model_surfaces();
    let before = crate::submits_on_this_thread();
    compositor
        .draw_model_surface(&back, batched)
        .expect("the surface draws");
    compositor
        .draw_model_surface(&front, batched)
        .expect("the surface draws");
    compositor.end_model_surfaces();
    assert_eq!(crate::submits_on_this_thread() - before, 1, "one submit");
    let merged = make(compositor);
    let merged = [&merged[0], &merged[1], &merged[2]];
    compositor.clear_surface(merged).expect("it clears");
    compositor.begin_model_surfaces();
    compositor
        .draw_model_surface(&back, merged)
        .expect("the surface draws");
    compositor
        .merge_model_surface(beside, merged)
        .expect("it merges");
    compositor
        .draw_model_surface(&front, merged)
        .expect("the surface draws");
    compositor.end_model_surfaces();

    for n in 0..3 {
        let want = read_layer(compositor, alone[n]);
        let got = read_layer(compositor, merged[n]);
        for (x, y) in [(80, 50), (56, 50), (104, 50), (30, 50), (2, 2)] {
            let (a, b) = (
                want.pixel(x, y).expect("inside"),
                got.pixel(x, y).expect("inside"),
            );
            assert_eq!(a, b, "layer {n} at ({x}, {y}): one by one, then batched");
        }
    }
    let reflected = read_layer(compositor, merged[0]);
    assert_eq!(
        reflected.pixel(80, 50).expect("inside")[3],
        0,
        "the nearer wins"
    );
    assert_eq!(
        reflected.pixel(30, 50).expect("inside")[3],
        255,
        "the merged one is there"
    );
    let only = read_layer(compositor, batched[0]);
    assert_eq!(only.pixel(80, 50).expect("inside")[3], 0, "the nearer wins");
}

/// A metal sphere of `roughness` lit by a sun aimed along `aim`, drawn through `camera`
/// into a layer and read back as linear light.
fn sunlit_sphere(
    compositor: &mut Compositor,
    camera: Option<SceneCamera>,
    aim: [f64; 3],
    intensity: f32,
    roughness: f32,
) -> Vec<[f32; 4]> {
    let sphere = Shape::Sphere
        .model(Material {
            base_color: [1.0, 1.0, 1.0, 1.0],
            metallic: 1.0,
            roughness,
            ..Material::default()
        })
        .expect("the sphere builds");
    let uploaded = compositor.upload_model(&sphere).expect("the model uploads");
    let sun = SceneLight {
        kind: LightKind::Directional,
        aim,
        ..point_light([0.0; 3], Color::WHITE, intensity)
    };
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_model(
            &ModelDraw {
                model: &uploaded,
                geometry: boxed(80.0, 50.0, 90.0),
                camera,
                lighting: Lighting::Studio,
                lights: Some(&[sun]),
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            },
            &layer,
        )
        .expect("the model draws");
    crate::tests::read_linear(compositor, &layer)
}

/// How many texels of `texels` hold a channel that isn't a finite number.
fn non_finite(texels: &[[f32; 4]]) -> usize {
    texels
        .iter()
        .filter(|t| t.iter().any(|c| !c.is_finite()))
        .count()
}

/// With the sun straight behind the camera, the light and view directions meet at the
/// point opposite the sun, where `dot(v, h)` can round to just above 1. Fresnel's
/// `pow(1 - v·h, 5)` of a negative base is NaN, which depth bloom's blur spread into a
/// black square over a model. No texel is NaN, at any of the sun's slight tilts. (A
/// software adapter may expand `pow` by multiplying, so this guards the shape of the
/// sum more than it reproduces the GPU's NaN.)
#[test]
fn a_sun_straight_behind_the_camera_shades_no_nan() {
    let Some(mut opened) = open() else {
        return;
    };
    let camera = SceneCamera::framing(canvas());
    let mut bad = 0;
    for tilt in [0.0, 1e-4, -3e-4, 7e-4, 2e-3] {
        for roughness in [0.035, 0.3, 0.6] {
            let texels = sunlit_sphere(
                &mut opened.compositor,
                Some(camera),
                [tilt, -tilt * 0.5, -1.0],
                3.0,
                roughness,
            );
            bad += non_finite(&texels);
        }
    }
    assert_eq!(bad, 0, "texels that aren't finite");
}

/// ADR-0294: a soft shadow narrower than its filter's disc darkens every pixel whose
/// disc it crosses, though the disc's middle and rim miss it. The wall behind a thin
/// upright bar, lit by a soft directional light, is darker than the light alone at every
/// pixel of a band beside the bar's hard shadow, with no pixel left at full light.
#[test]
fn golden_model_a_thin_soft_shadow_darkens_every_pixel_its_disc_crosses() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let wall = compositor
        .upload_model(
            &Shape::Plane
                .model(Material {
                    base_color: [1.0; 4],
                    roughness: 1.0,
                    ..Material::default()
                })
                .expect("the shape builds"),
        )
        .expect("uploads");
    let mut wall_at = boxed(80.0, 50.0, 200.0);
    wall_at.fit_mode = jstream_protocol::FitMode::Stretch;
    wall_at.depth_px = finite(-60.0);
    // Straight into the scene: the bar's shadow falls on the wall right behind it.
    let aim = [0.0f64, 0.0, -1.0];
    let light = SceneLight {
        kind: LightKind::Directional,
        position: [0.0; 3],
        aim,
        color: Color::rgb(1.0, 1.0, 1.0),
        intensity: 2.0,
        range_px: 0.0,
        cone_deg: 45.0,
        softness: 1.0,
    };
    let lights = [light];
    let centre = [80.0f32, 50.0, -30.0];
    let light_camera = SceneCamera {
        position: Vec3::new(centre[0], centre[1], centre[2] + 600.0).expect("finite"),
        target: Vec3::new(centre[0], centre[1], centre[2]).expect("finite"),
        fov_deg: finite(30.0),
        roll_deg: Finite32::ZERO,
        depth_sort: false,
        focus_px: None,
        blur_px: Finite32::ZERO,
        autofocus: false,
        fixed_aperture: false,
    };
    let bar = compositor
        .upload_rgba8(1, 1, &[255, 255, 255, 255])
        .expect("a pixel uploads");
    let map = compositor.depth_layer(256, 256).expect("a map");
    let mut bar_at = boxed(80.0, 50.0, 4.0);
    bar_at.size = Size::try_new(4.0, 80.0).expect("positive");
    bar_at.fit_mode = jstream_protocol::FitMode::Stretch;
    let bars = [Item {
        camera: Some(light_camera),
        ..crate::tests::item(&bar, Placement::Geometry(bar_at), Crop::NONE, 1.0)
    }];
    compositor
        .render_view_depth(
            &Scene {
                canvas: FrameSize::new(256, 256).expect("non-zero"),
                background: Color::rgb(0.0, 0.0, 0.0),
                items: &bars,
            },
            &map,
        )
        .expect("the bar casts");
    let shadows = [super::ShadowMap {
        light: 0,
        image: &map,
        camera: light_camera,
        softness: 1.0,
    }];
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let mut shot = |shadows: &[super::ShadowMap<'_>]| {
        compositor
            .draw_model(
                &ModelDraw {
                    model: &wall,
                    geometry: wall_at,
                    camera: Some(camera),
                    lighting: Lighting::Scene,
                    lights: Some(&lights),
                    shadows,
                    environment: None,
                    floor: None,
                    materials: &[],
                    textures: &[],
                    reflection: None,
                    probe: None,
                },
                &layer,
            )
            .expect("the wall draws");
        let items = [Item {
            camera: Some(camera),
            ..crate::tests::item(&layer, Placement::Layer(wall_at), Crop::NONE, 1.0)
        }];
        render(compositor, &items)
    };
    let lit = shot(&[]);
    let shadowed = shot(&shadows);
    let luma = |p: [u8; 3]| p.iter().map(|&c| u32::from(c)).sum::<u32>();
    // The bar's shadow is about 5 px wide at x = 80, and the disc spreads it over about
    // 10 px each side. Across the band beside it, the five-sample shortcut answered some
    // pixels fully lit, next to pixels darkened by 75.
    for x in (72..78).chain(83..89) {
        for y in 40..60 {
            let (open, under) = (luma(rgb(&lit, x, y)), luma(rgb(&shadowed, x, y)));
            assert!(
                under + 5 <= open,
                "the soft shadow darkens ({x}, {y}): {under} against {open}"
            );
        }
    }
    // Well clear of the disc nothing changes.
    for x in [62, 98] {
        assert_eq!(luma(rgb(&lit, x, 50)), luma(rgb(&shadowed, x, 50)), "x {x}");
    }
}

/// #1986: a primitive is left out of a view only when its whole box is past one side
/// of the clip volume, or behind the viewer; one that straddles a side, or reaches in
/// from behind the viewer, is drawn.
#[test]
fn a_primitive_is_left_out_only_when_its_box_is_wholly_off_the_view() {
    // A plain perspective: w is the depth in front of the viewer, x and y as they are.
    let clip = [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
        [0.0, 0.0, 0.0, 0.0],
    ];
    let boxed = |min: [f32; 3], max: [f32; 3]| jstream_protocol::SolidBounds { min, max };
    let outside = |b| super::box_outside(b, &clip);
    assert!(
        !outside(boxed([-0.5, -0.5, 1.0], [0.5, 0.5, 2.0])),
        "in view"
    );
    assert!(
        outside(boxed([3.0, -0.5, 1.0], [4.0, 0.5, 2.0])),
        "off to the right"
    );
    assert!(
        outside(boxed([-4.0, -0.5, 1.0], [-3.0, 0.5, 2.0])),
        "off to the left"
    );
    assert!(
        outside(boxed([-0.5, 3.0, 1.0], [0.5, 4.0, 2.0])),
        "off the top"
    );
    assert!(
        outside(boxed([-0.5, -0.5, -2.0], [0.5, 0.5, -1.0])),
        "behind the viewer"
    );
    assert!(
        !outside(boxed([0.5, -0.5, 1.0], [3.0, 0.5, 2.0])),
        "across the edge"
    );
    assert!(
        !outside(boxed([-0.5, -0.5, -1.0], [0.5, 0.5, 1.0])),
        "from behind into view"
    );
    // Past the right side at one depth and the left at another: no one side holds
    // every corner, so it is drawn.
    assert!(
        !outside(boxed([-4.0, -0.5, 1.0], [4.0, 0.5, 2.0])),
        "wider than the view"
    );
}

/// #1989: a shared pass drawn onto its sky (`draw_shared_models_under_sky`) draws the
/// same picture as the sky composited into its layer first and the models drawn over it,
/// at one sample and at four, with a faded model blended over the sky; and the pass
/// adds one render pass for the sky to its phases'.
#[test]
fn a_shared_pass_drawn_onto_its_sky_matches_the_sky_composited_first() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    // A sky that changes across the layer, so a texel read from the wrong place shows.
    let gradient: Vec<u8> = (0..HEIGHT)
        .flat_map(|y| {
            (0..WIDTH)
                .flat_map(move |x| [(x * 255 / WIDTH) as u8, 40, (y * 255 / HEIGHT) as u8, 255])
        })
        .collect();
    let picture = compositor
        .upload_rgba8(WIDTH, HEIGHT, &gradient)
        .expect("the sky uploads");
    let sky = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .render_into(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &[crate::tests::item(
                    &picture,
                    Placement::Legacy(crate::LegacyTransform::IDENTITY),
                    Crop::NONE,
                    1.0,
                )],
            },
            &sky,
        )
        .expect("the sky layer draws");
    let mut shared = turned_pair(&cube, camera);
    shared[1].opacity = 0.5;
    let shown = |compositor: &mut Compositor, layer: &crate::Image| {
        render(
            compositor,
            &[crate::tests::item(
                layer,
                Placement::Legacy(crate::LegacyTransform::IDENTITY),
                Crop::NONE,
                1.0,
            )],
        )
    };
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            continue;
        }
        let before = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .render_into(
                &Scene {
                    canvas,
                    background: Color::TRANSPARENT,
                    items: &[crate::tests::item(
                        &sky,
                        Placement::Legacy(crate::LegacyTransform::IDENTITY),
                        Crop::NONE,
                        1.0,
                    )],
                },
                &before,
            )
            .expect("the sky composites");
        compositor
            .draw_shared_models_over(&before, &shared)
            .expect("the models draw");
        let expected = shown(compositor, &before);
        let within = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        let passes = super::SHARED_RENDER_PASSES.with(std::cell::Cell::get);
        compositor
            .draw_shared_models_under_sky(&within, &shared, None, &[&sky])
            .expect("the models draw onto their sky");
        assert_eq!(
            super::SHARED_RENDER_PASSES.with(std::cell::Cell::get) - passes,
            4,
            "prepass, shading, sky and transparent at {samples} samples"
        );
        let got = shown(compositor, &within);
        for y in (0..HEIGHT).step_by(3) {
            for x in (0..WIDTH).step_by(3) {
                let (a, b) = (rgb(&got, x, y), rgb(&expected, x, y));
                assert!(
                    a.iter().zip(&b).all(|(a, b)| a.abs_diff(*b) <= 3),
                    "({x}, {y}) at {samples} samples: {a:?}, composited first {b:?}"
                );
            }
        }
    }
}

/// #1989 with ADR-0311: a shared pass drawn onto a packed sky with a surface buffer
/// draws at one sample and at four (its sky fill names the surface layers' own
/// formats), and the surface holds the models where they are and nothing where only
/// the sky shows.
#[test]
fn a_shared_pass_onto_a_packed_sky_writes_its_surface_buffer() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let sky = compositor.packed_layer(WIDTH, HEIGHT).expect("a layer");
    let draw = crate::SkyDraw {
        environment: crate::Environment {
            sky: Color::rgb(0.2, 0.4, 0.9),
            horizon: Color::rgb(0.8, 0.8, 0.9),
            ground: Color::rgb(0.3, 0.3, 0.3),
            intensity: 1.0,
            turn_deg: 0.0,
            tilt_deg: 0.0,
            roll_deg: 0.0,
            image: None,
        },
        camera,
        stars: 0.0,
        star_brightness: 1.0,
        opacity: 1.0,
        deep: crate::DeepSky::NONE,
        warp: 0.0,
        travel: 0.0,
        dropping: 0.0,
        pictures: [None; crate::MAX_SKY_PICTURES],
    };
    compositor.draw_sky(&draw, &sky).expect("the sky draws");
    let lights = [ambient(1.0)];
    let shared = turned_pair(&cube, camera).map(|mut model| {
        model.draw.lighting = Lighting::Scene;
        model.draw.lights = Some(&lights[..]);
        model.reflects = true;
        model
    });
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            continue;
        }
        let targets = std::array::from_fn::<_, 3, _>(|n| {
            compositor
                .surface_layer(WIDTH, HEIGHT, n)
                .expect("a surface layer")
        });
        let surface = [&targets[0], &targets[1], &targets[2]];
        compositor.clear_surface(surface).expect("it clears");
        let within = compositor.layer(WIDTH, HEIGHT).expect("a layer");
        compositor
            .draw_shared_models_under_sky(&within, &shared, Some(surface), &[&sky])
            .expect("the models draw onto their sky");
        // The BRDF layer's alpha is the roughness: written where a model is, 0 where
        // only the sky shows.
        let brdf = read_layer(compositor, &targets[1]);
        let written = |x, y| brdf.pixel(x, y).expect("inside")[3] > 0;
        assert!(
            written(40, 50) && written(120, 50),
            "the models write their surface at {samples} samples"
        );
        assert!(
            !written(2, 2),
            "the sky leaves the surface empty at {samples} samples"
        );
    }
}

/// A turning metal cylinder lit by a sun, its metallic-roughness map rough but for smooth
/// lines a texel wide and its normal map bumped by rivets two texels wide, at about a
/// texel a pixel. `smooth` is the lines' roughness.
fn ridged_cylinder(smooth: f32) -> Model {
    let (w, h) = (256u32, 96u32);
    let mut surface = Vec::new();
    let mut normals = Vec::new();
    for y in 0..h {
        for x in 0..w {
            let roughness = if x % 8 == 0 || y % 8 == 0 {
                smooth
            } else {
                0.6
            };
            surface.extend([0, (roughness * 255.0) as u8, 255, 255]);
            let (nx, ny) = match ((x + 4) % 8, (y + 4) % 8) {
                (0, 0) => (-0.5f32, -0.5f32),
                (1, 0) => (0.5, -0.5),
                (0, 1) => (-0.5, 0.5),
                (1, 1) => (0.5, 0.5),
                _ => (0.0, 0.0),
            };
            let nz = (1.0 - nx * nx - ny * ny).sqrt();
            normals.extend([nx, ny, nz].map(|c| ((c * 0.5 + 0.5) * 255.0) as u8));
            normals.push(255);
        }
    }
    let textures = vec![
        ModelTexture::new(w, h, surface, TextureColor::Linear).expect("a texture"),
        ModelTexture::new(w, h, normals, TextureColor::Linear).expect("a texture"),
    ];
    let shape = Shape::Cylinder
        .model(Material::default())
        .expect("the cylinder builds");
    let material = Material {
        base_color: [0.9, 0.9, 0.9, 1.0],
        metallic: 1.0,
        roughness: 1.0,
        metallic_roughness_texture: Some(TextureRef::new(0)),
        normal_texture: Some(TextureRef::new(1)),
        ..Material::default()
    };
    Model::new(shape.primitives().to_vec(), vec![material], textures).expect("the model builds")
}

/// #1946: a glint on detail a texel wide holds as the model turns. A cylinder whose
/// roughness map has smooth lines a texel wide turns 0.3° a frame, a third of a pixel
/// at its front, under a sun. Read a mip level softer (`SHAPING_MIP_BIAS`), the light
/// over the bloom's threshold changes smoothly from frame to frame, and few pixels pass
/// it for a single frame. Read at the picture's level, the glints blink: about 6 pixels
/// a frame light for one frame, and the bright light's frame-to-frame jitter (each
/// frame against the mean of its neighbours) is about 7.6% of it, against 2.5% softer.
#[test]
fn a_glint_on_detail_a_texel_wide_holds_as_the_model_turns() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    assert_eq!(compositor.set_model_antialiasing(4), 4);
    let model = compositor
        .upload_model(&ridged_cylinder(0.1))
        .expect("the model uploads");
    let sun = SceneLight {
        kind: LightKind::Directional,
        aim: [0.6, 0.0, -0.75],
        ..point_light([0.0; 3], Color::WHITE, 3.0)
    };
    let lights = [sun, ambient(0.3)];
    let threshold = 2.0f32;
    let lumas: Vec<Vec<f32>> = (0..48)
        .map(|i| {
            let mut geometry = boxed(80.0, 50.0, 80.0);
            geometry.turn_deg = finite(10.0 + i as f32 * 0.3);
            let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_model(
                    &ModelDraw {
                        model: &model,
                        geometry,
                        camera: Some(SceneCamera::framing(canvas())),
                        lighting: Lighting::Studio,
                        lights: Some(&lights),
                        shadows: &[],
                        environment: None,
                        floor: None,
                        materials: &[],
                        textures: &[],
                        reflection: None,
                        probe: None,
                    },
                    &layer,
                )
                .expect("the model draws");
            crate::tests::read_linear(compositor, &layer)
                .iter()
                .map(|p| 0.2126 * p[0] + 0.7152 * p[1] + 0.0722 * p[2])
                .collect()
        })
        .collect();
    let bright: Vec<f32> = lumas
        .iter()
        .map(|frame| frame.iter().map(|l| (l - threshold).max(0.0)).sum())
        .collect();
    let mean = bright.iter().sum::<f32>() / bright.len() as f32;
    assert!(mean > 200.0, "the lines glint: {mean} over the threshold");
    let middle = 1..lumas.len() - 1;
    let jitter = middle
        .clone()
        .map(|t| (bright[t] - 0.5 * (bright[t - 1] + bright[t + 1])).abs())
        .sum::<f32>()
        / middle.len() as f32;
    let blinks = middle
        .clone()
        .map(|t| {
            (0..lumas[t].len())
                .filter(|&k| {
                    lumas[t][k] > threshold
                        && lumas[t - 1][k] <= threshold
                        && lumas[t + 1][k] <= threshold
                })
                .count()
        })
        .sum::<usize>() as f32
        / middle.len() as f32;
    assert!(
        jitter < 0.04 * mean,
        "the bright light jitters {jitter} a frame against a mean of {mean}"
    );
    assert!(blinks < 3.0, "{blinks} pixels a frame light for one frame");
}

/// #1983: many models' view depth drawn together is one submit, and holds what drawing
/// each on its own wrote, overlapping ones included (the depth test only rejects what the
/// blend would not have kept). More models than one pass holds take a submit a slotful.
#[test]
fn many_models_depth_draws_in_one_submit_as_one_at_a_time() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    // Overlapping cubes at different sizes and turns, so near and far faces cross.
    let draws: Vec<ModelDraw<'_>> = (0..12)
        .map(|i| {
            let mut geometry = boxed(
                20.0 + 12.0 * i as f32,
                30.0 + 4.0 * (i % 5) as f32,
                30.0 + 3.0 * (i % 4) as f32,
            );
            geometry.rotation_deg = finite(17.0 * i as f32);
            geometry.turn_deg = finite(11.0 * i as f32);
            ModelDraw {
                model: &cube,
                geometry,
                camera: Some(camera),
                lighting: Lighting::Unlit,
                lights: None,
                shadows: &[],
                environment: None,
                floor: None,
                materials: &[],
                textures: &[],
                reflection: None,
                probe: None,
            }
        })
        .collect();
    let empty = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    let read = |compositor: &mut Compositor, depth: &crate::Image| {
        let items = [crate::tests::item(
            depth,
            Placement::IDENTITY,
            Crop::NONE,
            1.0,
        )];
        render(compositor, &items)
    };
    let alone = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .render_view_depth(&empty, &alone)
        .expect("it clears");
    for draw in &draws {
        compositor
            .draw_model_depth(draw, &alone)
            .expect("the depth draws");
    }
    let together = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .render_view_depth(&empty, &together)
        .expect("it clears");
    let models: Vec<_> = draws
        .iter()
        .map(|&draw| crate::ModelDepth {
            draw,
            blended_only: false,
            alpha: crate::DepthAlpha::Half,
        })
        .collect();
    let before = crate::submits_on_this_thread();
    compositor
        .draw_models_depth(&models, &together)
        .expect("the depths draw");
    assert_eq!(crate::submits_on_this_thread() - before, 1, "one submit");
    assert_eq!(together.content(), alone.content(), "the same box");
    let (alone, together) = (read(compositor, &alone), read(compositor, &together));
    assert!(
        (0..HEIGHT).any(|y| (0..WIDTH).any(|x| rgb(&alone, x, y)[0] > 0)),
        "the cubes have depth"
    );
    assert_eq!(together.rgba(), alone.rgba(), "the same depth");

    // Past what one pass holds: every model is drawn, a submit for each slotful.
    let many: Vec<_> = (0..120).map(|i| models[i % models.len()]).collect();
    let more = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .render_view_depth(&empty, &more)
        .expect("it clears");
    let before = crate::submits_on_this_thread();
    compositor
        .draw_models_depth(&many, &more)
        .expect("the depths draw");
    assert_eq!(crate::submits_on_this_thread() - before, 2, "two submits");
    assert_eq!(read(compositor, &more).rgba(), together.rgba());
}

/// One plane of a test model, moved `z` toward the viewer, its vertices coloured
/// `color`, its triangles wound the other way round when `turned` (a back face).
fn plane_part(color: [f32; 4], z: f32, turned: bool) -> jstream_media::model::Primitive {
    let plane = Shape::Plane
        .model(Material::default())
        .expect("the plane builds");
    let mut primitive = plane.primitives()[0].clone();
    for vertex in &mut primitive.vertices {
        vertex.position[2] += z;
        vertex.color = color;
    }
    if turned {
        for triangle in primitive.indices.chunks_exact_mut(3) {
            triangle.swap(1, 2);
        }
    }
    primitive.material = 0;
    primitive
}

/// ADR-0303 decision 3: a faded item with opaque materials is one picture faded, its
/// nearest surface only. This model is a far red plane and a near blue one, both
/// opaque; faded to half, the red behind the blue no longer shows through it.
#[test]
fn a_faded_model_shows_only_its_nearest_surface() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let model = Model::new(
        vec![
            plane_part([1.0, 0.0, 0.0, 1.0], -0.35, false),
            plane_part([0.0, 0.0, 1.0, 1.0], 0.35, false),
        ],
        vec![Material {
            unlit: true,
            ..Material::default()
        }],
        vec![],
    )
    .expect("the model builds");
    let geometry = boxed(80.0, 50.0, 60.0);
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            continue;
        }
        let shot = composite_models(
            compositor,
            &camera,
            &[(&model, geometry, 0.5, crate::BlendMode::Normal)],
        );
        let faded = rgb(&shot, 80, 50);
        let whole = {
            let shot = composite_models(
                compositor,
                &camera,
                &[(&model, geometry, 1.0, crate::BlendMode::Normal)],
            );
            rgb(&shot, 80, 50)
        };
        assert!(
            whole[2] > 240 && whole[0] < 10,
            "{samples} samples: drawn whole, the near blue plane hides the red: {whole:?}"
        );
        assert!(
            faded[0] < 10 && faded[2] > 60,
            "{samples} samples: faded, only the near blue plane shows: {faded:?}"
        );
    }
}

/// ADR-0303 decision 3: a double-sided blended material draws its back faces, then its
/// front faces. This primitive lists a near front face (blue) before a far back face
/// (red); drawn in index order the red would land over the blue.
#[test]
fn a_double_sided_blended_material_draws_its_back_faces_first() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let near = plane_part([0.0, 0.0, 1.0, 1.0], 0.35, false);
    let far = plane_part([1.0, 0.0, 0.0, 1.0], -0.35, true);
    let offset = u32::try_from(near.vertices.len()).expect("few vertices");
    let mut shell = near.clone();
    shell.vertices.extend(far.vertices);
    shell
        .indices
        .extend(far.indices.iter().map(|index| index + offset));
    let model = Model::new(
        vec![shell],
        vec![Material {
            base_color: [1.0, 1.0, 1.0, 0.6],
            unlit: true,
            double_sided: true,
            alpha_mode: AlphaMode::Blend,
            ..Material::default()
        }],
        vec![],
    )
    .expect("the model builds");
    let shot = composite_models(
        compositor,
        &camera,
        &[(
            &model,
            boxed(80.0, 50.0, 60.0),
            1.0,
            crate::BlendMode::Normal,
        )],
    );
    let pixel = rgb(&shot, 80, 50);
    assert!(
        pixel[2] > pixel[0] + 40,
        "the near blue face is drawn over the far red one: {pixel:?}"
    );
}

/// ADR-0303 decision 2: a cutout edge drawn multisampled covers part of a pixel, so it
/// is soft; at one sample each pixel is the plane's or the backdrop's, as the hash
/// keeps it or not. The plane's alpha rises from 0 at its left to 1 at its right,
/// cut at a half, so the cut runs through the middle of a column of texels.
#[test]
fn a_cutout_edge_is_covered_in_part_when_multisampled() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let mut ramp = plane_part([1.0, 1.0, 1.0, 1.0], 0.0, false);
    for vertex in &mut ramp.vertices {
        vertex.color = [0.0, 0.0, 1.0, vertex.position[0] + 0.5];
    }
    let model = Model::new(
        vec![ramp],
        vec![Material {
            unlit: true,
            alpha_mode: AlphaMode::Mask { cutoff: 0.5 },
            ..Material::default()
        }],
        vec![],
    )
    .expect("the model builds");
    let geometry = boxed(80.5, 50.0, 60.0);
    // How many texels of the row through the edge are neither the backdrop nor blue.
    let between = |shot: &Snapshot| {
        (60..100)
            .filter(|&x| {
                let [r, g, b] = rgb(shot, x, 50);
                let backdrop = r.max(g).max(b) < 16;
                let blue = b > 245 && r < 40;
                !backdrop && !blue
            })
            .count()
    };
    let mut seen = Vec::new();
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            return;
        }
        let shot = composite_models(
            compositor,
            &camera,
            &[(&model, geometry, 1.0, crate::BlendMode::Normal)],
        );
        // Well inside the kept half it is blue, well inside the cut half it is not.
        let kept = rgb(&shot, 92, 50);
        assert!(
            kept[2] > 200 && kept[0] < 40,
            "{samples}: kept half {kept:?}"
        );
        let cut = rgb(&shot, 68, 50);
        assert!(cut[2] < 16, "{samples}: cut half {cut:?}");
        seen.push(between(&shot));
    }
    assert_eq!(seen[0], 0, "one sample: every texel is kept or cut whole");
    assert!(
        seen[1] >= 1,
        "four samples: the edge covers part of a texel"
    );
}

/// The share of a depth layer's texels inside the plane `boxed(80.0, 50.0, 60.0)` covers
/// that `material` drawn into it keeps as `alpha` says: through
/// [`crate::Compositor::draw_model_depth`] for [`crate::DepthAlpha::Half`], otherwise
/// through [`crate::Compositor::draw_models_depth`].
fn depth_kept(compositor: &mut Compositor, material: Material, alpha: crate::DepthAlpha) -> f64 {
    let model = Shape::Plane.model(material).expect("the plane builds");
    let uploaded = compositor.upload_model(&model).expect("the model uploads");
    let draw = ModelDraw {
        model: &uploaded,
        geometry: boxed(80.0, 50.0, 60.0),
        camera: Some(SceneCamera::framing(canvas())),
        lighting: Lighting::Unlit,
        lights: None,
        shadows: &[],
        environment: None,
        floor: None,
        materials: &[],
        textures: &[],
        reflection: None,
        probe: None,
    };
    let depth = compositor.depth_layer(WIDTH, HEIGHT).expect("a layer");
    let empty = Scene {
        canvas: FrameSize::new(WIDTH, HEIGHT).expect("non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    compositor
        .render_view_depth(&empty, &depth)
        .expect("the depth is emptied");
    if alpha == crate::DepthAlpha::Half {
        compositor.draw_model_depth(&draw, &depth)
    } else {
        compositor.draw_models_depth(
            &[crate::ModelDepth {
                draw,
                blended_only: false,
                alpha,
            }],
            &depth,
        )
    }
    .expect("the depth draws");
    let items = [crate::tests::item(
        &depth,
        Placement::IDENTITY,
        Crop::NONE,
        1.0,
    )];
    let seen = render(compositor, &items);
    let mut held = 0;
    for y in 35..65 {
        for x in 65..95 {
            if rgb(&seen, x, y)[0] > 0 {
                held += 1;
            }
        }
    }
    f64::from(held) / 900.0
}

/// ADR-0303 decision 4: a shadow map keeps a blended caster's fragments by a hash of
/// their alpha, so about that fraction of its texels hold it, where a view depth keeps
/// none under half alpha.
#[test]
fn a_shadow_map_keeps_a_faint_caster_in_part() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let glass = Material {
        base_color: [1.0, 1.0, 1.0, 0.3],
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..Material::default()
    };
    let view = depth_kept(compositor, glass.clone(), crate::DepthAlpha::Half);
    assert!(view < 0.01, "a view depth keeps none of it: {view}");
    let shadow = depth_kept(
        compositor,
        glass,
        crate::DepthAlpha::Hashed { opacity: 1.0 },
    );
    assert!(
        (0.15..0.45).contains(&shadow),
        "a shadow map keeps about 30% of it: {shadow}"
    );
}

/// ADR-0315 decision 1: a shadow map hashes an opaque caster by its item's opacity, so a
/// model faded to 30% casts about 30% of a shadow, and a glass one faded to half casts
/// about half what it would.
#[test]
fn a_shadow_map_keeps_a_faded_caster_in_part() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let opaque = Material {
        base_color: [1.0, 1.0, 1.0, 1.0],
        unlit: true,
        ..Material::default()
    };
    let whole = depth_kept(
        compositor,
        opaque.clone(),
        crate::DepthAlpha::Hashed { opacity: 1.0 },
    );
    assert!(whole > 0.99, "an unfaded caster casts all of it: {whole}");
    let faded = depth_kept(
        compositor,
        opaque.clone(),
        crate::DepthAlpha::Hashed { opacity: 0.3 },
    );
    assert!(
        (0.15..0.45).contains(&faded),
        "a caster faded to 30% casts about 30% of it: {faded}"
    );
    // Above 1 (brighter) it is held to 1: a whole shadow, not more.
    let bright = depth_kept(
        compositor,
        opaque,
        crate::DepthAlpha::Hashed { opacity: 2.0 },
    );
    assert!(
        bright > 0.99,
        "a brightened caster casts all of it: {bright}"
    );
    let glass = Material {
        base_color: [1.0, 1.0, 1.0, 0.6],
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..Material::default()
    };
    let faded_glass = depth_kept(
        compositor,
        glass,
        crate::DepthAlpha::Hashed { opacity: 0.5 },
    );
    assert!(
        (0.15..0.45).contains(&faded_glass),
        "60% glass faded to half casts about 30% of it: {faded_glass}"
    );
}

/// ADR-0315 decision 2: a floor mirror's view depth keeps every blended fragment that
/// shows, however faint, so the floor filter has a depth for faint glass; a fully clear
/// one leaves it to what is behind.
#[test]
fn a_mirror_depth_keeps_faint_glass() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let glass = |a: f32| Material {
        base_color: [1.0, 1.0, 1.0, a],
        unlit: true,
        alpha_mode: AlphaMode::Blend,
        ..Material::default()
    };
    let faint = depth_kept(compositor, glass(0.1), crate::DepthAlpha::Seen);
    assert!(
        faint > 0.99,
        "a mirror's depth keeps all of 10% glass: {faint}"
    );
    let clear = depth_kept(compositor, glass(0.0), crate::DepthAlpha::Seen);
    assert!(clear < 0.01, "and none of clear glass: {clear}");
}

/// ADR-0303 decision 5: the cards after a shared pass are drawn between its transparent
/// primitives by how far in front of the camera each is. A red card behind a blue glass
/// plane shows through the glass, tinted; a green card in front of the glass covers it.
#[test]
fn cards_are_drawn_between_the_transparent_primitives() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let red = compositor
        .upload_rgba8(1, 1, &[255, 0, 0, 255])
        .expect("a pixel uploads");
    let green = compositor
        .upload_rgba8(1, 1, &[0, 255, 0, 255])
        .expect("a pixel uploads");
    let glass = compositor
        .upload_model(&unlit_shape(Shape::Plane, [0.0, 0.0, 1.0, 0.5], true))
        .expect("uploads");
    let shared = [SharedModel {
        draw: ModelDraw {
            camera: Some(camera),
            ..shared_cube(&glass, boxed(80.0, 50.0, 120.0)).draw
        },
        ..shared_cube(&glass, boxed(80.0, 50.0, 120.0))
    }];
    fn card(image: &crate::Image, camera: SceneCamera, x: f32, depth: f32) -> Item<'_> {
        let mut geometry = boxed(x, 50.0, 24.0);
        geometry.depth_px = finite(depth);
        Item {
            camera: Some(camera),
            ..crate::tests::item(image, Placement::Geometry(geometry), Crop::NONE, 1.0)
        }
    }
    let cards = [
        card(&red, camera, 60.0, -40.0),
        card(&green, camera, 100.0, 40.0),
    ];
    let canvas = FrameSize::new(WIDTH, HEIGHT).expect("non-zero");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    compositor
        .draw_shared_models_with_cards(
            &layer,
            &shared,
            (None, &[]),
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &cards,
            },
        )
        .expect("the models and cards draw");
    let shown = [crate::tests::item(
        &layer,
        Placement::Legacy(crate::LegacyTransform::IDENTITY),
        Crop::NONE,
        1.0,
    )];
    let shot = render(compositor, &shown);
    let behind = rgb(&shot, 60, 50);
    assert!(
        behind[0] > 60 && behind[2] > 60,
        "the red card behind the glass shows through it, tinted blue: {behind:?}"
    );
    let front = rgb(&shot, 100, 50);
    assert!(
        front[1] > 240 && front[0] < 10 && front[2] < 10,
        "the green card in front of the glass covers it: {front:?}"
    );
    let glass_only = rgb(&shot, 80, 20);
    assert!(
        glass_only[2] > 60 && glass_only[0] < 10,
        "the glass alone is blue: {glass_only:?}"
    );
}

/// ADR-0303 decision 3: a faded item's copy of the scene depth is kept while faded items
/// draw, counted with the model targets, and let go once no pass has drawn one for
/// `IDLE_TICKS` ticks.
#[test]
fn a_faded_items_depth_copy_is_counted_and_let_go_once_idle() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let cube = compositor.upload_model(&coloured_cube()).expect("uploads");
    let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
    let whole = turned_pair(&cube, camera);
    let mut faded = turned_pair(&cube, camera);
    faded[0].opacity = 0.5;
    assert_eq!(compositor.set_model_antialiasing(1), 1);
    compositor
        .draw_shared_models_over(&layer, &whole)
        .expect("the models draw");
    compositor.end_tick();
    let baseline = compositor.held_for_models().0;
    compositor
        .draw_shared_models_over(&layer, &faded)
        .expect("the models draw");
    compositor.end_tick();
    assert_eq!(
        compositor.held_for_models().0,
        baseline + u64::from(WIDTH) * u64::from(HEIGHT) * 4,
        "the depth copy is counted while faded items draw"
    );
    // Only whole models from now on: the copy goes once idle.
    for _ in 0..=IDLE_TICKS {
        compositor
            .draw_shared_models_over(&layer, &whole)
            .expect("the models draw");
        compositor.end_tick();
    }
    assert_eq!(
        compositor.held_for_models().0,
        baseline,
        "the depth copy is let go once idle"
    );
}

/// #1986: a primitive's vertex buffer holds its positions, then the rest of each vertex.
#[test]
fn a_primitives_vertices_are_two_streams() {
    let stride = super::VERTEX_STRIDE as usize;
    let interleaved: Vec<u8> = (0..2 * stride).map(|b| b as u8).collect();
    let streams = super::vertex_streams(&interleaved);
    assert_eq!(streams.len(), interleaved.len());
    assert_eq!(&streams[..12], &interleaved[..12]);
    assert_eq!(&streams[12..24], &interleaved[stride..stride + 12]);
    assert_eq!(&streams[24..24 + stride - 12], &interleaved[12..stride]);
    assert_eq!(&streams[24 + stride - 12..], &interleaved[stride + 12..]);
}

/// #1986: an opaque primitive no rig or morph target moves draws its depth from its
/// positions alone, and the shared pass shows it as it shows one that can't: the cube
/// as a cutout that cuts nothing, drawn through the full pipelines, at one sample and
/// at four.
#[test]
fn a_lean_primitive_draws_as_a_full_one() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let camera = SceneCamera::framing(canvas());
    let opaque = coloured_cube();
    let cutout = |alpha_mode: AlphaMode| {
        let materials: Vec<Material> = opaque
            .materials()
            .iter()
            .map(|m| Material {
                alpha_mode,
                ..m.clone()
            })
            .collect();
        Model::new(opaque.primitives().to_vec(), materials, vec![]).expect("the cube builds")
    };
    let lean = compositor.upload_model(&opaque).expect("uploads");
    let full = compositor
        .upload_model(&cutout(AlphaMode::Mask { cutoff: 0.0 }))
        .expect("uploads");
    let lean_of = |model: &crate::GpuModel| model.inner.primitives[0].lean;
    assert!(lean_of(&lean), "an opaque cube is lean");
    assert!(!lean_of(&full), "a cutout reads its texture for depth");
    let blended = compositor
        .upload_model(&cutout(AlphaMode::Blend))
        .expect("uploads");
    assert!(
        !lean_of(&blended),
        "a blended one isn't drawn in the prepass"
    );
    for samples in [1, 4] {
        if compositor.set_model_antialiasing(samples) != samples {
            continue;
        }
        let draw = |compositor: &mut Compositor, model: &crate::GpuModel| {
            let layer = compositor.layer(WIDTH, HEIGHT).expect("a layer");
            compositor
                .draw_shared_models_over(&layer, &turned_pair(model, camera))
                .expect("the models draw");
            render(
                compositor,
                &[crate::tests::item(
                    &layer,
                    Placement::Legacy(crate::LegacyTransform::IDENTITY),
                    Crop::NONE,
                    1.0,
                )],
            )
        };
        let (got, want) = (draw(compositor, &lean), draw(compositor, &full));
        assert!(
            count(&got, FRONT) > 100,
            "the cubes show at {samples} samples"
        );
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                assert_eq!(
                    rgb(&got, x, y),
                    rgb(&want, x, y),
                    "({x}, {y}) at {samples} samples"
                );
            }
        }
    }
}
