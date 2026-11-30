//! Pixel checks on whatever adapter [`Compositor::open`] finds. With no adapter the test
//! writes a line and returns; in CI that is a failure, because the workflow installs one.

use std::io::Write;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use jstream_media::{ColorInfo, FrameSize, MediaTime, PixelFormat, Timebase, VideoFrameInfo};
use jstream_platform::{AdapterId, FrameSync, GpuContext, GpuFrame, PlatformError, SubmitLock};

use crate::{
    Color, Compositor, Crop, Image, Item, LegacyTransform, OpenOptions, Placement, RenderError,
    ResourceCache, Scene, Snapshot,
};

mod blend;
mod content;
mod minified;
mod three_d;

/// A compositor whose device drops before the WARP lock.
///
/// Fields drop in declaration order, so the device is destroyed while the lock is held
/// for as long as this value is kept whole. Splitting the fields apart drops them as
/// separate locals and can release the lock first.
pub(crate) struct Opened {
    pub(crate) compositor: Compositor,
    _lock: std::sync::MutexGuard<'static, ()>,
}

/// WARP (Microsoft Basic Render Driver) access-violates, `0xc0000005`, when several
/// tests create and drop Dx12 devices at once.
/// The GPU memory the device's allocator holds for allocations whose name is `label`,
/// in bytes, or `None` on a backend that reports none (`generate_allocator_report`).
pub(crate) fn allocated(compositor: &Compositor, label: &str) -> Option<u64> {
    let report = compositor.device().generate_allocator_report()?;
    Some(
        report
            .allocations
            .iter()
            .filter(|allocation| allocation.name == label)
            .map(|allocation| allocation.size)
            .sum(),
    )
}

pub(crate) fn open() -> Option<Opened> {
    let _lock = gpu_lock();
    match Compositor::open(OpenOptions::hardware()) {
        Ok(compositor) => {
            let _ = writeln!(
                std::io::stderr(),
                "jstream-render test adapter: {}",
                compositor.adapter_description()
            );
            Some(Opened { compositor, _lock })
        }
        Err(err) if err.is_no_adapter() => {
            if std::env::var_os("CI").is_some() {
                panic!("CI has no wgpu adapter: {err}");
            }
            let _ = writeln!(
                std::io::stderr(),
                "jstream-render: skipping GPU test, no adapter: {err}"
            );
            None
        }
        Err(err) => panic!("opening the compositor failed: {err}"),
    }
}

/// The `Rgba16Float` texels of `image` as floats, row by row, infinities and NaNs as
/// they are held.
pub(crate) fn read_linear(compositor: &Compositor, image: &Image) -> Vec<[f32; 4]> {
    let (width, height) = (image.width(), image.height());
    let row = width * 8;
    let stride =
        row.div_ceil(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT) * wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
    let device = compositor.device();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("linear test readback"),
        size: u64::from(stride * height),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        image.texture().as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(stride),
                rows_per_image: Some(height),
            },
        },
        wgpu::Extent3d {
            width,
            height,
            depth_or_array_layers: 1,
        },
    );
    crate::gpu::count_submit();
    compositor.queue().submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |result| {
        result.expect("the readback maps");
    });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("the device polls");
    let view = buffer.slice(..).get_mapped_range().expect("mapped");
    let mut texels = Vec::with_capacity((width * height) as usize);
    for y in 0..height as usize {
        let at = y * stride as usize;
        texels.extend(view[at..at + row as usize].chunks_exact(8).map(|t| {
            let half = |i: usize| half_to_f32(u16::from_le_bytes([t[2 * i], t[2 * i + 1]]));
            [half(0), half(1), half(2), half(3)]
        }));
    }
    texels
}

/// The value of IEEE 754 binary16 `bits`, infinities and NaN included.
pub(crate) fn half_to_f32(bits: u16) -> f32 {
    let sign = if bits & 0x8000 != 0 { -1.0 } else { 1.0 };
    let exponent = i32::from((bits >> 10) & 0x1f);
    let mantissa = f32::from(bits & 0x3ff);
    match exponent {
        0 => sign * mantissa * 2f32.powi(-24),
        31 if mantissa == 0.0 => sign * f32::INFINITY,
        31 => f32::NAN,
        _ => sign * (1.0 + mantissa / 1024.0) * 2f32.powi(exponent - 15),
    }
}

fn gpu_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::Mutex<()> = std::sync::Mutex::new(());
    LOCK.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

pub(crate) fn solid(
    compositor: &Compositor,
    width: u32,
    height: u32,
    rgba: [u8; 4],
) -> crate::Image {
    let pixel: Vec<u8> = std::iter::repeat_n(rgba, (width * height) as usize)
        .flatten()
        .collect();
    compositor
        .upload_rgba8(width, height, &pixel)
        .expect("invariant: the image bytes match")
}

fn draw(
    compositor: &mut Compositor,
    width: u32,
    height: u32,
    background: Color,
    items: &[Item<'_>],
) -> Snapshot {
    let scene = Scene {
        canvas: FrameSize::new(width, height).expect("invariant: the test canvas is non-zero"),
        background,
        items,
    };
    let output = compositor.render(&scene, true).expect("render");
    output
        .pixels()
        .expect("invariant: readback was requested")
        .clone()
}

pub(crate) fn near(snapshot: &Snapshot, x: u32, y: u32, expected: [u8; 4], tol: u8) {
    let pixel = snapshot
        .pixel(x, y)
        .expect("invariant: the sample is inside the canvas");
    for channel in 0..4 {
        let delta = pixel[channel].abs_diff(expected[channel]);
        assert!(
            delta <= tol,
            "pixel ({x}, {y}) is {pixel:?}, expected {expected:?} within {tol}"
        );
    }
}

pub(crate) fn item<'a>(
    image: &'a crate::Image,
    placement: Placement,
    crop: Crop,
    opacity: f32,
) -> Item<'a> {
    Item {
        image,
        placement,
        crop,
        opacity,
        blend: crate::BlendMode::Normal,
        visible: true,
        camera: None,
        depth_run: 0,
        depth: None,
        // A solid model. A test that composites a blended one sets this false.
        occludes: true,
    }
}

#[test]
fn background_only_fills_the_canvas() {
    let Some(mut opened) = open() else {
        return;
    };
    let snapshot = draw(&mut opened.compositor, 4, 3, Color::rgb(1.0, 0.0, 0.0), &[]);
    assert_eq!(
        (snapshot.width(), snapshot.height(), snapshot.rgba().len()),
        (4, 3, 48)
    );
    near(&snapshot, 0, 0, [255, 0, 0, 255], 0);
    near(&snapshot, 3, 2, [255, 0, 0, 255], 0);
}

#[test]
fn opaque_rect_stacks_over_the_background() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 8, 6, [255, 0, 0, 255]);
    let blue = solid(&opened.compositor, 4, 2, [0, 0, 255, 255]);
    let items = [
        item(&red, Placement::IDENTITY, Crop::NONE, 1.0),
        item(
            &blue,
            Placement::Legacy(LegacyTransform {
                position: [2.0, 2.0],
                ..LegacyTransform::IDENTITY
            }),
            Crop::NONE,
            1.0,
        ),
    ];
    let snapshot = draw(&mut opened.compositor, 8, 6, Color::BLACK, &items);
    near(&snapshot, 0, 0, [255, 0, 0, 255], 0);
    near(&snapshot, 3, 3, [0, 0, 255, 255], 0);
    near(&snapshot, 7, 5, [255, 0, 0, 255], 0);
}

