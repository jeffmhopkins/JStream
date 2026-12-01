//! The shader library (ADR-0302): every built-in shader of `jstream-ui`'s library,
//! written as the shader editor writes it (`crates/jstream-ui/shaders/packs.snap`, which
//! that crate's test keeps current), loads here and draws on the test adapter.
//!
//! With `JSTREAM_LIBRARY_PREVIEWS` set, the draw test also writes each entry's preview,
//! `crates/jstream-ui/shaders/shader-previews/<id>.png`. With `JSTREAM_LIBRARY_SHOTS=<dir>` it
//! writes two larger frames of each, `<dir>/<id>-1.png` and `-2.png`, for a person to
//! look through.
//!
//! Every entry is drawn with a song playing at 120 BPM; one that hears audio gets
//! made-up music, and one that reads the DAW data image (ADR-0304) a made-up arpeggio.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use jstream_protocol::Settings;
use jstream_render::{Compositor, FilterClock, Image, ProgramAudio, ProgramDaw};
use serde_json::json;

use crate::tests::{Temp, compositor, read, settings};
use crate::{AUDIO_BANDS, Pack};

/// The shader library's folder in `jstream-ui`.
fn shaders() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../jstream-ui/shaders")
}

/// One library entry: its `<folder>/<id>`, and the manifest the editor writes for it.
struct Entry {
    path: String,
    manifest: String,
}

impl Entry {
    fn id(&self) -> &str {
        self.path.rsplit('/').next().unwrap_or(&self.path)
    }

    fn source(&self) -> bool {
        self.manifest.lines().any(|l| l.trim() == "[[source]]")
    }

    fn audio(&self) -> bool {
        self.manifest.lines().any(|l| l.trim() == "audio = true")
    }

    fn daw(&self) -> bool {
        self.manifest.lines().any(|l| l.trim() == "daw = true")
    }

    fn feedback(&self) -> bool {
        self.manifest
            .lines()
            .any(|l| l.starts_with("inputs = [\"previous\""))
    }

    fn scene(&self) -> bool {
        self.manifest
            .lines()
            .any(|l| l.trim() == "type = \"scene\"")
    }
}

fn entries() -> Vec<Entry> {
    let snap = std::fs::read_to_string(shaders().join("packs.snap")).expect("packs.snap");
    let mut out: Vec<Entry> = Vec::new();
    for line in snap.lines() {
        if let Some(path) = line.strip_prefix("=== ") {
            out.push(Entry {
                path: path.to_owned(),
                manifest: String::new(),
            });
        } else if let Some(e) = out.last_mut() {
            e.manifest.push_str(line);
            e.manifest.push('\n');
        }
    }
    assert!(out.len() > 40, "the library has its entries");
    out
}

fn load(entry: &Entry, temp: &Temp) -> Pack {
    let dir = temp.0.join(entry.id());
    std::fs::create_dir_all(&dir).expect("pack dir");
    std::fs::write(dir.join("effect.toml"), &entry.manifest).expect("manifest");
    let wgsl = std::fs::read_to_string(
        shaders()
            .join("library")
            .join(format!("{}.wgsl", entry.path)),
    )
    .unwrap_or_else(|e| panic!("{}: {e}", entry.path));
    std::fs::write(dir.join("shader.wgsl"), wgsl).expect("shader");
    Pack::load(&dir, jstream_render::FILTER_PRELUDE)
        .unwrap_or_else(|e| panic!("{} fails to load: {e}", entry.path))
}

#[test]
fn every_library_shader_loads() {
    let temp = Temp::new("library-load");
    for entry in entries() {
        let pack = load(&entry, &temp);
        if entry.source() {
            assert_eq!(pack.sources().len(), 1, "{}", entry.path);
        } else {
            assert_eq!(pack.effects().len(), 1, "{}", entry.path);
        }
    }
}