#[test]
fn crop_keeps_the_uncut_texels() {
    let Some(mut opened) = open() else {
        return;
    };
    let mut pixels = Vec::new();
    for _row in 0..2 {
        for x in 0..4 {
            let rgba = if x < 2 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            pixels.extend_from_slice(&rgba);
        }
    }
    // 4x2, both rows red-red-green-green. Cropping the left half leaves green.
    let image = opened.compositor.upload_rgba8(4, 2, &pixels).unwrap();
    let items = [item(
        &image,
        Placement::IDENTITY,
        Crop {
            left: 2,
            top: 0,
            right: 0,
            bottom: 0,
        },
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 4, 2, Color::BLACK, &items);
    near(&snapshot, 0, 0, [0, 255, 0, 255], 0);
    near(&snapshot, 1, 1, [0, 255, 0, 255], 0);
    near(&snapshot, 2, 0, [0, 0, 0, 255], 0);
}

#[test]
fn an_image_is_placed_at_its_extent() {
    let Some(mut opened) = open() else {
        return;
    };
    // 8x4 texels, each row red for its first quarter and green for the rest, standing
    // for a 4x2 image (ADR-0073): it places as 4x2, and its crop counts in those pixels.
    let mut pixels = Vec::new();
    for _row in 0..4 {
        for x in 0..8 {
            let rgba = if x < 4 {
                [255, 0, 0, 255]
            } else {
                [0, 255, 0, 255]
            };
            pixels.extend_from_slice(&rgba);
        }
    }
    let mut image = opened.compositor.upload_rgba8(8, 4, &pixels).unwrap();
    assert_eq!(image.extent(), (8, 4));
    image.set_extent(FrameSize::new(4, 2).unwrap());
    assert_eq!((image.width(), image.height()), (8, 4));
    // One extent pixel off the left is two texels: what is left is one pixel of red
    // and two of green, three pixels wide.
    let items = [item(
        &image,
        Placement::IDENTITY,
        Crop {
            left: 1,
            top: 0,
            right: 0,
            bottom: 0,
        },
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 4, 2, Color::BLACK, &items);
    near(&snapshot, 0, 0, [255, 0, 0, 255], 0);
    near(&snapshot, 1, 1, [0, 255, 0, 255], 0);
    near(&snapshot, 2, 0, [0, 255, 0, 255], 0);
    near(&snapshot, 3, 1, [0, 0, 0, 255], 0);
}

#[test]
fn integer_scale_covers_the_destination() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let items = [item(
        &red,
        Placement::Legacy(LegacyTransform {
            scale: [2.0, 2.0],
            ..LegacyTransform::IDENTITY
        }),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 4, 4, Color::BLACK, &items);
    near(&snapshot, 0, 0, [255, 0, 0, 255], 1);
    near(&snapshot, 3, 3, [255, 0, 0, 255], 1);
}

#[test]
fn rotation_about_the_top_left_is_clockwise() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 20, 10, [255, 0, 0, 255]);
    let items = [item(
        &red,
        Placement::Legacy(LegacyTransform {
            position: [30.0, 30.0],
            rotation_deg: 90.0,
            ..LegacyTransform::IDENTITY
        }),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 64, 64, Color::BLACK, &items);
    // Interior of the rotated rectangle (x 20..30, y 30..50), and a pixel clearly outside it.
    near(&snapshot, 25, 40, [255, 0, 0, 255], 1);
    near(&snapshot, 40, 40, [0, 0, 0, 255], 0);
}

#[test]
fn half_opacity_blends_in_linear_light() {
    let Some(mut opened) = open() else {
        return;
    };
    let black = solid(&opened.compositor, 2, 2, [0, 0, 0, 255]);
    let items = [item(&black, Placement::IDENTITY, Crop::NONE, 0.5)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::WHITE, &items);
    let encoded = (linear_to_srgb(0.5) * 255.0).round() as u8;
    near(&snapshot, 1, 1, [encoded, encoded, encoded, 255], 2);
}

/// The review case: a 2x1 image, opaque red then fully transparent, drawn so a pixel
/// samples between the two texels. Filtering straight alpha would mix in the transparent
/// texel's black and resolve to red 188 at alpha 128 for the half-way sample; filtering
/// premultiplied texels keeps red at 255.
#[test]
fn transparent_edges_filter_without_a_dark_fringe() {
    let Some(mut opened) = open() else {
        return;
    };
    let image = opened
        .compositor
        .upload_rgba8(2, 1, &[255, 0, 0, 255, 0, 0, 0, 0])
        .expect("invariant: the image bytes match");

    // Half a pixel to the right: pixel 1's centre (x 1.5) samples u 0.5, half-way
    // between the texel centres.
    let offset = [item(
        &image,
        Placement::Legacy(LegacyTransform {
            position: [0.5, 0.0],
            ..LegacyTransform::IDENTITY
        }),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 3, 1, Color::TRANSPARENT, &offset);
    near(&snapshot, 1, 0, [255, 0, 0, 128], 2);

    // Twice as wide: pixel 1 is 3/4 red texel, pixel 2 is 1/4. Straight filtering would
    // give red 225 and 137 there.
    let scaled = [item(
        &image,
        Placement::Legacy(LegacyTransform {
            scale: [2.0, 1.0],
            ..LegacyTransform::IDENTITY
        }),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 4, 1, Color::TRANSPARENT, &scaled);
    near(&snapshot, 0, 0, [255, 0, 0, 255], 1);
    near(&snapshot, 1, 0, [255, 0, 0, 191], 2);
    near(&snapshot, 2, 0, [255, 0, 0, 64], 2);
    near(&snapshot, 3, 0, [0, 0, 0, 0], 1);
}

fn layer(compositor: &mut Compositor, width: u32, height: u32, items: &[Item<'_>]) -> Image {
    let scene = Scene {
        canvas: FrameSize::new(width, height).expect("invariant: the test canvas is non-zero"),
        background: Color::TRANSPARENT,
        items,
    };
    compositor.render_image(&scene).expect("render_image")
}

/// A nested scene: a transparent 4x4 scene with a red 2x2 square at (1, 1), rendered to
/// an image and placed at (2, 2) in a black 8x8 scene. The square lands at (3, 3) and
/// the inner scene's transparent pixels show the outer background.
#[test]
fn a_rendered_image_places_like_its_scene() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let at_one = Placement::Legacy(LegacyTransform {
        position: [1.0, 1.0],
        ..LegacyTransform::IDENTITY
    });
    let inner = layer(
        &mut opened.compositor,
        4,
        4,
        &[item(&red, at_one, Crop::NONE, 1.0)],
    );
    assert_eq!((inner.width(), inner.height()), (4, 4));
    assert_eq!(inner.texture().format(), wgpu::TextureFormat::Rgba16Float);

    // Another render in between must not touch the image's texels.
    let white = solid(&opened.compositor, 1, 1, [255, 255, 255, 255]);
    let _ = draw(
        &mut opened.compositor,
        8,
        8,
        Color::WHITE,
        &[item(&white, Placement::IDENTITY, Crop::NONE, 1.0)],
    );

    let placed = [item(
        &inner,
        Placement::Legacy(LegacyTransform {
            position: [2.0, 2.0],
            ..LegacyTransform::IDENTITY
        }),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 8, 8, Color::BLACK, &placed);
    for (x, y) in [(3, 3), (4, 3), (3, 4), (4, 4)] {
        near(&snapshot, x, y, [255, 0, 0, 255], 0);
    }
    for (x, y) in [(0, 0), (2, 2), (5, 5), (5, 3), (7, 7)] {
        near(&snapshot, x, y, [0, 0, 0, 255], 0);
    }
}

/// A rendered image is premultiplied linear light: half-opaque black inside the nested
/// scene, placed over white, blends exactly as the same item drawn directly would.
#[test]
fn a_rendered_image_keeps_partial_alpha_in_linear_light() {
    let Some(mut opened) = open() else {
        return;
    };
    let black = solid(&opened.compositor, 2, 2, [0, 0, 0, 255]);
    let inner = layer(
        &mut opened.compositor,
        2,
        2,
        &[item(&black, Placement::IDENTITY, Crop::NONE, 0.5)],
    );
    let placed = [item(&inner, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::WHITE, &placed);
    let encoded = (linear_to_srgb(0.5) * 255.0).round() as u8;
    near(&snapshot, 1, 1, [encoded, encoded, encoded, 255], 2);
}

/// Nesting twice: a rendered image placed in a scene that is itself rendered to an
/// image, scaled by 2 at each level.
#[test]
fn rendered_images_nest() {
    let Some(mut opened) = open() else {
        return;
    };
    let green = solid(&opened.compositor, 1, 1, [0, 255, 0, 255]);
    let double = Placement::Legacy(LegacyTransform {
        scale: [2.0, 2.0],
        ..LegacyTransform::IDENTITY
    });
    let deepest = layer(
        &mut opened.compositor,
        1,
        1,
        &[item(&green, Placement::IDENTITY, Crop::NONE, 1.0)],
    );
    let middle = layer(
        &mut opened.compositor,
        2,
        2,
        &[item(&deepest, double, Crop::NONE, 1.0)],
    );
    let placed = [item(&middle, double, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 6, 6, Color::BLACK, &placed);
    for (x, y) in [(0, 0), (1, 2), (3, 3)] {
        near(&snapshot, x, y, [0, 255, 0, 255], 0);
    }
    for (x, y) in [(4, 4), (5, 0), (0, 5)] {
        near(&snapshot, x, y, [0, 0, 0, 255], 0);
    }
}

/// A rendered image belongs to its compositor like an upload does.
#[test]
fn a_rendered_image_is_refused_by_another_compositor() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 1, 1, [255, 0, 0, 255]);
    let inner = layer(
        &mut opened.compositor,
        1,
        1,
        &[item(&red, Placement::IDENTITY, Crop::NONE, 1.0)],
    );
    let mut other = opened.compositor.sibling();
    let scene = Scene {
        canvas: FrameSize::new(1, 1).expect("invariant: non-zero"),
        background: Color::BLACK,
        items: &[item(&inner, Placement::IDENTITY, Crop::NONE, 1.0)],
    };
    assert!(matches!(
        other.render_image(&scene),
        Err(RenderError::Invalid { what: "image", .. })
    ));
}

/// An opaque import reads every texel's alpha as 1, so half-transparent red over black
/// is full red, as a capture should draw (#451), still faded by the item's opacity. A
/// filter over it sees an opaque input too.
#[test]
fn an_opaque_import_ignores_the_textures_alpha() {
    let Some(mut opened) = open() else {
        return;
    };
    let srgb = srgb_texture(&opened.compositor, 2, 2, [255, 0, 0, 128]);
    let image = opened.compositor.import_opaque(srgb, None).unwrap();
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::BLACK, &items);
    near(&snapshot, 1, 1, [255, 0, 0, 255], 2);
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 0.5)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::BLACK, &items);
    let red = (linear_to_srgb(0.5) * 255.0).round() as u8;
    near(&snapshot, 1, 1, [red, 0, 0, 255], 2);

    let mut identity = crate::filter::testing::filter("color_correction", serde_json::json!({}));
    let out = crate::filter::testing::run(&mut opened, &mut identity, &image, 0.0);
    near(&out, 1, 1, [255, 0, 0, 255], 2);
}

/// An imported sRGB texture is straight alpha, so at a texel centre half-transparent red
/// over black is linear red 0.5, not the full red a premultiplied read would give.
#[test]
fn an_imported_texture_is_read_as_straight_alpha() {
    let Some(mut opened) = open() else {
        return;
    };
    let srgb = srgb_texture(&opened.compositor, 2, 2, [255, 0, 0, 128]);
    let image = opened.compositor.import(srgb, None).unwrap();
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::BLACK, &items);
    let alpha = 128.0 / 255.0;
    let red = (linear_to_srgb(alpha) * 255.0).round() as u8;
    near(&snapshot, 1, 1, [red, 0, 0, 255], 2);
}

/// A browser page's texture holds sRGB code values already multiplied by alpha. Read
/// that way, half-transparent red over white keeps full red and lets half the white
/// through in linear light; reading it as straight alpha would darken the red twice.
/// The same texture is refused as a straight import, and an sRGB one as premultiplied.
#[test]
fn a_premultiplied_import_is_unpremultiplied_before_decoding() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    // Straight sRGB red at alpha 128, premultiplied in code values: 255 * 128 / 255.
    let texture = unorm_texture(compositor, 2, 2, [128, 0, 0, 128]);
    let image = compositor
        .import_premultiplied(texture.clone(), None)
        .expect("a Unorm texture imports premultiplied");
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(compositor, 2, 2, Color::WHITE, &items);
    let alpha = 128.0 / 255.0;
    let white = (linear_to_srgb(1.0 - alpha) * 255.0).round() as u8;
    near(&snapshot, 1, 1, [255, white, white, 255], 2);

    assert!(matches!(
        compositor.import(texture, None),
        Err(RenderError::UnsupportedFormat { .. })
    ));
    let srgb = srgb_texture(compositor, 2, 2, [255, 0, 0, 128]);
    assert!(matches!(
        compositor.import_premultiplied(srgb, None),
        Err(RenderError::UnsupportedFormat { .. })
    ));
}

/// A frame the cache imported one way is replaced, not reused, when the same key is
/// imported the other way.
#[test]
fn the_cache_keeps_premultiplied_and_straight_imports_apart() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&'static str> = ResourceCache::new();
    let info = VideoFrameInfo {
        size: FrameSize::new(2, 2).unwrap(),
        format: PixelFormat::Bgra8,
        color: ColorInfo::default(),
        pts: MediaTime::zero(Timebase::NANOS),
    };
    let page = GpuFrame::new(
        unorm_texture(compositor, 2, 2, [0, 0, 255, 255]),
        info,
        Arc::new(CountSync(Arc::new(AtomicUsize::new(0)))),
    );
    cache.begin_frame();
    let image = cache
        .import_premultiplied(compositor, &"page", &page)
        .expect("import");
    let items = [item(image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(compositor, 2, 2, Color::BLACK, &items);
    near(&snapshot, 0, 0, [0, 0, 255, 255], 1);
    drop(cache.end_frame(compositor));

    // The same key, now a straight import: a new image, and the first one retires.
    let (straight, _) = counted_frame(compositor, 2, 2, [0, 255, 0, 255]);
    let (pixel, early) = show_as(compositor, &mut cache, "page", &straight);
    assert_eq!(pixel, [0, 255, 0, 255]);
    assert_eq!((cache.live(), cache.kept_imports(&"page")), (1, 0));
    compositor
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let late = cache.reclaim().map_or(0, |freed| freed.len());
    assert_eq!(early + late, 1, "the premultiplied import retired");
}

#[test]
fn an_image_from_another_compositor_is_refused() {
    let Some(opened) = open() else {
        return;
    };
    // Same device, as two `on_context` calls would make, so no second device is created
    // under the WARP lock. Declared after `opened`, so it drops first.
    let mut other = opened.compositor.sibling();
    let image = solid(&opened.compositor, 1, 1, [255, 0, 0, 255]);
    for visible in [true, false] {
        let items = [Item {
            visible,
            ..item(&image, Placement::IDENTITY, Crop::NONE, 1.0)
        }];
        let scene = Scene {
            canvas: FrameSize::new(1, 1).unwrap(),
            background: Color::BLACK,
            items: &items,
        };
        assert!(
            matches!(
                other.render(&scene, false),
                Err(RenderError::Invalid { what: "image", .. })
            ),
            "visible = {visible}"
        );
    }
}

#[test]
fn hidden_and_fully_cropped_items_draw_nothing() {
    let Some(mut opened) = open() else {
        return;
    };
    let green = solid(&opened.compositor, 4, 4, [0, 255, 0, 255]);
    let hidden = Item {
        visible: false,
        ..item(&green, Placement::IDENTITY, Crop::NONE, 1.0)
    };
    let cropped = item(
        &green,
        Placement::IDENTITY,
        Crop {
            left: 2,
            top: 0,
            right: 2,
            bottom: 0,
        },
        1.0,
    );
    let snapshot = draw(
        &mut opened.compositor,
        4,
        4,
        Color::rgb(0.0, 0.0, 1.0),
        &[hidden, cropped],
    );
    near(&snapshot, 1, 1, [0, 0, 255, 255], 0);
}

#[test]
fn bad_opacity_and_short_images_are_refused() {
    let Some(mut opened) = open() else {
        return;
    };
    let image = solid(&opened.compositor, 1, 1, [255, 0, 0, 255]);
    let scene = Scene {
        canvas: FrameSize::new(1, 1).unwrap(),
        background: Color::BLACK,
        items: &[item(&image, Placement::IDENTITY, Crop::NONE, 4.5)],
    };
    assert!(matches!(
        opened.compositor.render(&scene, false),
        Err(RenderError::Invalid {
            what: "opacity",
            ..
        })
    ));
    assert!(matches!(
        opened.compositor.upload_rgba8(2, 2, &[0, 0, 0, 255]),
        Err(RenderError::ImageBytes { .. })
    ));
    assert!(matches!(
        opened.compositor.upload_rgba8(0, 1, &[]),
        Err(RenderError::Invalid { what: "image", .. })
    ));
}

#[test]
fn a_gpu_frame_is_staged_once_and_a_hidden_one_is_not() {
    let Some(mut opened) = open() else {
        return;
    };
    let srgb = srgb_texture(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let count = Arc::new(AtomicUsize::new(0));
    let info = VideoFrameInfo {
        size: FrameSize::new(2, 2).unwrap(),
        format: PixelFormat::Rgba8,
        color: ColorInfo {
            range: jstream_media::ColorRange::Full,
            ..ColorInfo::default()
        },
        pts: MediaTime::zero(Timebase::NANOS),
    };
    let frame = GpuFrame::new(srgb, info, Arc::new(CountSync(Arc::clone(&count))));
    let image = opened.compositor.import_frame(&frame).unwrap();
    let items = [
        item(&image, Placement::IDENTITY, Crop::NONE, 1.0),
        item(
            &image,
            Placement::Legacy(LegacyTransform {
                position: [1.0, 0.0],
                ..LegacyTransform::IDENTITY
            }),
            Crop::NONE,
            1.0,
        ),
    ];
    let snapshot = draw(&mut opened.compositor, 4, 2, Color::BLACK, &items);
    near(&snapshot, 0, 0, [255, 0, 0, 255], 1);
    assert_eq!(
        count.load(Ordering::SeqCst),
        1,
        "one submit stages the hold once"
    );

    count.store(0, Ordering::SeqCst);
    let hidden = Item {
        visible: false,
        ..item(&image, Placement::IDENTITY, Crop::NONE, 1.0)
    };
    let _ = draw(&mut opened.compositor, 4, 2, Color::BLACK, &[hidden]);
    assert_eq!(
        count.load(Ordering::SeqCst),
        0,
        "a hidden item is not staged"
    );
}

/// A readback too large for a buffer fails before any hold is staged, so the scene's
/// frame is neither armed on a later submit nor kept by the compositor (#391).
#[test]
fn a_refused_readback_stages_and_keeps_no_hold() {
    let Some(mut opened) = open() else {
        return;
    };
    let srgb = srgb_texture(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let count = Arc::new(AtomicUsize::new(0));
    let sync: Arc<dyn FrameSync> = Arc::new(CountSync(Arc::clone(&count)));
    let info = VideoFrameInfo {
        size: FrameSize::new(2, 2).unwrap(),
        format: PixelFormat::Rgba8,
        color: ColorInfo::default(),
        pts: MediaTime::zero(Timebase::NANOS),
    };
    let frame = GpuFrame::new(srgb, info, Arc::clone(&sync));
    let image = opened.compositor.import_frame(&frame).unwrap();
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let scene = Scene {
        canvas: FrameSize::new(4, 2).unwrap(),
        background: Color::BLACK,
        items: &items,
    };
    let holders = Arc::strong_count(&sync);
    // Two rows padded to 256 bytes need 512; the vertex buffer fits in less.
    opened.compositor.cap_buffer_size(511);
    assert!(matches!(
        opened.compositor.render(&scene, true),
        Err(RenderError::Readback { .. })
    ));
    assert_eq!(count.load(Ordering::SeqCst), 0, "nothing was staged");
    assert_eq!(
        Arc::strong_count(&sync),
        holders,
        "the compositor keeps no hold after the error"
    );

    // Without readback the same scene renders, staging the hold once.
    opened.compositor.render(&scene, false).expect("render");
    assert_eq!(count.load(Ordering::SeqCst), 1);
    assert_eq!(Arc::strong_count(&sync), holders);
}

/// A [`FrameSync`] that records, each time it is staged, whether `lock` was held then.
#[derive(Debug)]
pub(crate) struct LockSync {
    pub(crate) lock: SubmitLock,
    pub(crate) held: std::sync::Mutex<Vec<bool>>,
}

impl FrameSync for LockSync {
    fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
        let held = self.lock.try_lock().is_none();
        self.held
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(held);
        Ok(())
    }
}

/// On a platform context, render holds the context's submit lock while it stages a
/// frame and lets it go after the submit, so a platform thread that submits on the same
/// queue under that lock can't take the staged wait and signal (#667).
#[test]
fn a_frame_is_staged_under_the_contexts_submit_lock() {
    let Some(opened) = open() else {
        return;
    };
    // The opened compositor's device as a platform context, so no second device is
    // created under the WARP lock. Declared after `opened`, so it drops first.
    let context = GpuContext::new(
        opened.compositor.adapter().clone(),
        opened.compositor.device().clone(),
        opened.compositor.queue().clone(),
        AdapterId {
            luid: None,
            vendor: 0,
        },
        None,
    );
    let mut compositor = Compositor::on_context(&context);
    let sync = Arc::new(LockSync {
        lock: context.submit_lock().clone(),
        held: std::sync::Mutex::new(Vec::new()),
    });
    let info = VideoFrameInfo {
        size: FrameSize::new(2, 2).unwrap(),
        format: PixelFormat::Rgba8,
        color: ColorInfo::default(),
        pts: MediaTime::zero(Timebase::NANOS),
    };
    let srgb = srgb_texture(&compositor, 2, 2, [255, 0, 0, 255]);
    let frame = GpuFrame::new(srgb, info, Arc::clone(&sync) as Arc<dyn FrameSync>);
    let image = compositor.import_frame(&frame).unwrap();
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let scene = Scene {
        canvas: FrameSize::new(2, 2).unwrap(),
        background: Color::BLACK,
        items: &items,
    };
    compositor
        .render(&scene, true)
        .expect("render with readback");
    compositor.render(&scene, false).expect("render");
    let layer = compositor.layer(2, 2).expect("layer");
    compositor
        .render_into(&scene, &layer)
        .expect("render into a layer");
    assert_eq!(
        *sync.held.lock().unwrap(),
        [true, true, true],
        "each stage happened with the context's submit lock held"
    );
    assert!(
        context.submit_lock().try_lock().is_some(),
        "render lets the lock go after its submit"
    );
}

/// A straight-alpha `Rgba8UnormSrgb` texture, the kind `import` takes, filled with one colour.
pub(crate) fn srgb_texture(
    compositor: &Compositor,
    width: u32,
    height: u32,
    rgba: [u8; 4],
) -> wgpu::Texture {
    let pixels: Vec<[u8; 4]> = std::iter::repeat_n(rgba, (width * height) as usize).collect();
    srgb_texture_of(compositor, width, &pixels)
}

/// A `Rgba8UnormSrgb` texture `width` wide holding `pixels`, row by row.
pub(crate) fn srgb_texture_of(
    compositor: &Compositor,
    width: u32,
    pixels: &[[u8; 4]],
) -> wgpu::Texture {
    let height = u32::try_from(pixels.len()).expect("small") / width;
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = compositor
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-test-srgb"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8UnormSrgb,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
    let pixels: Vec<u8> = pixels.iter().flatten().copied().collect();
    compositor.queue().write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        size,
    );
    texture
}

/// A `Rgba8Unorm` texture of one colour, `rgba` given as code values.
pub(crate) fn unorm_texture(
    compositor: &Compositor,
    width: u32,
    height: u32,
    rgba: [u8; 4],
) -> wgpu::Texture {
    let size = wgpu::Extent3d {
        width,
        height,
        depth_or_array_layers: 1,
    };
    let texture = compositor
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-test-unorm"),
            size,
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
    let pixels: Vec<u8> = std::iter::repeat_n(rgba, (width * height) as usize)
        .flatten()
        .collect();
    compositor.queue().write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(width * 4),
            rows_per_image: Some(height),
        },
        size,
    );
    texture
}

/// A [`FrameSync`] that counts how many times it is staged.
pub(crate) struct CountSync(pub(crate) Arc<AtomicUsize>);

impl std::fmt::Debug for CountSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountSync")
            .field("count", &self.0.load(Ordering::Relaxed))
            .finish()
    }
}

impl FrameSync for CountSync {
    fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
        self.0.fetch_add(1, Ordering::SeqCst);
        Ok(())
    }
}

/// IEC 61966-2-1, the encode the sRGB target applies. Independent of [`crate::color`].
fn linear_to_srgb(c: f32) -> f32 {
    if c <= 0.0031308 {
        12.92 * c
    } else {
        1.055 * c.powf(1.0 / 2.4) - 0.055
    }
}

/// A layer drawn into again keeps its texture and shows only the newest composite.
#[test]
fn a_layer_is_redrawn_in_place() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let blue = solid(&opened.compositor, 1, 1, [0, 0, 255, 255]);
    let target = opened.compositor.layer(2, 2).expect("layer");
    let canvas = FrameSize::new(2, 2).expect("invariant: non-zero");
    let first = [item(&red, Placement::IDENTITY, Crop::NONE, 1.0)];
    opened
        .compositor
        .render_into(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &first,
            },
            &target,
        )
        .expect("first composite");
    let placed = [item(&target, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::BLACK, &placed);
    near(&snapshot, 1, 1, [255, 0, 0, 255], 0);

    // The second composite clears the layer: red must not show through.
    let second = [item(&blue, Placement::IDENTITY, Crop::NONE, 1.0)];
    opened
        .compositor
        .render_into(
            &Scene {
                canvas,
                background: Color::TRANSPARENT,
                items: &second,
            },
            &target,
        )
        .expect("second composite");
    let snapshot = draw(&mut opened.compositor, 2, 2, Color::BLACK, &placed);
    near(&snapshot, 0, 0, [0, 0, 255, 255], 0);
    near(&snapshot, 1, 1, [0, 0, 0, 255], 0);
}