/// A made-up photograph for filters and scenes: a sky over hills, a sun, a figure on a
/// green screen and bars of colour, as straight sRGB RGBA8.
fn picture(w: u32, h: u32) -> Vec<u8> {
    let mut out = Vec::with_capacity((w * h * 4) as usize);
    for y in 0..h {
        for x in 0..w {
            let u = x as f32 / w as f32;
            let v = y as f32 / h as f32;
            let hill = 0.62 + 0.06 * (u * 9.0).sin() + 0.03 * (u * 23.0).cos();
            let mut c = if v < hill {
                [0.35 + 0.4 * v, 0.55 + 0.3 * v, 0.95 - 0.2 * v]
            } else {
                let shade = 0.6 + 0.4 * ((u * 40.0 + v * 30.0).sin() * 0.5 + 0.5);
                [0.25 * shade, 0.5 * shade, 0.18 * shade]
            };
            // The sun.
            let (dx, dy) = ((u - 0.78) * 1.78, v - 0.22);
            if dx * dx + dy * dy < 0.008 {
                c = [1.0, 0.9, 0.55];
            }
            // A green screen with a figure on it.
            if (0.08..0.42).contains(&u) && (0.2..0.85).contains(&v) {
                c = [0.05, 0.72, 0.25];
                let (fx, fy) = ((u - 0.25) * 1.78, v - 0.42);
                let head = fx * fx + fy * fy < 0.006;
                let body = fx.abs() < 0.09 + (v - 0.5) * 0.25 && v > 0.5;
                if head {
                    c = [0.93, 0.72, 0.58];
                } else if body {
                    c = [0.8, 0.15, 0.2];
                }
            }
            // Bars along the bottom.
            if v > 0.9 {
                let bars = [
                    [0.9, 0.9, 0.9],
                    [0.9, 0.9, 0.1],
                    [0.1, 0.9, 0.9],
                    [0.1, 0.9, 0.1],
                    [0.9, 0.1, 0.9],
                    [0.9, 0.1, 0.1],
                    [0.1, 0.1, 0.9],
                ];
                c = bars[((u * 7.0) as usize).min(6)];
            }
            out.extend(c.map(|c| (c.clamp(0.0, 1.0) * 255.0) as u8));
            out.push(255);
        }
    }
    out
}

/// Music-like audio at `t` seconds: a falling spectrum with a kick every half second.
fn audio(t: f64) -> ProgramAudio {
    let beat = (1.0 - (t * 2.0).fract() as f32 * 3.0).max(0.0);
    let mut bands = [0.0; AUDIO_BANDS];
    let mut wave = [0.0; AUDIO_BANDS];
    for (i, b) in bands.iter_mut().enumerate() {
        let f = i as f32 / AUDIO_BANDS as f32;
        let wobble = 0.5 + 0.5 * ((t as f32) * 3.0 + f * 17.0).sin();
        *b = ((1.0 - f).powf(1.5) * (0.4 + 0.4 * wobble) + if i < 6 { beat * 0.5 } else { 0.0 })
            .min(1.0);
    }
    for (i, s) in wave.iter_mut().enumerate() {
        let x = i as f32 / AUDIO_BANDS as f32 * std::f32::consts::TAU;
        *s = 0.6 * (x * 2.0 + t as f32 * 5.0).sin() + 0.25 * (x * 7.0).sin() * beat;
    }
    ProgramAudio {
        level: 0.3 + 0.3 * beat,
        peak: 0.6 + 0.3 * beat,
        onset: beat,
        bands,
        wave,
    }
}

/// The song at `t` seconds: 120 BPM in 4/4, playing from 0.
fn song(t: f64) -> FilterClock {
    FilterClock {
        seconds: t,
        beat: t * 2.0,
        bpm: 120.0,
        bar: 4.0,
        playing: true,
    }
}

/// A DAW at `t` seconds: Mods sweeping at different rates, a C minor arpeggio of
/// sixteenth notes up and down two octaves, a held bass note, and a mod wheel.
fn daw(t: f64) -> ProgramDaw {
    let mut daw = ProgramDaw::default();
    for (i, m) in daw.mods.iter_mut().enumerate() {
        *m = 0.5 + 0.5 * ((t as f32) * (0.7 + i as f32 * 0.13) + i as f32).sin();
    }
    let arp = [
        48usize, 51, 55, 60, 63, 67, 72, 75, 79, 75, 72, 67, 63, 60, 55, 51,
    ];
    let step = (t * 8.0) as usize;
    // The last few steps' notes, struck and fading as a note's hit halves every 100 ms.
    for back in 0..6 {
        let Some(n) = step.checked_sub(back) else {
            break;
        };
        let since = t - n as f64 / 8.0;
        let note = arp[n % arp.len()];
        let hit = 0.9 * 0.5f32.powf((since * 10.0) as f32);
        daw.hit[note] = daw.hit[note].max(hit);
        if back == 0 {
            daw.held[note] = 0.9;
        }
    }
    daw.held[36] = 0.8;
    daw.hit[36] = 0.8 * 0.5f32.powf(((t % 2.0) * 10.0) as f32);
    daw.controllers[1] = 0.5 + 0.5 * (t as f32 * 0.5).sin();
    daw.bend = (t as f32 * 1.3).sin() * 0.3;
    daw.pressure = 0.4;
    daw
}