/// A layer refuses to be drawn into while the scene places it, at another size, or
/// when it is not a layer at all.
#[test]
fn render_into_refuses_a_bad_target() {
    let Some(mut opened) = open() else {
        return;
    };
    let target = opened.compositor.layer(2, 2).expect("layer");
    let upload = solid(&opened.compositor, 2, 2, [255, 0, 0, 255]);
    let canvas = FrameSize::new(2, 2).expect("invariant: non-zero");
    let itself = [item(&target, Placement::IDENTITY, Crop::NONE, 1.0)];
    let cases: [(&[Item<'_>], FrameSize, &Image); 3] = [
        (&itself, canvas, &target),
        (
            &[],
            FrameSize::new(3, 2).expect("invariant: non-zero"),
            &target,
        ),
        (&[], canvas, &upload),
    ];
    for (items, canvas, target) in cases {
        let scene = Scene {
            canvas,
            background: Color::TRANSPARENT,
            items,
        };
        assert!(matches!(
            opened.compositor.render_into(&scene, target),
            Err(RenderError::Invalid { what: "layer", .. })
        ));
    }
    assert!(matches!(
        opened.compositor.layer(0, 2),
        Err(RenderError::Invalid { what: "layer", .. })
    ));
}

/// A view depth (a light's shadow map, 2048 texels square in a scene) makes no backdrop
/// and no scene depth at its size, since its pass reads neither: the backdrop only
/// grows, so one made at a shadow map's size stayed after shadows went off (#1896).
#[test]
fn a_view_depth_leaves_the_scene_targets_at_the_canvas_size() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    compositor.set_blending(jstream_protocol::Blending::Srgb);
    let scene = |side: u32| Scene {
        canvas: FrameSize::new(side, side).expect("invariant: non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    let colour = compositor.layer(8, 8).expect("layer");
    compositor
        .render_into(&scene(8), &colour)
        .expect("a layer takes a scene");
    let held = (compositor.backdrop_size(), compositor.held_scene_depths());
    assert_eq!(held.0, Some((8, 8)), "an sRGB composite reads a backdrop");
    let map = compositor.depth_layer(64, 64).expect("depth layer");
    compositor
        .render_view_depth(&scene(64), &map)
        .expect("a depth layer takes a view depth");
    assert_eq!(
        (compositor.backdrop_size(), compositor.held_scene_depths()),
        held
    );
}

/// A depth layer has one channel, takes only the depth draws, and a colour layer takes
/// none of them.
#[test]
fn a_depth_layer_takes_only_depth_draws() {
    let Some(mut opened) = open() else {
        return;
    };
    let depth = opened.compositor.depth_layer(2, 2).expect("depth layer");
    let colour = opened.compositor.layer(2, 2).expect("layer");
    assert!(depth.is_depth_layer() && !colour.is_depth_layer());
    assert_eq!(depth.texture().format(), wgpu::TextureFormat::R16Float);
    let scene = Scene {
        canvas: FrameSize::new(2, 2).expect("invariant: non-zero"),
        background: Color::TRANSPARENT,
        items: &[],
    };
    opened
        .compositor
        .render_view_depth(&scene, &depth)
        .expect("a depth layer takes a view depth");
    opened
        .compositor
        .render_into(&scene, &colour)
        .expect("a layer takes a scene");
    assert!(matches!(
        opened.compositor.render_view_depth(&scene, &colour),
        Err(RenderError::Invalid { what: "layer", .. })
    ));
    assert!(matches!(
        opened.compositor.render_into(&scene, &depth),
        Err(RenderError::Invalid { what: "layer", .. })
    ));
    assert!(matches!(
        opened.compositor.depth_layer(2, 0),
        Err(RenderError::Invalid { what: "layer", .. })
    ));
}

/// The cache keeps a depth layer by key while its size holds, and a key that held the
/// other kind of layer gets a new texture of the kind asked for.
#[test]
fn the_cache_keeps_depth_layers_apart_from_layers() {
    let Some(opened) = open() else {
        return;
    };
    let compositor = &opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    cache.begin_frame();
    let first = cache
        .depth_layer(compositor, &"depth", 2, 2)
        .expect("depth layer")
        .texture()
        .clone();
    let same = cache
        .depth_layer(compositor, &"depth", 2, 2)
        .expect("depth layer")
        .texture()
        .clone();
    assert!(same == first);
    let resized = cache
        .depth_layer(compositor, &"depth", 4, 2)
        .expect("depth layer");
    assert!(resized.is_depth_layer() && resized.texture() != &first);
    let colour = cache.layer(compositor, &"depth", 4, 2).expect("layer");
    assert!(!colour.is_depth_layer());
    let back = cache
        .depth_layer(compositor, &"depth", 4, 2)
        .expect("depth layer");
    assert!(back.is_depth_layer());
    drop(cache.end_frame(compositor));
}

/// Rewriting an upload keeps its texture and changes what it shows; a layer is refused.
#[test]
fn an_upload_is_rewritten_in_place() {
    let Some(mut opened) = open() else {
        return;
    };
    let image = solid(&opened.compositor, 1, 1, [255, 0, 0, 255]);
    let before = image.texture().clone();
    opened
        .compositor
        .rewrite_rgba8(&image, &[0, 255, 0, 255])
        .expect("rewrite");
    assert!(image.texture() == &before);
    let placed = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(&mut opened.compositor, 1, 1, Color::BLACK, &placed);
    near(&snapshot, 0, 0, [0, 255, 0, 255], 0);

    assert!(matches!(
        opened.compositor.rewrite_rgba8(&image, &[0, 0, 0]),
        Err(RenderError::ImageBytes { .. })
    ));
    let target = opened.compositor.layer(1, 1).expect("layer");
    assert!(matches!(
        opened.compositor.rewrite_rgba8(&target, &[0, 0, 0, 255]),
        Err(RenderError::Invalid { what: "image", .. })
    ));
}

/// The cache reuses a texture while the key's size holds, rewrites it for a new
/// version, and replaces it for a new size.
#[test]
fn the_cache_reuses_textures_by_key() {
    let Some(opened) = open() else {
        return;
    };
    let compositor = &opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    cache.begin_frame();
    let first = cache
        .upload(compositor, &"a", 1, 1, 1, &[255, 0, 0, 255])
        .expect("upload")
        .texture()
        .clone();
    let layer = cache
        .layer(compositor, &"layer", 2, 2)
        .expect("layer")
        .texture()
        .clone();
    drop(cache.end_frame(compositor));

    cache.begin_frame();
    let same = cache
        .upload(compositor, &"a", 1, 1, 1, &[0, 0, 0, 0])
        .expect("same version")
        .texture()
        .clone();
    let rewritten = cache
        .upload(compositor, &"a", 2, 1, 1, &[0, 255, 0, 255])
        .expect("new version")
        .texture()
        .clone();
    let same_layer = cache
        .layer(compositor, &"layer", 2, 2)
        .expect("layer")
        .texture()
        .clone();
    assert!(same == first && rewritten == first && same_layer == layer);
    assert_eq!(cache.pending(), 0);

    let resized = cache
        .upload(compositor, &"a", 3, 2, 1, &[0; 8])
        .expect("new size")
        .texture()
        .clone();
    assert!(resized != first);
    assert_eq!((cache.live(), cache.pending()), (2, 1));
}

/// Draws `image` once in a 512 × 512 canvas, as a `side`-pixel square or, with `three_d`,
/// tilted, and returns the pixel at its centre.
fn draw_square(compositor: &mut Compositor, image: &Image, side: f32, three_d: bool) -> [u8; 4] {
    let (tilt, perspective) = if three_d {
        (30.0, Some(800.0))
    } else {
        (0.0, None)
    };
    let geometry = three_d::geometry(
        (256.0, 256.0),
        (side, side),
        0.0,
        tilt,
        0.0,
        0.0,
        perspective,
    );
    let items = [item(image, Placement::Geometry(geometry), Crop::NONE, 1.0)];
    let shot = draw(compositor, 512, 512, Color::BLACK, &items);
    shot.pixel(256, 256).expect("inside")
}

/// A 512² frame, its left half red and its right half blue.
fn halves() -> Vec<u8> {
    (0..512 * 512)
        .flat_map(|i| {
            if i % 512 < 256 {
                [255, 0, 0, 255]
            } else {
                [0, 0, 255, 255]
            }
        })
        .collect()
}

/// An upload only items draw is held at the size they drew it at the frame before
/// (#1139): whole at first, a quarter each way once drawn at an eighth, the same size
/// while it stays about that small, whole again once drawn large or in 3D. It is placed
/// at its frame's size throughout, and looks as the whole frame does. A new entry starts
/// at the size its placement was planned to need.
#[test]
fn the_cache_holds_an_upload_at_the_size_it_is_drawn() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    cache.draw_uploads_small(true);
    let rgba = halves();
    let frame =
        |cache: &mut ResourceCache<&str>, compositor: &mut Compositor, version, side, three_d| {
            cache.begin_frame();
            let image = cache
                .upload_drawn(compositor, &"still", version, (512, 512), &rgba, 0.0)
                .expect("uploads")
                .clone();
            let centre = draw_square(compositor, &image, side, three_d);
            drop(cache.end_frame(compositor));
            (
                (image.width(), image.height()),
                image.extent(),
                centre,
                image.texture().clone(),
            )
        };
    let (size, extent, _, _) = frame(&mut cache, compositor, 1, 64.0, false);
    assert_eq!((size, extent), ((512, 512), (512, 512)), "whole at first");
    let (size, extent, centre, small) = frame(&mut cache, compositor, 1, 64.0, false);
    assert_eq!(
        (size, extent),
        ((128, 128), (512, 512)),
        "a quarter once drawn at an eighth"
    );
    // The left half's red reaches the centre's left; the centre's own pixel is the
    // boundary, so only its being red or blue (not black) is checked.
    assert!(
        centre[3] == 255 && centre[1] == 0 && centre[0] + centre[2] > 200,
        "{centre:?}"
    );
    let (size, _, _, same) = frame(&mut cache, compositor, 1, 80.0, false);
    assert_eq!(size, (128, 128), "drawn a little larger: the same upload");
    assert!(same == small);
    // A new version refills the small texture in place.
    let (size, _, _, rewritten) = frame(&mut cache, compositor, 2, 80.0, false);
    assert!(size == (128, 128) && rewritten == small);
    let (size, _, _, _) = frame(&mut cache, compositor, 2, 400.0, false);
    assert_eq!(size, (128, 128), "this frame still draws what it held");
    let (size, _, _, _) = frame(&mut cache, compositor, 2, 400.0, false);
    assert_eq!(size, (512, 512), "whole again once drawn large");
    frame(&mut cache, compositor, 2, 64.0, false);
    let (size, _, _, _) = frame(&mut cache, compositor, 2, 32.0, true);
    assert_eq!(size, (128, 128), "small again");
    let (size, _, _, _) = frame(&mut cache, compositor, 2, 32.0, true);
    assert_eq!(size, (512, 512), "a 3D placement needs every texel");
    // A new entry starts at what its placement was planned to need.
    cache.begin_frame();
    let planned = cache
        .upload_drawn(compositor, &"planned", 1, (512, 512), &rgba, 0.1)
        .expect("uploads");
    assert_eq!(
        (planned.width(), planned.height(), planned.extent()),
        (64, 64, (512, 512))
    );
}

/// A layer for a picture only items place is held at the size they drew it at the
/// frame before (ADR-0249), as an upload is: whole at first, a quarter each way once
/// drawn at an eighth, smaller too once drawn small in 3D (unlike an upload), whole
/// again once drawn large. It is placed at its picture's size throughout, and looks as
/// the whole picture does. A new entry starts at what its placement was planned to
/// need, and a cache that doesn't draw small holds it whole.
#[test]
fn the_cache_holds_a_layer_at_the_size_it_is_drawn() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    cache.draw_uploads_small(true);
    let picture = FrameSize::new(512, 512).expect("a size");
    let rgba = halves();
    let source = compositor.upload_rgba8(512, 512, &rgba).expect("uploads");
    let frame = |cache: &mut ResourceCache<&str>, compositor: &mut Compositor, side, three_d| {
        cache.begin_frame();
        let image = cache
            .layer_drawn(compositor, &"nested", picture, 0.0)
            .expect("a layer")
            .clone();
        // The picture drawn into the layer at its own size, as a nested scene is.
        let (width, height) = (image.width(), image.height());
        let placed = [item(
            &source,
            Placement::Legacy(LegacyTransform {
                scale: [width as f32 / 512.0, height as f32 / 512.0],
                ..LegacyTransform::IDENTITY
            }),
            Crop::NONE,
            1.0,
        )];
        let canvas = FrameSize::new(width, height).expect("a size");
        compositor
            .render_into(
                &Scene {
                    canvas,
                    background: Color::TRANSPARENT,
                    items: &placed,
                },
                &image,
            )
            .expect("draws");
        let centre = draw_square(compositor, &image, side, three_d);
        drop(cache.end_frame(compositor));
        ((width, height), image.extent(), centre)
    };
    let (size, extent, _) = frame(&mut cache, compositor, 64.0, false);
    assert_eq!((size, extent), ((512, 512), (512, 512)), "whole at first");
    let (size, extent, centre) = frame(&mut cache, compositor, 64.0, false);
    assert_eq!(
        (size, extent),
        ((128, 128), (512, 512)),
        "a quarter once drawn at an eighth"
    );
    assert!(
        centre[3] == 255 && centre[1] == 0 && centre[0] + centre[2] > 200,
        "{centre:?}"
    );
    let (size, _, _) = frame(&mut cache, compositor, 80.0, false);
    assert_eq!(size, (128, 128), "drawn a little larger: the same layer");
    frame(&mut cache, compositor, 400.0, false);
    let (size, _, _) = frame(&mut cache, compositor, 400.0, false);
    assert_eq!(size, (512, 512), "whole again once drawn large");
    frame(&mut cache, compositor, 48.0, true);
    let (size, extent, centre) = frame(&mut cache, compositor, 48.0, true);
    assert!(
        size.0 < 512 && size == (size.1, size.1) && extent == (512, 512),
        "small in 3D: {size:?}"
    );
    assert!(
        centre[3] == 255 && u16::from(centre[0]) + u16::from(centre[2]) > 200,
        "{centre:?}"
    );
    // A new entry starts at what its placement was planned to need.
    cache.begin_frame();
    let planned = cache
        .layer_drawn(compositor, &"planned", picture, 0.1)
        .expect("a layer");
    assert_eq!(
        (planned.width(), planned.height(), planned.extent()),
        (64, 64, (512, 512))
    );
    let mut whole: ResourceCache<&str> = ResourceCache::new();
    whole.begin_frame();
    let held = whole
        .layer_drawn(compositor, &"planned", picture, 0.1)
        .expect("a layer");
    assert_eq!((held.width(), held.height()), (512, 512), "not drawn small");
}

/// A 512² NV12 frame (BT.709, limited range) of one grey: `luma` everywhere.
fn grey_nv12(luma: u8) -> jstream_media::VideoFrame {
    let info = VideoFrameInfo {
        size: FrameSize::new(512, 512).expect("a size"),
        format: PixelFormat::Nv12,
        color: ColorInfo {
            space: jstream_media::ColorSpace::Bt709,
            range: jstream_media::ColorRange::Limited,
        },
        pts: MediaTime::new(0, Timebase::new(1, 1000).expect("a timebase")),
    };
    let planes = vec![
        jstream_media::Plane::new(vec![luma; 512 * 512], 512),
        jstream_media::Plane::new(vec![128; 512 * 256], 512),
    ];
    jstream_media::VideoFrame::new(info, planes).expect("a frame")
}

/// A capture's CPU frame only items draw is held at the size they drew it at the frame
/// before, as an upload of packed pixels is (#1139): whole at first, a quarter each way
/// once drawn at an eighth, and a new frame is converted straight into that small
/// texture, so a webcam shown small never fills a texture of its frame's size. It is
/// placed at its frame's size throughout and shows the frame's colour. A new entry
/// starts at the size its placement was planned to need, and a whole upload under the
/// key ([`ResourceCache::upload_frame`], for a frame a video chain reads) makes it whole
/// again.
#[test]
fn the_cache_holds_a_video_frame_at_the_size_it_is_drawn() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    cache.draw_uploads_small(true);
    let (white, black) = (grey_nv12(235), grey_nv12(16));
    let frame = |cache: &mut ResourceCache<&str>,
                 compositor: &mut Compositor,
                 (version, video): (u64, &jstream_media::VideoFrame),
                 side| {
        cache.begin_frame();
        let image = cache
            .upload_frame_drawn(compositor, &"camera", version, video, 0.0)
            .expect("uploads")
            .clone();
        let centre = draw_square(compositor, &image, side, false);
        drop(cache.end_frame(compositor));
        (
            (image.width(), image.height()),
            image.extent(),
            centre,
            image.texture().clone(),
        )
    };
    let (size, extent, centre, _) = frame(&mut cache, compositor, (1, &white), 64.0);
    assert_eq!((size, extent), ((512, 512), (512, 512)), "whole at first");
    assert_eq!(centre, [255, 255, 255, 255]);
    let (size, extent, centre, small) = frame(&mut cache, compositor, (2, &white), 64.0);
    assert_eq!(
        (size, extent),
        ((128, 128), (512, 512)),
        "a quarter once drawn at an eighth"
    );
    assert_eq!(centre, [255, 255, 255, 255]);
    // A new frame is converted into the small texture in place.
    let (size, _, centre, rewritten) = frame(&mut cache, compositor, (3, &black), 80.0);
    assert!(size == (128, 128) && rewritten == small);
    assert_eq!(centre, [0, 0, 0, 255]);
    let (size, _, _, _) = frame(&mut cache, compositor, (4, &white), 400.0);
    assert_eq!(size, (128, 128), "this frame still draws what it held");
    let (size, _, centre, _) = frame(&mut cache, compositor, (5, &white), 400.0);
    assert_eq!(size, (512, 512), "whole again once drawn large");
    assert_eq!(centre, [255, 255, 255, 255]);
    // A new entry starts at what its placement was planned to need.
    cache.begin_frame();
    let planned = cache
        .upload_frame_drawn(compositor, &"planned", 1, &white, 0.1)
        .expect("uploads");
    assert_eq!(
        (planned.width(), planned.height(), planned.extent()),
        (64, 64, (512, 512))
    );
    // Held small; a whole upload under the key is made again, not refilled.
    let whole = cache
        .upload_frame(compositor, &"planned", 2, &white)
        .expect("a new upload");
    assert_eq!((whole.width(), whole.height()), (512, 512));
    drop(cache.end_frame(compositor));
    // Without `draw_uploads_small` every frame is whole.
    let mut plain: ResourceCache<&str> = ResourceCache::new();
    plain.begin_frame();
    let image = plain
        .upload_frame_drawn(compositor, &"camera", 1, &white, 0.1)
        .expect("uploads");
    assert_eq!((image.width(), image.height()), (512, 512));
}

/// One still shown small on every tick and large in a mix drawn only every other tick
/// keeps its size when the caller plans for both: a tick the large mix doesn't draw must
/// not shrink what it shows next. Without the plan the size follows the last tick's
/// draws, so it changes. A key held small that then gets a whole upload of a frame the
/// held size is made again, not refilled.
#[test]
fn the_cache_holds_a_still_for_a_mix_drawn_every_other_tick() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let rgba = halves();
    let sizes = |compositor: &mut Compositor, planned: f32| {
        let mut cache: ResourceCache<&str> = ResourceCache::new();
        cache.draw_uploads_small(true);
        let mut sizes = Vec::new();
        for tick in 0..6 {
            cache.begin_frame();
            let image = cache
                .upload_drawn(compositor, &"still", 1, (512, 512), &rgba, planned)
                .expect("uploads")
                .clone();
            draw_square(compositor, &image, 64.0, false);
            if tick % 2 == 1 {
                draw_square(compositor, &image, 512.0, false);
            }
            sizes.push(image.width());
            drop(cache.end_frame(compositor));
        }
        (cache, sizes)
    };
    let (_, planned) = sizes(compositor, 1.0);
    assert_eq!(
        planned, [512; 6],
        "planned for the large mix: whole every tick"
    );
    let (mut cache, unplanned) = sizes(compositor, 0.0);
    assert!(unplanned.iter().any(|&w| w != 512), "{unplanned:?}");
    // Held small; a whole 128² frame under the key is a new upload, not a refill.
    cache.begin_frame();
    let small = vec![255u8; 128 * 128 * 4];
    let image = cache
        .upload(compositor, &"still", 2, 128, 128, &small)
        .expect("a new upload");
    assert_eq!((image.width(), image.height()), (128, 128));
}

/// Without [`ResourceCache::draw_uploads_small`], and for a frame too small to be
/// worth it, [`ResourceCache::upload_drawn`] uploads the whole frame, as
/// [`ResourceCache::upload`] does.
#[test]
fn the_cache_holds_uploads_whole_unless_asked() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let rgba = halves();
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    let mut tiny_cache: ResourceCache<&str> = ResourceCache::new();
    tiny_cache.draw_uploads_small(true);
    let tiny = vec![255u8; 128 * 128 * 4];
    for _ in 0..3 {
        cache.begin_frame();
        let image = cache
            .upload_drawn(compositor, &"still", 1, (512, 512), &rgba, 0.1)
            .expect("uploads")
            .clone();
        draw_square(compositor, &image, 32.0, false);
        assert_eq!((image.width(), image.height()), (512, 512));
        drop(cache.end_frame(compositor));
        tiny_cache.begin_frame();
        let image = tiny_cache
            .upload_drawn(compositor, &"tiny", 1, (128, 128), &tiny, 0.1)
            .expect("uploads")
            .clone();
        draw_square(compositor, &image, 8.0, false);
        assert_eq!((image.width(), image.height()), (128, 128));
        drop(tiny_cache.end_frame(compositor));
    }
}

/// An entry no frame uses is retired, and is handed back only once the GPU has
/// finished the last frame that used it.
#[test]
fn the_cache_frees_after_the_frame_fence() {
    let Some(opened) = open() else {
        return;
    };
    let compositor = &opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    let frame = cache.begin_frame();
    let _ = cache
        .upload(compositor, &"kept", 1, 1, 1, &[255, 0, 0, 255])
        .expect("upload");
    let _ = cache
        .upload(compositor, &"swapped", 1, 1, 1, &[255, 0, 0, 255])
        .expect("upload");
    // Replaced in the frame that used it: its fence is this frame's, not yet armed.
    let _ = cache
        .upload(compositor, &"swapped", 2, 2, 1, &[0; 8])
        .expect("resize");
    assert_eq!(cache.pending(), 1);
    assert!(cache.reclaim().is_none(), "frame {frame} has not ended");
    // `end_frame` polls without blocking, so a GPU that has already finished this
    // frame's (empty) work hands the replaced texture back here: count it too (#502).
    let first = cache.end_frame(compositor).map_or(0, |freed| freed.len());

    // The next frame uses only "kept": "swapped" retires after this frame's fence.
    cache.begin_frame();
    let _ = cache
        .upload(compositor, &"kept", 1, 1, 1, &[255, 0, 0, 255])
        .expect("reuse");
    let early = cache.end_frame(compositor).map_or(0, |freed| freed.len());
    compositor
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let late = cache.reclaim().map_or(0, |freed| freed.len());
    assert_eq!(first + early + late, 2, "both retired textures come back");
    assert_eq!((cache.live(), cache.pending()), (1, 0));
    assert_eq!(cache.drain().len(), 1);
}