/// Draws `entry` at `w` by `h` until `seconds`, and returns its last frame as sRGB RGBA8.
/// A shader that reads its last frame is drawn every frame from 0; any other only at 0
/// and at `seconds`. Every one hears a song at 120 BPM, and one that reads the DAW data
/// image a made-up arpeggio and moving Mods.
fn draw(
    compositor: &mut Compositor,
    entry: &Entry,
    pack: &Pack,
    w: u32,
    h: u32,
    seconds: f64,
) -> Vec<u8> {
    let photo = Arc::new(
        compositor
            .upload_rgba8(w, h, &picture(w, h))
            .expect("upload"),
    );
    let (mut filter, input): (_, Arc<Image>) = if entry.source() {
        let source = &pack.sources()[0];
        let filter = source.video_filter(&settings(&[("width", json!(w)), ("height", json!(h))]));
        let stand_in = compositor.upload_rgba8(1, 1, &[0; 4]).expect("upload");
        (filter, Arc::new(stand_in))
    } else {
        (
            pack.effects()[0].video_filter(&Settings::default()),
            photo.clone(),
        )
    };
    if entry.scene() {
        filter.set_input(0, Some(photo));
    }
    let fps = 30.0;
    let frames = if entry.feedback() {
        (seconds * fps) as u32
    } else {
        1
    };
    let mut last = None;
    for n in 0..=frames {
        let t = if n == frames {
            seconds
        } else {
            f64::from(n) / fps
        };
        if entry.audio() {
            filter.set_audio(audio(t));
        }
        if entry.daw() {
            filter.set_daw(&daw(t));
        }
        let clock = song(t);
        let out = compositor
            .apply_filter(&mut filter, &input, clock)
            .unwrap_or_else(|e| panic!("{} fails to draw: {e}", entry.path));
        last = Some(out);
    }
    let out = last.expect("a frame");
    assert_eq!((out.width(), out.height()), (w, h), "{}", entry.path);
    read(compositor, &out)
}

fn write_png(path: &Path, w: u32, h: u32, rgba: &[u8]) {
    let file = std::fs::File::create(path).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.set_compression(png::Compression::High);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(rgba).expect("png data");
}

/// Every pixel of `rgba` the same: a shader that drew nothing at all.
fn flat(rgba: &[u8]) -> bool {
    rgba.chunks(4).all(|p| p == &rgba[..4])
}

#[test]
fn every_library_shader_draws_on_the_test_adapter() {
    let Some(mut opened) = compositor() else {
        return;
    };
    let compositor = &mut opened.compositor;
    let temp = Temp::new("library-draw");
    let previews = std::env::var_os("JSTREAM_LIBRARY_PREVIEWS").is_some();
    let shots = std::env::var_os("JSTREAM_LIBRARY_SHOTS").map(PathBuf::from);
    let mut drew_nothing = Vec::new();
    for entry in entries() {
        let pack = load(&entry, &temp);
        let small = draw(compositor, &entry, &pack, 64, 36, 2.0);
        if flat(&small) {
            drew_nothing.push(entry.path.clone());
        }
        if previews {
            let (w, h) = (192, 108);
            let at = if entry.feedback() { 6.0 } else { 3.0 };
            let rgba = draw(compositor, &entry, &pack, w, h, at);
            let path = shaders()
                .join("shader-previews")
                .join(format!("{}.png", entry.id()));
            write_png(&path, w, h, &rgba);
        }
        if let Some(dir) = &shots {
            let (w, h) = (640, 360);
            for (n, at) in [(1, 2.0), (2, 7.5)] {
                let rgba = draw(compositor, &entry, &pack, w, h, at);
                let path = dir.join(format!("{}-{n}.png", entry.id()));
                write_png(&path, w, h, &rgba);
            }
        }
    }
    assert!(
        drew_nothing.is_empty(),
        "these drew one flat colour: {drew_nothing:?}"
    );
}