/// A GPU frame in a new `Rgba8UnormSrgb` texture of one colour, with a hold that counts
/// its stages.
fn counted_frame(
    compositor: &Compositor,
    width: u32,
    height: u32,
    rgba: [u8; 4],
) -> (GpuFrame, Arc<AtomicUsize>) {
    let count = Arc::new(AtomicUsize::new(0));
    let info = VideoFrameInfo {
        size: FrameSize::new(width, height).unwrap(),
        format: PixelFormat::Rgba8,
        color: ColorInfo {
            range: jstream_media::ColorRange::Full,
            ..ColorInfo::default()
        },
        pts: MediaTime::zero(Timebase::NANOS),
    };
    let texture = srgb_texture(compositor, width, height, rgba);
    let frame = GpuFrame::new(texture, info, Arc::new(CountSync(Arc::clone(&count))));
    (frame, count)
}

/// One cached frame of `frame` under `"capture"`, drawn at the canvas origin: imports,
/// renders, ends the frame. Returns the pixel at (0, 0) and how many images the frame
/// handed back.
fn show(
    compositor: &mut Compositor,
    cache: &mut ResourceCache<&'static str>,
    frame: &GpuFrame,
) -> ([u8; 4], usize) {
    show_as(compositor, cache, "capture", frame)
}

/// [`show`] under `key`.
fn show_as(
    compositor: &mut Compositor,
    cache: &mut ResourceCache<&'static str>,
    key: &'static str,
    frame: &GpuFrame,
) -> ([u8; 4], usize) {
    cache.begin_frame();
    let image = cache.import(compositor, &key, frame).expect("import");
    let items = [item(image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let snapshot = draw(compositor, 2, 2, Color::BLACK, &items);
    let freed = cache.end_frame(compositor).map_or(0, |freed| freed.len());
    let pixel = snapshot.pixel(0, 0).expect("inside");
    ([pixel[0], pixel[1], pixel[2], pixel[3]], freed)
}

/// The cache's opaque import reads the frame's alpha as 1 and is reused frame to frame,
/// and an import of the same texture under the same key as straight alpha replaces it.
#[test]
fn the_cache_imports_a_capture_as_opaque() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&'static str> = ResourceCache::new();
    let (frame, _) = counted_frame(compositor, 2, 2, [255, 0, 0, 128]);
    let mut pixel = |cache: &mut ResourceCache<&'static str>, opaque: bool| {
        cache.begin_frame();
        let image = if opaque {
            cache.import_opaque(compositor, &"capture", &frame)
        } else {
            cache.import(compositor, &"capture", &frame)
        }
        .expect("import");
        let items = [item(image, Placement::IDENTITY, Crop::NONE, 1.0)];
        let snapshot = draw(compositor, 2, 2, Color::BLACK, &items);
        drop(cache.end_frame(compositor));
        let pixel = snapshot.pixel(0, 0).expect("inside");
        [pixel[0], pixel[1], pixel[2], pixel[3]]
    };
    assert_eq!(pixel(&mut cache, true), [255, 0, 0, 255]);
    assert_eq!(pixel(&mut cache, true), [255, 0, 0, 255], "reused");
    let half = (linear_to_srgb(128.0 / 255.0) * 255.0).round() as u8;
    let straight = pixel(&mut cache, false);
    assert!(
        straight[0].abs_diff(half) <= 2,
        "a straight import of the same texture: {straight:?}"
    );
}

/// A GPU frame is sampled through the cache with no copy. Each frame stages its own
/// hold, and the cache lets go of it when the frame ends, so the platform can reuse
/// the texture. A ring of textures is imported once per texture; a new size retires
/// the imports of the old one.
#[test]
fn the_cache_imports_gpu_frames_without_keeping_their_holds() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let mut cache: ResourceCache<&'static str> = ResourceCache::new();
    let (red, red_stages) = counted_frame(compositor, 2, 2, [255, 0, 0, 255]);
    let (green, green_stages) = counted_frame(compositor, 2, 2, [0, 255, 0, 255]);

    assert_eq!(show(compositor, &mut cache, &red), ([255, 0, 0, 255], 0));
    assert_eq!(red_stages.load(Ordering::SeqCst), 1);
    assert_eq!(
        Arc::strong_count(red.sync()),
        1,
        "nothing but the frame holds it once the frame has ended"
    );

    assert_eq!(show(compositor, &mut cache, &green), ([0, 255, 0, 255], 0));
    assert_eq!(green_stages.load(Ordering::SeqCst), 1);
    assert_eq!(Arc::strong_count(green.sync()), 1);
    assert_eq!((cache.live(), cache.kept_imports(&"capture")), (1, 1));

    // The ring comes round to the first texture again: its import is reused.
    assert_eq!(show(compositor, &mut cache, &red), ([255, 0, 0, 255], 0));
    assert_eq!(
        red_stages.load(Ordering::SeqCst),
        2,
        "each frame stages again"
    );
    assert_eq!(
        cache.get(&"capture").map(|image| image.texture().clone()),
        Some(red.texture().clone())
    );
    assert_eq!(
        (
            cache.live(),
            cache.kept_imports(&"capture"),
            cache.pending()
        ),
        (1, 1, 0)
    );

    // A frame of another size: both 2x2 imports are retired.
    let (blue, _) = counted_frame(compositor, 4, 4, [0, 0, 255, 255]);
    let (pixel, early) = show(compositor, &mut cache, &blue);
    assert_eq!(pixel, [0, 0, 255, 255]);
    assert_eq!(cache.kept_imports(&"capture"), 0);
    compositor
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    let late = cache.reclaim().map_or(0, |freed| freed.len());
    assert_eq!(early + late, 2, "both 2x2 imports come back");
    assert_eq!(Arc::strong_count(blue.sync()), 1);

    // An upload under the same key replaces the import, and the import retires.
    cache.begin_frame();
    let _ = cache
        .upload(compositor, &"capture", 1, 1, 1, &[255, 255, 255, 255])
        .expect("upload");
    drop(cache.end_frame(compositor));
    assert_eq!((cache.live(), cache.kept_imports(&"capture")), (1, 0));
    assert!(
        cache
            .get(&"capture")
            .is_some_and(|image| image.texture() != blue.texture()),
        "the upload replaced the import"
    );
}

/// An image of equal-width vertical bands, one colour each, `height` rows tall.
pub(crate) fn bands(
    compositor: &Compositor,
    band_width: u32,
    height: u32,
    colors: &[[u8; 4]],
) -> crate::Image {
    let width = band_width * colors.len() as u32;
    let row: Vec<[u8; 4]> = colors
        .iter()
        .flat_map(|c| std::iter::repeat_n(*c, band_width as usize))
        .collect();
    let pixels: Vec<u8> = std::iter::repeat_n(row, height as usize)
        .flatten()
        .flatten()
        .collect();
    compositor
        .upload_rgba8(width, height, &pixels)
        .expect("invariant: the image bytes match")
}

fn geometry(
    center: [f32; 2],
    size: [f32; 2],
    fit_mode: jstream_protocol::FitMode,
    rotation_deg: f32,
) -> Placement {
    Placement::Geometry(jstream_protocol::ItemGeometry {
        fit_mode,
        rotation_deg: jstream_protocol::Finite32::new(rotation_deg).expect("finite"),
        ..jstream_protocol::ItemGeometry::try_new(
            jstream_protocol::Vec2::new(center[0], center[1]).expect("finite"),
            jstream_protocol::Size::try_new(size[0], size[1]).expect("positive"),
        )
        .expect("positive")
    })
}

/// The snapshot sampled every `step` pixels, at the centre of each `step`×`step` cell,
/// one character per sample: `.` black, `R`, `G`, `B`, `W`, or `?` for anything more than
/// a few levels from all of them.
///
/// Every edge in the golden scenes falls on a cell boundary, and every band boundary in
/// their images is more than a texel from a sample, so the grid is the same on any
/// conformant adapter.
fn grid(snapshot: &Snapshot, step: u32) -> String {
    const PALETTE: [(char, [u8; 3]); 5] = [
        ('.', [0, 0, 0]),
        ('R', [255, 0, 0]),
        ('G', [0, 255, 0]),
        ('B', [0, 0, 255]),
        ('W', [255, 255, 255]),
    ];
    let mut out = String::new();
    for y in (step / 2..snapshot.height()).step_by(step as usize) {
        for x in (step / 2..snapshot.width()).step_by(step as usize) {
            let pixel = snapshot
                .pixel(x, y)
                .expect("invariant: inside the snapshot");
            let class = PALETTE
                .iter()
                .find(|(_, rgb)| (0..3).all(|c| pixel[c].abs_diff(rgb[c]) <= 4))
                .map_or('?', |(name, _)| *name);
            out.push(class);
        }
        out.push('\n');
    }
    out
}

/// Golden test of ADR-0022 geometry on a 64×36 canvas, sampled every 4 pixels:
/// - fit: an 8×4 red|green image letterboxed into a 16×16 box centred at (12, 12);
/// - fill: a 32×8 red|green|blue|white image in a 16×16 box centred at (36, 12), clipped
///   to the box, so only the middle green|blue half shows;
/// - stretch, rotated 90° clockwise about the centre (56, 16): the red|green image in a
///   16×8 box, so red is on top;
/// - legacy: an 8×8 blue square with its top-left at (4, 24), beside the boxes.
#[test]
fn golden_geometry_fit_fill_stretch_and_rotation() {
    use jstream_protocol::FitMode;

    let Some(mut opened) = open() else {
        return;
    };
    const R: [u8; 4] = [255, 0, 0, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const W: [u8; 4] = [255, 255, 255, 255];
    let halves = bands(&opened.compositor, 4, 4, &[R, G]);
    let quarters = bands(&opened.compositor, 8, 8, &[R, G, B, W]);
    let blue = solid(&opened.compositor, 8, 8, B);
    let items = [
        item(
            &halves,
            geometry([12.0, 12.0], [16.0, 16.0], FitMode::Fit, 0.0),
            Crop::NONE,
            1.0,
        ),
        item(
            &quarters,
            geometry([36.0, 12.0], [16.0, 16.0], FitMode::Fill, 0.0),
            Crop::NONE,
            1.0,
        ),
        item(
            &halves,
            geometry([56.0, 16.0], [16.0, 8.0], FitMode::Stretch, 90.0),
            Crop::NONE,
            1.0,
        ),
        item(
            &blue,
            Placement::Legacy(LegacyTransform {
                position: [4.0, 24.0],
                ..LegacyTransform::IDENTITY
            }),
            Crop::NONE,
            1.0,
        ),
    ];
    let snapshot = draw(&mut opened.compositor, 64, 36, Color::BLACK, &items);
    let expected = "\
................
.......GGBB.....
.RRGG..GGBB..RR.
.RRGG..GGBB..RR.
.......GGBB..GG.
.............GG.
.BB.............
.BB.............
................
";
    assert_eq!(grid(&snapshot, 4), expected);
}

/// Golden test of crop with a geometry: cropping the red band off a red|green|blue image
/// leaves green|blue stretched across the whole 32×16 box, whatever the source size.
#[test]
fn golden_geometry_crops_before_fitting() {
    use jstream_protocol::FitMode;

    let Some(mut opened) = open() else {
        return;
    };
    let image = bands(
        &opened.compositor,
        8,
        8,
        &[[255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]],
    );
    let crop = Crop {
        left: 8,
        ..Crop::NONE
    };
    let items = [item(
        &image,
        geometry([16.0, 8.0], [32.0, 16.0], FitMode::Stretch, 0.0),
        crop,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 32, 16, Color::BLACK, &items);
    assert_eq!(
        grid(&snapshot, 4),
        "GGGGBBBB\nGGGGBBBB\nGGGGBBBB\nGGGGBBBB\n"
    );
}

/// A geometry with an arbitrary rotation turns about its centre: the centre keeps the
/// image's colour, and a point just outside the unrotated box but inside the rotated
/// one is covered.
#[test]
fn a_rotated_geometry_turns_about_its_centre() {
    use jstream_protocol::FitMode;

    let Some(mut opened) = open() else {
        return;
    };
    let red = solid(&opened.compositor, 4, 4, [255, 0, 0, 255]);
    let items = [item(
        &red,
        geometry([32.0, 32.0], [40.0, 8.0], FitMode::Stretch, 90.0),
        Crop::NONE,
        1.0,
    )];
    let snapshot = draw(&mut opened.compositor, 64, 64, Color::BLACK, &items);
    near(&snapshot, 32, 32, [255, 0, 0, 255], 1);
    // Vertical after the turn: (32, 16) is inside, (16, 32) is not.
    near(&snapshot, 32, 16, [255, 0, 0, 255], 1);
    near(&snapshot, 16, 32, [0, 0, 0, 255], 0);
}

/// Sources an edit may place, thin ones included (a 1-texel-wide colour source is valid),
/// for the "accepted means drawable" tests (#629 round 2 B4).
pub(crate) const SOURCES: [(u32, u32); 5] =
    [(64, 36), (8192, 1), (1, 8192), (16384, 1), (1, 16384)];

/// `count` non-neutral 3D geometries from a fixed seed, every input (centre, size, depth
/// and perspective) spread over magnitudes from 0.1 to f32's limit, far past
/// `MAX_DRAWN_PX`, at every angle, flipped or not, plus each input at exactly
/// `MAX_DRAWN_PX`. Callers keep the ones `check_drawable` accepts.
pub(crate) fn extreme_geometries(count: usize) -> Vec<jstream_protocol::ItemGeometry> {
    use jstream_protocol::{Finite32, FitMode, ItemGeometry, MAX_DRAWN_PX, Size, Vec2};
    let mut state = 0x9e37_79b9_7f4a_7c15_u64;
    let mut next = move || {
        state ^= state << 13;
        state ^= state >> 7;
        state ^= state << 17;
        (state >> 11) as f64 / (1u64 << 53) as f64
    };
    let finite = |value: f32| Finite32::new(value).expect("finite");
    let mut out = Vec::with_capacity(count + 8);
    let bound = MAX_DRAWN_PX;
    for (tilt, turn) in [(60.0, 0.0), (-127.0, -14.5), (13.0, -15.8), (89.0, 89.0)] {
        for perspective in [0.28, bound] {
            out.push(ItemGeometry {
                center: Vec2::new(bound, -bound).expect("finite"),
                size: Size::try_new(bound, bound).expect("positive"),
                fit_mode: FitMode::Fit,
                rotation_deg: finite(206.9),
                tilt_deg: finite(tilt),
                turn_deg: finite(turn),
                depth_px: finite(-bound),
                perspective_px: Some(finite(perspective)),
                flip_h: true,
                flip_v: false,
                billboard: false,
                surface: None,
            });
        }
    }
    while out.len() < count {
        // Half the geometries reach f32's limit (10^-1 to 10^38), so the bound is what
        // refuses them; the other half stay near it (10^-1 to 10^16), so many pass.
        let top = if next() < 0.5 { 39.0 } else { 17.0 };
        let magnitude = |next: &mut dyn FnMut() -> f64| {
            10f64.powf(next() * top - 1.0).min(f64::from(f32::MAX)) as f32
        };
        let sign = |next: &mut dyn FnMut() -> f64| if next() < 0.5 { -1.0 } else { 1.0 };
        let cx = sign(&mut next) * magnitude(&mut next);
        let cy = sign(&mut next) * magnitude(&mut next);
        let w = magnitude(&mut next);
        let h = magnitude(&mut next);
        let depth = sign(&mut next) * magnitude(&mut next);
        let perspective = (next() < 0.8).then(|| magnitude(&mut next));
        let angle = |next: &mut dyn FnMut() -> f64| (next() * 360.0 - 180.0) as f32;
        let fit_mode = [FitMode::Fit, FitMode::Fill, FitMode::Stretch][(next() * 3.0) as usize % 3];
        let tilt = angle(&mut next);
        let turn = angle(&mut next);
        let rotation = angle(&mut next);
        let (flip_h, flip_v) = (next() < 0.5, next() < 0.5);
        let Ok(size) = Size::try_new(w, h) else {
            continue;
        };
        out.push(ItemGeometry {
            center: Vec2::new(cx, cy).expect("finite"),
            size,
            fit_mode,
            rotation_deg: finite(rotation),
            tilt_deg: finite(tilt),
            turn_deg: finite(turn),
            depth_px: finite(depth),
            perspective_px: perspective.map(finite),
            flip_h,
            flip_v,
            billboard: false,
            surface: None,
        });
    }
    out
}

/// A lost device (#349) is reported by `lost`, and drawing on it fails instead of
/// panicking, so the caller can open a new compositor. `destroy` stands in for a driver
/// reset: wgpu reports both through the same device-lost callback. It is called on the
/// device itself, not through `Compositor::destroy_device`, so that the callback is what
/// records the loss; no ring is copying, so nothing is read after the buffers are freed.
#[test]
fn a_lost_device_is_reported_and_fails_without_a_panic() {
    let Some(mut opened) = open() else {
        return;
    };
    let red = Color::rgb(1.0, 0.0, 0.0);
    let image = solid(&opened.compositor, 2, 2, [0, 0, 255, 255]);
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    draw(&mut opened.compositor, 4, 3, red, &items);
    assert_eq!(opened.compositor.lost(), None);

    opened.compositor.device().destroy();
    assert_eq!(opened.compositor.lost().as_deref(), Some("destroyed"));
    let scene = Scene {
        canvas: FrameSize::new(4, 3).expect("invariant: the test canvas is non-zero"),
        background: red,
        items: &items,
    };
    assert!(
        opened.compositor.render(&scene, true).is_err(),
        "a lost device draws nothing"
    );
    // Uploads and layers raise the invalid-resource errors a loss leaves; none panics.
    let _ = opened.compositor.upload_rgba8(1, 1, &[0, 0, 0, 255]);
    let _ = opened.compositor.render_image(&scene);
}

/// An uncaptured wgpu error fails the next frame instead of panicking, and a frame after
/// it draws again: wgpu's default handler would have panicked on the thread.
#[test]
fn an_uncaptured_error_fails_the_next_frame() {
    let Some(mut opened) = open() else {
        return;
    };
    let device = opened.compositor.device().clone();
    let made = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("zero-sized"),
            size: wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    }));
    assert!(made.is_ok(), "the error is kept, not panicked on");
    let scene = Scene {
        canvas: FrameSize::new(4, 3).expect("invariant: the test canvas is non-zero"),
        background: Color::BLACK,
        items: &[],
    };
    let failed = opened.compositor.render(&scene, true).map(|_| ());
    assert!(
        matches!(failed, Err(RenderError::Uncaptured { .. })),
        "a zero-sized texture is a validation error: {failed:?}"
    );
    assert_eq!(opened.compositor.lost(), None);
    draw(&mut opened.compositor, 4, 3, Color::BLACK, &[]);
}

/// An image of four equal quadrants: `colors` is top-left, top-right, bottom-left,
/// bottom-right.
fn quadrants(compositor: &Compositor, side: u32, colors: [[u8; 4]; 4]) -> crate::Image {
    let half = side / 2;
    let pixels: Vec<u8> = (0..side)
        .flat_map(|y| (0..side).map(move |x| (x, y)))
        .flat_map(|(x, y)| colors[usize::from(y >= half) * 2 + usize::from(x >= half)])
        .collect();
    compositor
        .upload_rgba8(side, side, &pixels)
        .expect("invariant: the image bytes match")
}

/// [`geometry`] with `flip_h` and `flip_v` set.
fn flipped(
    center: [f32; 2],
    size: [f32; 2],
    fit_mode: jstream_protocol::FitMode,
    rotation_deg: f32,
    flip_h: bool,
    flip_v: bool,
) -> Placement {
    let Placement::Geometry(base) = geometry(center, size, fit_mode, rotation_deg) else {
        unreachable!("geometry is a geometry");
    };
    Placement::Geometry(jstream_protocol::ItemGeometry {
        flip_h,
        flip_v,
        ..base
    })
}

/// Golden test of a geometry's flips on a 64×32 canvas, sampled every 4 pixels. An 8×8
/// image with red, green, blue and white quadrants (top-left, top-right, bottom-left,
/// bottom-right) is stretched into 16×16 boxes:
/// - top row, left to right: unflipped, `flip_h`, `flip_v`, both;
/// - bottom left, at (8, 24): `flip_h` and turned 90° clockwise, so the mirror happens
///   in the box's own frame before the turn (green|red over white|blue, turned, is
///   white|green over blue|red);
/// - beside it, at (24, 24): the red|green|blue|white bands filling the box and flipped,
///   so the middle green|blue half shows mirrored as blue|green.
#[test]
fn golden_geometry_flips_mirror_the_content_in_the_box() {
    use jstream_protocol::FitMode;

    let Some(mut opened) = open() else {
        return;
    };
    const R: [u8; 4] = [255, 0, 0, 255];
    const G: [u8; 4] = [0, 255, 0, 255];
    const B: [u8; 4] = [0, 0, 255, 255];
    const W: [u8; 4] = [255, 255, 255, 255];
    let image = quadrants(&opened.compositor, 8, [R, G, B, W]);
    let quarters = bands(&opened.compositor, 8, 8, &[R, G, B, W]);
    let boxed = |x: f32, flip_h: bool, flip_v: bool| {
        item(
            &image,
            flipped(
                [x, 8.0],
                [16.0, 16.0],
                FitMode::Stretch,
                0.0,
                flip_h,
                flip_v,
            ),
            Crop::NONE,
            1.0,
        )
    };
    let items = [
        boxed(8.0, false, false),
        boxed(24.0, true, false),
        boxed(40.0, false, true),
        boxed(56.0, true, true),
        item(
            &image,
            flipped(
                [8.0, 24.0],
                [16.0, 16.0],
                FitMode::Stretch,
                90.0,
                true,
                false,
            ),
            Crop::NONE,
            1.0,
        ),
        item(
            &quarters,
            flipped([24.0, 24.0], [16.0, 16.0], FitMode::Fill, 0.0, true, false),
            Crop::NONE,
            1.0,
        ),
    ];
    let snapshot = draw(&mut opened.compositor, 64, 32, Color::BLACK, &items);
    let expected = "\
RRGGGGRRBBWWWWBB
RRGGGGRRBBWWWWBB
BBWWWWBBRRGGGGRR
BBWWWWBBRRGGGGRR
WWGGBBGG........
WWGGBBGG........
BBRRBBGG........
BBRRBBGG........
";
    assert_eq!(grid(&snapshot, 4), expected);
}

/// A flipped geometry draws the same pixels as the legacy negative scale it converts
/// from ([`jstream_protocol::ItemGeometry::from_legacy`]).
#[test]
fn a_flipped_geometry_matches_its_legacy_negative_scale() {
    let Some(mut opened) = open() else {
        return;
    };
    let image = quadrants(
        &opened.compositor,
        8,
        [
            [255, 0, 0, 255],
            [0, 255, 0, 255],
            [0, 0, 255, 255],
            [255, 255, 255, 255],
        ],
    );
    // Top-left at (24, 4), reflected left to right: it covers x 8..24 and y 4..28.
    let transform = LegacyTransform {
        position: [24.0, 4.0],
        scale: [-2.0, 3.0],
        rotation_deg: 0.0,
    };
    let legacy = jstream_protocol::ItemGeometry::from_legacy(
        jstream_protocol::ItemTransform {
            position: jstream_protocol::Vec2::new(24.0, 4.0).expect("finite"),
            scale: jstream_protocol::Vec2::new(-2.0, 3.0).expect("finite"),
            rotation_deg: jstream_protocol::Finite32::ZERO,
        },
        jstream_protocol::Crop::NONE,
        8,
        8,
    )
    .expect("finite")
    .expect("drawn");
    assert!(legacy.geometry.flip_h && !legacy.geometry.flip_v);
    let old = draw(
        &mut opened.compositor,
        32,
        32,
        Color::BLACK,
        &[item(&image, Placement::Legacy(transform), Crop::NONE, 1.0)],
    );
    let new = draw(
        &mut opened.compositor,
        32,
        32,
        Color::BLACK,
        &[item(
            &image,
            Placement::Geometry(legacy.geometry),
            Crop::NONE,
            1.0,
        )],
    );
    let expected = "\
........
..GGRR..
..GGRR..
..GGRR..
..WWBB..
..WWBB..
..WWBB..
........
";
    assert_eq!(grid(&old, 4), expected);
    assert_eq!(grid(&new, 4), expected);
}

/// Two compositors on one context, as the program stage and the preview share it: one
/// keeps its own errors (#1268). An error its call raises comes back to that call and
/// never fails the other's next frame, and an error raised outside it (here, on the
/// device directly) is left for the other's `render`, not taken by its own.
#[test]
fn a_compositor_keeping_its_own_errors_neither_takes_nor_leaks_them() {
    let Some(opened) = open() else {
        return;
    };
    let context = GpuContext::new(
        opened.compositor.adapter().clone(),
        opened.compositor.device().clone(),
        opened.compositor.queue().clone(),
        AdapterId {
            luid: None,
            vendor: 0,
        },
        None,
    );
    let mut stage = Compositor::on_context(&context);
    let mut preview = Compositor::on_context(&context).keeping_own_errors();
    let scene = |items| Scene {
        canvas: FrameSize::new(4, 3).expect("invariant: the test canvas is non-zero"),
        background: Color::BLACK,
        items,
    };

    // The preview's own error: an image whose texture is gone, placed in its frame.
    let image = preview.upload_rgba8(2, 2, &[255; 16]).expect("an upload");
    image.texture().destroy();
    let items = [item(&image, Placement::IDENTITY, Crop::NONE, 1.0)];
    let failed = preview.render(&scene(&items), true).map(|_| ());
    assert!(
        matches!(failed, Err(RenderError::Uncaptured { .. })),
        "the preview's frame fails with its own error: {failed:?}"
    );
    assert!(
        stage.render(&scene(&[]), true).is_ok(),
        "the stage's next frame doesn't take the preview's error"
    );

    // An error from outside either compositor's calls stays for the stage.
    let _ = opened
        .compositor
        .device()
        .create_texture(&wgpu::TextureDescriptor {
            label: Some("zero-sized"),
            size: wgpu::Extent3d {
                width: 0,
                height: 0,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
    draw(&mut preview, 4, 3, Color::BLACK, &[]);
    let failed = stage.render(&scene(&[]), true).map(|_| ());
    assert!(
        matches!(failed, Err(RenderError::Uncaptured { .. })),
        "the stage takes the device's error: {failed:?}"
    );
    draw(&mut stage, 4, 3, Color::BLACK, &[]);
}

/// Renders that alternate between sizes, as an output's picture and a preview's do
/// every tick, each reuse the targets of their size; a size no render uses any more
/// is let go.
#[test]
fn renders_at_alternating_sizes_keep_their_targets() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let red = solid(compositor, 2, 2, [255, 0, 0, 255]);
    let items = [item(&red, Placement::IDENTITY, Crop::NONE, 1.0)];
    for _ in 0..4 {
        for (width, height) in [(16, 8), (8, 4), (6, 6)] {
            let snapshot = draw(compositor, width, height, Color::BLACK, &items);
            assert_eq!((snapshot.width(), snapshot.height()), (width, height));
            near(&snapshot, 1, 1, [255, 0, 0, 255], 0);
            near(&snapshot, 5, 3, [0, 0, 0, 255], 0);
        }
    }
    // One set for each size, made once, and the two not rendered into last kept aside.
    assert_eq!(compositor.targets_kept(), (3, 2));
    // One more size than are kept aside still rotates without making any.
    for _ in 0..3 {
        for (width, height) in [(16, 8), (8, 4), (6, 6), (4, 4)] {
            draw(compositor, width, height, Color::BLACK, &items);
        }
    }
    assert_eq!(compositor.targets_kept(), (4, 3));
    // More sizes than that: the oldest goes.
    for size in 20..25 {
        draw(compositor, size, size, Color::BLACK, &items);
    }
    assert_eq!(
        compositor.targets_kept(),
        (9, crate::compositor::SPARE_TARGETS)
    );
    // A size not rendered at for a while is let go.
    for _ in 0..=crate::compositor::SPARE_RENDERS {
        draw(compositor, 16, 8, Color::BLACK, &items);
    }
    assert_eq!(compositor.targets_kept().1, 0);
}

/// The cache counts the bytes its textures take, live and retired, for the GPU memory
/// log, and counts none once a frame that drew nothing has let them go.
#[test]
fn the_cache_counts_the_bytes_its_textures_take() {
    let Some(opened) = open() else {
        return;
    };
    let compositor = &opened.compositor;
    let mut cache: ResourceCache<&str> = ResourceCache::new();
    assert_eq!(cache.bytes(), 0);
    cache.begin_frame();
    cache.layer(compositor, &"layer", 4, 2).expect("layer");
    cache
        .depth_layer(compositor, &"depth", 4, 2)
        .expect("depth layer");
    drop(cache.end_frame(compositor));
    // An Rgba16Float layer and an R16Float depth layer, 8 texels each.
    assert_eq!(cache.bytes(), 8 * 8 + 8 * 2);
    let (mut textures, mut attached) = ([0; 3], [0; 3]);
    cache.bytes_by(
        |key| usize::from(*key == "depth"),
        2,
        &mut textures,
        &mut attached,
    );
    assert_eq!(textures, [8 * 8, 8 * 2, 0], "by kind, none retired yet");
    assert_eq!(attached, [0; 3], "nothing made for them");
    cache.begin_frame();
    drop(cache.end_frame(compositor));
    assert_eq!(
        cache.bytes(),
        8 * 8 + 8 * 2,
        "retired, until the GPU is done"
    );
    compositor
        .device()
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("polled");
    drop(cache.reclaim());
    assert_eq!(cache.bytes(), 0);
}

/// A backdrop grown for a large canvas shrinks back once no draw has needed its size for
/// `IDLE_TICKS` ticks, and is let go once no draw reads one at all (#1888). Before, it
/// only grew, so one large draw that read it held its texels for good.
#[test]
fn a_backdrop_grown_for_a_large_draw_shrinks_once_idle() {
    let Some(mut opened) = open() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let red = solid(compositor, 2, 2, [255, 0, 0, 255]);
    let mut darken = item(&red, Placement::IDENTITY, Crop::NONE, 1.0);
    darken.blend = crate::BlendMode::Darken;
    let reads = [darken];
    let plain = [item(&red, Placement::IDENTITY, Crop::NONE, 1.0)];
    let idle = crate::compositor::IDLE_TICKS;

    draw(compositor, 64, 32, Color::WHITE, &reads);
    compositor.end_tick();
    assert_eq!(compositor.backdrop_size(), Some((64, 32)));
    // A smaller canvas reads it every tick: it stays while the large draw is recent,
    // then shrinks to what those draws need.
    for _ in 0..2 * idle {
        let snapshot = draw(compositor, 16, 8, Color::WHITE, &reads);
        near(&snapshot, 1, 1, [255, 0, 0, 255], 0);
        compositor.end_tick();
    }
    assert_eq!(compositor.backdrop_size(), Some((16, 8)));
    // Darken over white still shows the red after the backdrop was made again.
    let snapshot = draw(compositor, 16, 8, Color::WHITE, &reads);
    near(&snapshot, 1, 1, [255, 0, 0, 255], 0);
    near(&snapshot, 5, 3, [255, 255, 255, 255], 0);
    // Nothing reads it: it goes.
    for _ in 0..2 * idle {
        draw(compositor, 16, 8, Color::WHITE, &plain);
        compositor.end_tick();
    }
    assert_eq!(compositor.backdrop_size(), None);
}

/// The device takes the engine's allocator hint (`jstream_platform::memory_hints`,
/// ADR-0272, ADR-0277): textures share blocks of at most 16 MiB, and one larger than
/// that gets memory of its own, given back when it is dropped, so it never leaves a
/// block behind that smaller live textures pin. wgpu's `MemoryUsage` shares blocks of
/// up to 64 MiB, and its default of 256 MiB.
#[test]
fn the_device_suballocates_from_bounded_blocks() {
    const MIB: u64 = 1 << 20;
    let Some(opened) = open() else {
        return;
    };
    let device = opened.compositor.device();
    let Some(before) = device.generate_allocator_report() else {
        // A backend without a suballocator (Metal, GL) has nothing to check.
        return;
    };
    // The hint holds a GPU's own memory to blocks of 16 MiB, and memory the CPU can see
    // (all of lavapipe's) to 8 MiB. `MemoryUsage` would let them grow to 64 and 32 MiB,
    // and wgpu's default to 256 and 64 MiB, so this bound tells them apart everywhere.
    let limit = 16 * MIB;
    let make = |side: u32| {
        device.create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-render-test-block"),
            size: wgpu::Extent3d {
                width: side,
                height: side,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        })
    };
    // A hundred of 1 MiB, so the blocks grow to their largest, and one of 128 MiB.
    let small: Vec<_> = (0..100).map(|_| make(512)).collect();
    let large = make(8192);
    let report = device.generate_allocator_report().expect("a report");
    let largest_shared = report
        .blocks
        .iter()
        .filter(|block| block.allocations.len() > 1)
        .map(|block| block.size)
        .max()
        .unwrap_or(0);
    assert!(
        largest_shared <= limit,
        "a shared block of {largest_shared} bytes"
    );
    let own = report
        .blocks
        .iter()
        .filter(|block| {
            report.allocations[block.allocations.clone()]
                .iter()
                .any(|a| a.size >= 128 * MIB)
        })
        .map(|block| block.allocations.len())
        .collect::<Vec<_>>();
    assert_eq!(own, [1], "the large texture has a block of its own");
    drop(large);
    drop(small);
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("polled");
    let after = device.generate_allocator_report().expect("a report");
    assert!(
        after.total_reserved_bytes <= before.total_reserved_bytes + 64 * MIB,
        "reserve {} after, {} before",
        after.total_reserved_bytes,
        before.total_reserved_bytes
    );
}

#[test]
fn allocations_sum_by_label_largest_first_with_the_rest_as_other() {
    let a = |name: &str, mib: u64| wgpu::wgt::AllocationReport {
        name: name.to_owned(),
        offset: 0,
        size: mib << 20,
    };
    let allocations = [
        a("frame", 8),
        a("model texture", 40),
        a("frame", 8),
        a("readback", 2),
        a("uniforms", 1),
    ];
    assert_eq!(
        crate::compositor::by_label(&allocations, 2),
        "model texture=40×1, frame=16×2, other=3"
    );
    assert_eq!(crate::compositor::by_label(&[], 2), "");
}
