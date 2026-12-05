//! The render thread's GPU capture path and its fallbacks (ARCH › GPU pipeline, step 6),
//! on a software device: which path `open_capture` takes for each kind of platform, an
//! output whose capture frames are textures composited with no CPU copy, a browser
//! source whose page paints on the stage's device, an output that leaves the GPU path
//! mid-run when compositing keeps failing on it (#451), one whose fallback hangs (#577),
//! and an encoder that takes GPU frames getting the program converted into NV12 encode
//! targets, native ones and two-plane ones.
//!
//! A software adapter stands in for the platform's media adapter, and a fake capture
//! backend delivers `GpuFrame`s on it. A machine with no adapter skips; CI, which
//! installs one, fails instead.

use std::io::Write;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

use jstream_control::Control;
use jstream_media::{
    ChannelLayout, ColorInfo, ColorRange, FrameSize, MediaTime, PixelFormat, Timebase,
    VideoFrameInfo,
};
use jstream_platform::fake::{
    FakeAudioIo, FakeCapture, FakeClock, FakeCodecs, FakeGpuInterop, FakeVideoDevices,
};
use jstream_platform::wgpu;
use jstream_platform::{
    AdapterId, AudioEncoder, AudioEncoderConfig, Backends, Capture, CaptureDecoder, CaptureStats,
    CaptureStream, CaptureTarget, CaptureTargetInfo, CodecInfo, Codecs, DeviceId, FrameSync,
    GpuContext, GpuFrame, GpuInterop, MediaClock, PlatformError, VideoDecoder, VideoDecoderConfig,
    VideoDeviceFormat, VideoDeviceInfo, VideoDevices, VideoEncoder, VideoEncoderConfig,
    VideoSurface,
};
use jstream_protocol::{Batch, Edit, Event, OutputId, OutputState, Settings, SourceId, SourceKind};
use jstream_render::{Compositor, OpenOptions};
use serde_json::json;

use super::{
    GPU_OPEN_TIMEOUT, add, batch, block_on, connected, create, drain, one_gpu_test_at_a_time,
    output_call, output_state, switch_call,
};
use crate::audio_sources::Wanted;
use crate::runtime::{
    DrawError, DrawFn, DrawHook, EncodeFlights, FRAMES_IN_FLIGHT, MixFrame, OpenDraw, RenderHub,
    cpu_draw, gpu_draw, gpu_draw_flying, gpu_draw_with, open_capture, parts_from, start_capture,
};
use crate::snapshot::CaptureImage;
use crate::{Engine, InProcessControl, RecordingPublish};

/// The colour every GPU capture frame composites to.
const RED: [u8; 4] = [255, 0, 0, 255];
/// What every GPU capture frame holds: [`RED`] with alpha below 1, as some drivers and
/// HDR modes deliver. A capture is opaque, so it still composites to [`RED`] (#451).
const CAPTURED: [u8; 4] = [255, 0, 0, 128];

/// GPU interop on a software device, standing in for the platform's.
struct SoftwareGpu;

impl GpuInterop for SoftwareGpu {
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        let compositor = Compositor::open(OpenOptions::headless()).map_err(|err| {
            PlatformError::Unsupported {
                what: format!("a software adapter: {err}"),
            }
        })?;
        Ok(GpuContext::new(
            compositor.adapter().clone(),
            compositor.device().clone(),
            compositor.queue().clone(),
            AdapterId {
                luid: None,
                vendor: 0,
            },
            None,
        ))
    }

    fn encode_target(
        &self,
        _context: &GpuContext,
        _size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        Err(PlatformError::Unsupported {
            what: "encode targets on the software stand-in".into(),
        })
    }
}

/// What [`DualCapture::on_context`] does.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum GpuMode {
    /// No GPU path (the trait's default).
    None,
    /// Refuses the context.
    Refuse,
    /// Gives a backend whose captures don't start.
    FailStart,
    /// Gives a backend that delivers [`RED`] GPU frames.
    Deliver,
}

/// The fake display on the CPU path, and on a context per its [`GpuMode`].
struct DualCapture {
    cpu: FakeCapture,
    clock: FakeClock,
    size: FrameSize,
    mode: GpuMode,
}

impl Capture for DualCapture {
    fn targets(&self) -> Result<Vec<CaptureTargetInfo>, PlatformError> {
        self.cpu.targets()
    }

    fn start(&self, target: &CaptureTarget) -> Result<Box<dyn CaptureStream>, PlatformError> {
        self.cpu.start(target)
    }

    fn on_context(&self, context: &GpuContext) -> Result<Option<Arc<dyn Capture>>, PlatformError> {
        let gpu = || GpuCapture {
            cpu: FakeCapture::new(self.clock.clone(), self.size),
            clock: self.clock.clone(),
            size: self.size,
            device: context.device().clone(),
            queue: context.queue().clone(),
            fail: self.mode == GpuMode::FailStart,
        };
        match self.mode {
            GpuMode::None => Ok(None),
            GpuMode::Refuse => Err(PlatformError::InvalidState {
                what: "on_context",
                state: "the test refuses every context",
            }),
            GpuMode::FailStart | GpuMode::Deliver => Ok(Some(Arc::new(gpu()))),
        }
    }
}

/// The fake display on a context's device.
struct GpuCapture {
    cpu: FakeCapture,
    clock: FakeClock,
    size: FrameSize,
    device: wgpu::Device,
    queue: wgpu::Queue,
    fail: bool,
}

impl Capture for GpuCapture {
    fn targets(&self) -> Result<Vec<CaptureTargetInfo>, PlatformError> {
        self.cpu.targets()
    }

    fn start(&self, _target: &CaptureTarget) -> Result<Box<dyn CaptureStream>, PlatformError> {
        if self.fail {
            return Err(PlatformError::Unsupported {
                what: "GPU capture in this test".into(),
            });
        }
        Ok(Box::new(GpuStream {
            texture: red_texture(&self.device, &self.queue, self.size),
            clock: self.clock.clone(),
            size: self.size,
            last: None,
            stats: CaptureStats::default(),
            stages: Arc::new(AtomicU64::new(0)),
        }))
    }
}

/// A [`CAPTURED`] `Rgba8UnormSrgb` texture of `size`, as a capture ring's slot would be.
fn red_texture(device: &wgpu::Device, queue: &wgpu::Queue, size: FrameSize) -> wgpu::Texture {
    filled_texture(
        device,
        queue,
        size,
        wgpu::TextureFormat::Rgba8UnormSrgb,
        CAPTURED,
    )
}

/// A texture of `size` and `format` with every texel `texel`.
fn filled_texture(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    size: FrameSize,
    format: wgpu::TextureFormat,
    texel: [u8; 4],
) -> wgpu::Texture {
    let extent = wgpu::Extent3d {
        width: size.width(),
        height: size.height(),
        depth_or_array_layers: 1,
    };
    let texture = device.create_texture(&wgpu::TextureDescriptor {
        label: Some("jstream-core-test-capture"),
        size: extent,
        mip_level_count: 1,
        sample_count: 1,
        dimension: wgpu::TextureDimension::D2,
        format,
        usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
        view_formats: &[],
    });
    let pixels: Vec<u8> = std::iter::repeat_n(texel, (size.width() * size.height()) as usize)
        .flatten()
        .collect();
    queue.write_texture(
        wgpu::TexelCopyTextureInfo {
            texture: &texture,
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        &pixels,
        wgpu::TexelCopyBufferLayout {
            offset: 0,
            bytes_per_row: Some(size.width() * 4),
            rows_per_image: Some(size.height()),
        },
        extent,
    );
    texture
}

/// Delivers its texture as a new frame whenever the clock has moved.
struct GpuStream {
    texture: wgpu::Texture,
    clock: FakeClock,
    size: FrameSize,
    last: Option<MediaTime>,
    stats: CaptureStats,
    stages: Arc<AtomicU64>,
}

impl CaptureStream for GpuStream {
    fn latest(&mut self) -> Result<Option<VideoSurface>, PlatformError> {
        let now = self.clock.now();
        if self.last == Some(now) {
            return Ok(None);
        }
        self.last = Some(now);
        self.stats.frames_captured += 1;
        let info = VideoFrameInfo {
            size: self.size,
            format: PixelFormat::Rgba8,
            color: ColorInfo {
                range: ColorRange::Full,
                ..ColorInfo::default()
            },
            pts: now,
        };
        let sync = Arc::new(CountSync(Arc::clone(&self.stages)));
        Ok(Some(VideoSurface::Gpu(GpuFrame::new(
            self.texture.clone(),
            info,
            sync,
        ))))
    }

    fn stats(&self) -> CaptureStats {
        self.stats
    }
}

/// A hold with nothing to wait for, counting its stages.
struct CountSync(Arc<AtomicU64>);

impl std::fmt::Debug for CountSync {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("CountSync").finish_non_exhaustive()
    }
}

impl FrameSync for CountSync {
    fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
        self.0.fetch_add(1, Ordering::Relaxed);
        Ok(())
    }
}

/// Fake backends whose GPU interop and capture are `gpu` and a [`DualCapture`] in
/// `mode`.
fn backends(clock: &FakeClock, gpu: Arc<dyn GpuInterop>, mode: GpuMode) -> Backends {
    let size = FrameSize::new(64, 36).expect("size");
    let audio = FakeAudioIo::new(clock.clone(), 48_000, ChannelLayout::Stereo).expect("audio");
    Backends {
        clock: Arc::new(clock.clone()),
        capture: Arc::new(DualCapture {
            cpu: FakeCapture::new(clock.clone(), size),
            clock: clock.clone(),
            size,
            mode,
        }),
        audio: Arc::new(audio),
        codecs: Arc::new(FakeCodecs),
        gpu,
        vcam: None,
        video_devices: Arc::new(FakeVideoDevices::new(clock.clone())),
        media: Arc::new(jstream_platform::fake::FakeMediaDecoders::new()),
    }
}

/// Whether `SoftwareGpu` has a device here. Outside CI a machine with none skips.
fn have_software_gpu() -> bool {
    match SoftwareGpu.open_device() {
        Ok(_) => true,
        Err(err) => {
            assert!(
                std::env::var_os("CI").is_none(),
                "CI has no wgpu adapter: {err}"
            );
            let _ = writeln!(
                std::io::stderr(),
                "jstream-core: skipping GPU capture test, no adapter: {err}"
            );
            false
        }
    }
}

/// Which path `open_capture` picked: a platform context or not, and whether the first
/// frame of the primary display's capture is on the GPU.
fn path(backends: &Backends) -> (bool, bool) {
    let parts = parts_from(
        backends,
        gpu_draw(),
        GPU_OPEN_TIMEOUT,
        Arc::new(RenderHub::default()),
        Arc::new(Wanted::default()),
        (1280, 720),
        jstream_protocol::DEFAULT_BASE_FPS,
    );
    let opened = open_capture(&parts).expect("a capture path");
    let mut stream = start_capture(&opened.backends, &crate::snapshot::CaptureKey::primary())
        .expect("a capture starts on some path");
    let frame = stream.latest().expect("latest").expect("a first frame");
    (
        opened.context.is_some(),
        matches!(frame, VideoSurface::Gpu(_)),
    )
}

/// Without a platform device the render thread opens its own and capture delivers CPU
/// frames, whatever the capture backend could do. This is the path on every machine
/// without GPU interop, so it needs no adapter.
#[test]
fn without_gpu_interop_capture_stays_on_the_cpu() {
    let clock = FakeClock::new(Timebase::MICROS);
    for mode in [GpuMode::None, GpuMode::Deliver] {
        let backends = backends(&clock, Arc::new(FakeGpuInterop), mode);
        assert_eq!(path(&backends), (false, false), "{mode:?}");
    }
}

/// With a platform device, capture moves onto it when the backend can deliver GPU
/// frames there. A backend with no GPU path, one that refuses the context and one
/// whose GPU capture does not start all fall back to CPU frames, still composited on
/// the platform's device.
#[test]
fn with_gpu_interop_capture_moves_onto_the_device_or_falls_back() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    for (mode, expected) in [
        (GpuMode::Deliver, (true, true)),
        (GpuMode::None, (true, false)),
        (GpuMode::Refuse, (true, false)),
        (GpuMode::FailStart, (true, false)),
    ] {
        let backends = backends(&clock, Arc::new(SoftwareGpu), mode);
        assert_eq!(path(&backends), expected, "{mode:?}");
    }
}

/// Fake devices whose `on_context` gives themselves, refuses, or (`None`) is the
/// trait's default.
struct DevicesOnContext {
    devices: FakeVideoDevices,
    refuse: Option<bool>,
}

impl VideoDevices for DevicesOnContext {
    fn devices(&self) -> Result<Vec<VideoDeviceInfo>, PlatformError> {
        self.devices.devices()
    }
    fn formats(&self, device: &DeviceId) -> Result<Vec<VideoDeviceFormat>, PlatformError> {
        self.devices.formats(device)
    }
    fn open(
        &self,
        device: &DeviceId,
        format: &VideoDeviceFormat,
        decoder: Option<Box<dyn CaptureDecoder>>,
    ) -> Result<Box<dyn CaptureStream>, PlatformError> {
        self.devices.open(device, format, decoder)
    }
    fn on_context(
        &self,
        _context: &GpuContext,
    ) -> Result<Option<Arc<dyn VideoDevices>>, PlatformError> {
        match self.refuse {
            None => Ok(None),
            Some(true) => Err(PlatformError::InvalidState {
                what: "on_context",
                state: "the test refuses every context",
            }),
            Some(false) => Ok(Some(Arc::new(self.devices.clone()))),
        }
    }
}

/// `open_capture` asks the video-device backend for its GPU path once there is a
/// platform device, and keeps none when the backend has none or refuses the context.
#[test]
fn with_gpu_interop_video_devices_are_asked_onto_the_device() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    for (interop, refuse, expected) in [
        (true, Some(false), true),
        (true, None, false),
        (true, Some(true), false),
        (false, Some(false), false),
    ] {
        let gpu: Arc<dyn GpuInterop> = if interop {
            Arc::new(SoftwareGpu)
        } else {
            Arc::new(FakeGpuInterop)
        };
        let mut backends = backends(&clock, gpu, GpuMode::None);
        backends.video_devices = Arc::new(DevicesOnContext {
            devices: FakeVideoDevices::new(clock.clone()),
            refuse,
        });
        let parts = parts_from(
            &backends,
            gpu_draw(),
            GPU_OPEN_TIMEOUT,
            Arc::new(RenderHub::default()),
            Arc::new(Wanted::default()),
            (1280, 720),
            jstream_protocol::DEFAULT_BASE_FPS,
        );
        let opened = open_capture(&parts).expect("a capture path");
        assert_eq!(
            opened.backends.gpu_devices.is_some(),
            expected,
            "interop {interop}, refuse {refuse:?}"
        );
    }
}

/// The engine's `SharedVideoDevices` passes `on_context` through: no GPU view when the
/// platform's backend has none, its refusal as it is, and otherwise a view sharing the
/// same open devices, so a CPU-view open of a device the view opened on the GPU path
/// moves it rather than opening it twice.
#[test]
fn shared_video_devices_pass_on_context_through() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let context = SoftwareGpu.open_device().expect("a software device");
    let clock = FakeClock::new(Timebase::MICROS);
    for refuse in [None, Some(true)] {
        let shared = crate::runtime::SharedVideoDevices::new(Arc::new(DevicesOnContext {
            devices: FakeVideoDevices::new(clock.clone()),
            refuse,
        }));
        match (refuse, shared.on_context(&context)) {
            (None, Ok(None)) | (Some(true), Err(PlatformError::InvalidState { .. })) => {}
            (_, other) => panic!("refuse {refuse:?}: {:?}", other.map(|v| v.is_some())),
        }
    }
    let fake = FakeVideoDevices::new(clock.clone());
    let shared = crate::runtime::SharedVideoDevices::new(Arc::new(DevicesOnContext {
        devices: fake.clone(),
        refuse: Some(false),
    }));
    let on_gpu = shared
        .on_context(&context)
        .expect("our context")
        .expect("a GPU view");
    let id = DeviceId::new(jstream_platform::fake::FAKE_WEBCAM);
    let format = shared.formats(&id).expect("formats")[0];
    let program = on_gpu
        .open(&id, &format, None)
        .expect("opens on the GPU view");
    let preview = shared.open(&id, &format, None).expect("moves and shares");
    assert_eq!(fake.open_streams(), 1, "one open, shared by both views");
    drop((program, preview));
    assert_eq!(fake.open_streams(), 0);
}

/// What the render thread's compositor saw: whether it opened on the platform's
/// context, and the first pixel of the newest frame it read back.
#[derive(Default)]
struct Seen {
    on_context: Option<bool>,
    pixel: Option<[u8; 4]>,
}

/// The top-left pixel of the frame `frame` read back, as RGBA8: decoded from BT.709
/// limited range when the mix was read back as NV12 (only encoders take it), whose Y is the
/// first byte and whose CbCr pair starts the second plane.
fn first_pixel(frame: &MixFrame) -> Option<[u8; 4]> {
    if !frame.out_planar {
        return frame.out.first_chunk::<4>().copied();
    }
    let luma = *frame.out.first()?;
    let chroma = frame.size.width() as usize * frame.size.height() as usize;
    let (cb, cr) = (*frame.out.get(chroma)?, *frame.out.get(chroma + 1)?);
    Some(limited_to_rgb(luma, cb, cr))
}

/// The RGBA8 of BT.709 limited-range `luma`, `cb` and `cr`.
fn limited_to_rgb(luma: u8, cb: u8, cr: u8) -> [u8; 4] {
    let y = 1.164_38 * (f32::from(luma) - 16.0);
    let (cb, cr) = (f32::from(cb) - 128.0, f32::from(cr) - 128.0);
    let channel = |v: f32| v.round().clamp(0.0, 255.0) as u8;
    [
        channel(y + 1.792_74 * cr),
        channel(y - 0.213_25 * cb - 0.532_91 * cr),
        channel(y + 2.112_40 * cb),
        255,
    ]
}

/// Whether `pixel` is [`RED`], give or take the 1 a round trip through NV12 can add to
/// a channel.
fn is_red(pixel: [u8; 4]) -> bool {
    pixel
        .iter()
        .zip(RED)
        .all(|(got, want)| got.abs_diff(want) <= 1)
}

/// [`gpu_draw`], recording what it was opened on and what it drew into `seen`.
fn watched_draw(seen: Arc<Mutex<Seen>>) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        let mut inner = (gpu_draw())(context)?;
        let seen = Arc::clone(&seen);
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_context = Some(context.is_some());
        let draw: DrawFn = Box::new(
            move |shot, scenes, live, captures, frames, at, meter, warm| {
                let freed = inner(shot, scenes, live, captures, frames, at, meter, warm)?;
                // The first mix drawn this tick; with no video mixes, the program.
                let drawn = frames.iter().find(|frame| frame.due);
                if let Some(pixel) = drawn.and_then(first_pixel) {
                    seen.lock().unwrap_or_else(PoisonError::into_inner).pixel = Some(pixel);
                }
                Ok(freed)
            },
        );
        Ok(draw)
    })
}

/// An output on the GPU path composites the capture's textures on the platform's
/// device with no CPU copy: the frames are counted as GPU captures, and what is read
/// back for the encoder is the captured colour, opaque whatever alpha the texture holds
/// (#451).
#[test]
fn an_output_composites_gpu_capture_frames() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::Deliver);
    let seen = Arc::new(Mutex::new(Seen::default()));
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(watched_draw(Arc::clone(&seen)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut drew_red = false;
    while Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
        let stats = engine.output_stats().expect("running");
        let pixel = seen.lock().unwrap_or_else(PoisonError::into_inner).pixel;
        if stats.gpu_captures >= 2 && stats.readbacks >= 2 && pixel.is_some_and(is_red) {
            drew_red = true;
            break;
        }
    }
    let stats = engine.output_stats();
    assert!(
        drew_red,
        "no red GPU frame was composited and read back: {stats:?}"
    );
    assert_eq!(
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_context,
        Some(true),
        "the compositor opened on the platform's context"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
}

/// A browser engine whose pages paint one colour on the device the engine gives it:
/// half-transparent red, premultiplied sRGB code values in BGRA, as CEF paints.
#[derive(Clone, Default)]
struct PaintingBrowser(Arc<Painter>);

/// What [`PaintingBrowser`]'s pages share.
#[derive(Default)]
struct Painter {
    /// The device and queue pages paint on, while the engine gives one.
    device: Mutex<Option<(wgpu::Device, wgpu::Queue)>>,
    /// Each `use_device` call: whether it gave a device.
    given: Mutex<Vec<bool>>,
}

/// Red at alpha 128, premultiplied in code values (128 * 255 / 255), in BGRA order.
const PAGE_TEXEL: [u8; 4] = [0, 0, 128, 128];

impl jstream_browser::BrowserBackend for PaintingBrowser {
    fn open(
        &self,
        spec: &jstream_browser::PageSpec,
    ) -> Result<Box<dyn jstream_browser::BrowserPage>, jstream_browser::BrowserError> {
        Ok(Box::new(PaintedPage {
            painter: Arc::clone(&self.0),
            size: spec.size,
            painted: Mutex::new(None),
            audio: jstream_browser::PageAudio::new(),
        }))
    }

    fn use_device(&self, gpu: Option<&GpuContext>) {
        *self.0.device.lock().unwrap_or_else(PoisonError::into_inner) =
            gpu.map(|gpu| (gpu.device().clone(), gpu.queue().clone()));
        self.0
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(gpu.is_some());
    }
}

struct PaintedPage {
    painter: Arc<Painter>,
    size: FrameSize,
    /// The frame painted on the current device, kept so a page that hasn't changed
    /// hands out the same texture.
    painted: Mutex<Option<GpuFrame>>,
    audio: Arc<jstream_browser::PageAudio>,
}

impl jstream_browser::BrowserPage for PaintedPage {
    fn frame(&self) -> Option<GpuFrame> {
        let device = self
            .painter
            .device
            .lock()
            .unwrap_or_else(PoisonError::into_inner);
        let (device, queue) = device.as_ref()?;
        let mut painted = self.painted.lock().unwrap_or_else(PoisonError::into_inner);
        if painted.is_none() {
            let texture = filled_texture(
                device,
                queue,
                self.size,
                wgpu::TextureFormat::Bgra8Unorm,
                PAGE_TEXEL,
            );
            let info = VideoFrameInfo {
                size: self.size,
                format: PixelFormat::Bgra8,
                color: ColorInfo {
                    range: ColorRange::Full,
                    ..ColorInfo::default()
                },
                pts: MediaTime::zero(Timebase::MICROS),
            };
            let sync = Arc::new(CountSync(Arc::new(AtomicU64::new(0))));
            *painted = Some(GpuFrame::new(texture, info, sync));
        }
        painted.clone()
    }

    fn set_css(&mut self, _css: &str) {}

    fn reload(&mut self) {}

    fn set_hidden(&mut self, _hidden: bool) {}

    fn audio(&self) -> &Arc<jstream_browser::PageAudio> {
        &self.audio
    }

    fn denied_requests(&self) -> u64 {
        0
    }
}

/// On the GPU path a browser page paints on the engine's GPU context, which the program
/// stage draws on, and the render thread samples its texture there as
/// premultiplied sRGB: half-transparent red over the black canvas reads back, in a new
/// collection's browser-style blending, as red 128, half the encoded value,
/// not the darker red reading it as straight alpha would give (64). The browser gets
/// the context once, when it is set, and keeps it when the stage stops.
#[test]
fn a_browser_page_is_composited_from_its_gpu_frames() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::None);
    let browser = PaintingBrowser::default();
    let seen = Arc::new(Mutex::new(Seen::default()));
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_browser(Arc::new(browser.clone()))
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(watched_draw(Arc::clone(&seen)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    show_a_page(&control);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    // Full red at alpha 128/255 over black, mixed in sRGB-encoded values.
    let red = 128.0_f32;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut pixel = None;
    while Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
        pixel = seen.lock().unwrap_or_else(PoisonError::into_inner).pixel;
        if pixel.is_some_and(|[r, g, b, a]| {
            (f32::from(r) - red).abs() <= 3.0 && g == 0 && b == 0 && a == 255
        }) {
            break;
        }
    }
    let got = pixel.map(|[r, g, b, a]| (f32::from(r), g, b, a));
    assert!(
        got.is_some_and(|(r, g, b, a)| (r - red).abs() <= 3.0 && g == 0 && b == 0 && a == 255),
        "the page was not composited as premultiplied red: {pixel:?}, expected red {red:.0}"
    );
    assert_eq!(
        *browser
            .0
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        [true],
        "the browser got the engine's context once, which the stage drew on"
    );
    assert_eq!(
        seen.lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_context,
        Some(true),
        "the compositor opened on the engine's context"
    );

    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
    assert_eq!(
        *browser
            .0
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner),
        [true],
        "the page keeps the engine's context when the stage stops"
    );
}

/// #1194: with no output running, `video.snapshot` draws a browser page's GPU frames,
/// because the snapshot compositor opens on the engine's GPU context, the one the page
/// paints on. It drew the page as nothing on a device of its own. A new collection
/// blends browser-style, so half-transparent red over black reads back as
/// red 128, half the encoded value.
#[test]
fn a_snapshot_draws_a_browser_pages_gpu_frames() {
    use crate::snapshot::{decode_base64, decode_png};
    use jstream_protocol::{Query, QueryResult};
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::None);
    let browser = PaintingBrowser::default();
    let engine = Engine::new()
        .with_backends(backends)
        .with_browser(Arc::new(browser.clone()));
    let control = connected(&engine);
    show_a_page(&control);

    // Full red at alpha 128/255 over black, mixed in sRGB-encoded values.
    let red = 128.0_f32;
    let deadline = Instant::now() + Duration::from_secs(20);
    let mut pixel = None;
    while Instant::now() < deadline {
        clock.advance(50_000);
        let result = super::query(&control, Query::VideoSnapshot).expect("video.snapshot");
        let QueryResult::VideoSnapshot { png, .. } = result else {
            panic!("not a snapshot: {result:?}");
        };
        let (width, height, rgba) = decode_png(&decode_base64(&png).expect("base64")).expect("png");
        let i = ((height / 2) as usize * width as usize + (width / 2) as usize) * 4;
        let [r, g, b, a] = [rgba[i], rgba[i + 1], rgba[i + 2], rgba[i + 3]];
        pixel = Some([r, g, b, a]);
        if (f32::from(r) - red).abs() <= 3.0 && g == 0 && b == 0 && a == 255 {
            break;
        }
        thread::sleep(Duration::from_millis(20));
    }
    let got = pixel.map(|[r, g, b, a]| (f32::from(r), g, b, a));
    assert!(
        got.is_some_and(|(r, g, b, a)| (r - red).abs() <= 3.0 && g == 0 && b == 0 && a == 255),
        "the snapshot did not draw the page: {pixel:?}, expected red {red:.0}"
    );
}

/// Puts a scene showing a `browser` source on program.
fn show_a_page(control: &InProcessControl) {
    batch(
        control,
        Batch {
            edits: vec![
                create("main"),
                Edit::SourceCreate {
                    source_id: SourceId::new("page"),
                    name: "Page".into(),
                    kind: SourceKind::Builtin {
                        kind: "browser".into(),
                    },
                    settings: Settings(
                        [("url".to_owned(), json!("https://example.com/"))]
                            .into_iter()
                            .collect(),
                    ),
                    duplicated_from: None,
                },
                add("main", "item", "page"),
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a scene showing the page");
    block_on(control.call(switch_call("main"))).expect("scene.switch");
}

/// What a [`breaking_draw`] fails, standing in for the two ways the GPU path breaks
/// mid-run (#451).
#[derive(Clone, Copy, Debug)]
enum Breaks {
    /// Every frame that shows a GPU capture frame fails, as an import of another
    /// backend's texture would.
    GpuFrames,
    /// Every frame fails while on the platform's context, as on a removed device.
    Context,
    /// As `Context`, and the compositor cannot open on a device of its own either.
    Everywhere,
}

/// What a [`breaking_draw`] saw: the device each open was on (`true` for the
/// platform's context), and the first pixel of the newest frame drawn without one.
#[derive(Default)]
struct Opens {
    on_context: Vec<bool>,
    own_pixel: Option<[u8; 4]>,
}

/// What a `FakeCapture` CPU frame composites to: all-zero BGRA, alpha ignored.
const BLACK: [u8; 4] = [0, 0, 0, 255];

/// [`gpu_draw`], failing as `breaks` says.
fn breaking_draw(breaks: Breaks, opens: Arc<Mutex<Opens>>) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        let on_context = context.is_some();
        opens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_context
            .push(on_context);
        if !on_context && matches!(breaks, Breaks::Everywhere) {
            return Err("no device of its own in this test".to_owned());
        }
        let mut inner = (gpu_draw())(context)?;
        let opens = Arc::clone(&opens);
        let draw: DrawFn = Box::new(
            move |shot, scenes, live, captures, frames, at, meter, warm| {
                let gpu_frame = shot.captures().iter().any(|key| {
                    captures
                        .frame(key)
                        .is_some_and(|frame| matches!(frame.image, CaptureImage::Gpu(_)))
                });
                match breaks {
                    Breaks::GpuFrames if gpu_frame => {
                        return Err(DrawError::Failed("unsupported format".to_owned()));
                    }
                    Breaks::Context | Breaks::Everywhere if on_context => {
                        return Err(DrawError::Failed("device removed".to_owned()));
                    }
                    _ => {}
                }
                let freed = inner(shot, scenes, live, captures, frames, at, meter, warm)?;
                let drawn = frames.iter().find(|frame| frame.due);
                if !on_context && let Some(pixel) = drawn.and_then(first_pixel) {
                    opens
                        .lock()
                        .unwrap_or_else(PoisonError::into_inner)
                        .own_pixel = Some(pixel);
                }
                Ok(freed)
            },
        );
        Ok(draw)
    })
}

/// An engine on the software GPU path, capturing per `mode`, whose compositor breaks as
/// `breaks` says.
fn breaking_engine(
    clock: &FakeClock,
    mode: GpuMode,
    breaks: Breaks,
    opens: &Arc<Mutex<Opens>>,
) -> Engine {
    Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends(clock, Arc::new(SoftwareGpu), mode))
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(breaking_draw(breaks, Arc::clone(opens)))
        .with_publish(Box::new(RecordingPublish::new()))
}

/// Advances the clock a tick at a time until `done` holds or 30 s pass; whether it held.
fn tick_until(clock: &FakeClock, done: impl FnMut() -> bool) -> bool {
    tick_within(clock, Duration::from_secs(30), done)
}

/// [`tick_until`] with its own wall-clock bound, for a test whose ticks each draw a
/// pass meant to be slow.
fn tick_within(clock: &FakeClock, bound: Duration, mut done: impl FnMut() -> bool) -> bool {
    let deadline = Instant::now() + bound;
    while Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(10));
        if done() {
            return true;
        }
    }
    false
}

/// When compositing keeps failing on the GPU path mid-run, because every GPU capture
/// frame fails to import or because the context's device went away, the output does
/// not fail: the render thread reopens the compositor on a device of its own, restarts
/// the capture on the CPU path and carries on, and the fallback is counted (#451).
#[test]
fn an_output_falls_back_from_the_gpu_path_mid_run() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    for breaks in [Breaks::GpuFrames, Breaks::Context] {
        let clock = FakeClock::new(Timebase::MICROS);
        let opens = Arc::new(Mutex::new(Opens::default()));
        let engine = breaking_engine(&clock, GpuMode::Deliver, breaks, &opens);
        let control = connected(&engine);
        block_on(control.call(output_call("yt", true))).expect("output.start");
        let mut stats = None;
        let fell_back = tick_until(&clock, || {
            let now = engine.output_stats().expect("still running");
            let pixel = opens
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .own_pixel;
            let done = now.gpu_fallbacks == 1 && pixel == Some(BLACK);
            stats = Some(now);
            done
        });
        assert!(
            fell_back,
            "{breaks:?}: no fallback to the CPU path: {stats:?}"
        );
        let stats = stats.expect("read");
        // The CPU path keeps drawing: more frames are read back, none on the GPU path.
        let mut later = None;
        let drew = tick_until(&clock, || {
            let now = engine.output_stats().expect("still running");
            let done = now.readbacks >= stats.readbacks + 3;
            later = Some(now);
            done
        });
        let later = later.expect("read");
        assert!(drew, "{breaks:?}: {later:?}");
        assert_eq!(
            later.gpu_captures, stats.gpu_captures,
            "{breaks:?}: off the GPU path"
        );
        assert_eq!(later.gpu_fallbacks, 1, "{breaks:?}");
        assert_eq!(
            output_state(&control, "yt"),
            OutputState::Active,
            "{breaks:?}"
        );
        assert_eq!(
            opens
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .on_context,
            vec![true, false],
            "{breaks:?}: opened on the context, then on its own device"
        );
        block_on(control.call(output_call("yt", false))).expect("output.stop");
        assert!(engine.output_stats().is_none());
    }
}

/// A fallback from the GPU path, on a context that isn't lost, leaves the browser pages
/// on the engine's context, while the output runs on: the preview and snapshots still
/// draw them there. Before one shared context the pages lost their device
/// (#451).
#[test]
fn a_gpu_fallback_leaves_browser_pages_on_the_engines_context() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Opens::default()));
    let browser = PaintingBrowser::default();
    let engine = breaking_engine(&clock, GpuMode::None, Breaks::Context, &opens)
        .with_browser(Arc::new(browser.clone()));
    let control = connected(&engine);
    show_a_page(&control);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let given = || {
        browser
            .0
            .given
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    };
    let fell_back = || {
        engine
            .output_stats()
            .is_some_and(|stats| stats.gpu_fallbacks == 1)
    };
    assert!(
        tick_until(&clock, fell_back),
        "no fallback: {:?}",
        engine.output_stats()
    );
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    assert_eq!(given(), [true], "the pages keep the engine's context");
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert_eq!(given(), [true], "and keep it once the stage stops");
}

/// A fallback that cannot open the compositor on a device of its own fails the output,
/// instead of riding out more errors on the broken path.
#[test]
fn an_output_fails_when_the_gpu_fallback_fails() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Opens::default()));
    let engine = breaking_engine(&clock, GpuMode::Deliver, Breaks::Everywhere, &opens);
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let failed = tick_until(&clock, || {
        output_state(&control, "yt") == OutputState::Failed && engine.output_stats().is_none()
    });
    assert!(
        failed,
        "the output did not fail: {:?}",
        engine.output_stats()
    );
    assert_eq!(
        opens
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .on_context,
        vec![true, false],
        "one fallback was tried"
    );
}

/// [`gpu_draw`], destroying the device of each of the first `lose` compositors it opens
/// once that one has drawn `after` frames: what a driver reset after a hang (Windows'
/// TDR) does to it, as wgpu reports both through the device-lost callback (#349). Each
/// open is recorded in `opens`.
///
/// A driver's loss is reported at once, but wgpu reports `destroy` only once the work
/// already submitted has finished. The render thread no longer waits for that work,
/// and on a slow software adapter the frames on their way could outlast
/// the run of failed draws that fails the output. So the hook waits for them, as the
/// loss it stands in for would not.
fn losing_draw(lose: usize, after: u32, opens: Arc<Mutex<Vec<bool>>>) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        let opened = {
            let mut opens = opens.lock().unwrap_or_else(PoisonError::into_inner);
            opens.push(context.is_some());
            opens.len()
        };
        let drawn = AtomicU64::new(0);
        let hook: DrawHook = Arc::new(move |compositor: &Compositor| {
            if opened <= lose && drawn.fetch_add(1, Ordering::Relaxed) + 1 == u64::from(after) {
                compositor.destroy_device();
                let _ = compositor.device().poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(5)),
                });
            }
        });
        (gpu_draw_with(hook))(context)
    })
}

/// An engine on [`losing_draw`], with GPU interop from `gpu`.
fn losing_engine(
    clock: &FakeClock,
    gpu: Arc<dyn GpuInterop>,
    mode: GpuMode,
    draw: OpenDraw,
) -> Engine {
    Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends(clock, gpu, mode))
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(draw)
        .with_publish(Box::new(RecordingPublish::new()))
}

/// When the render thread's own device is lost mid-run, the output keeps streaming: the
/// compositor opens on a new device at once and draws on, and the loss is counted
/// (#349).
#[test]
fn an_output_survives_losing_its_own_gpu_device() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let engine = losing_engine(
        &clock,
        Arc::new(FakeGpuInterop),
        GpuMode::None,
        losing_draw(1, 5, Arc::clone(&opens)),
    );
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let mut stats = None;
    let lost = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = now.gpu_device_losses == 1
            && opens.lock().unwrap_or_else(PoisonError::into_inner).len() == 2;
        stats = Some(now);
        done
    });
    assert!(lost, "no loss, or no reopen: {stats:?}");
    let stats = stats.expect("read");
    let mut later = None;
    let drew = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = now.readbacks >= stats.readbacks + 3;
        later = Some(now);
        done
    });
    let later = later.expect("read");
    assert!(drew, "the new device draws: {later:?}");
    assert_eq!(
        (later.gpu_device_losses, later.gpu_fallbacks),
        (1, 0),
        "one loss, and no context to leave"
    );
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    assert_eq!(
        *opens.lock().unwrap_or_else(PoisonError::into_inner),
        vec![false, false],
        "opened on its own device twice"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
}

/// A device loss while an effect-pack filter draws is blamed on that effect (#349): it
/// is quarantined and bypassed from then on, `gpu.device_lost` names it, `kind.list`
/// marks it, the quarantine survives a new engine on the same folder, and
/// `effect.enable` lifts it.
#[test]
fn a_device_loss_quarantines_the_pack_effect_that_was_drawing() {
    use crate::effect_packs::test_pack::{self, KIND, Temp};
    use jstream_protocol::{
        Action, Call, Event, FilterChain, FilterId, FilterOwner, Query, QueryResult,
    };

    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let temp = Temp::new("loss");
    test_pack::write(&temp.pack(), test_pack::MUL);
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let engine = losing_engine(
        &clock,
        Arc::new(FakeGpuInterop),
        GpuMode::None,
        losing_draw(1, 5, Arc::clone(&opens)),
    );
    engine.watch_effect_packs(&temp.0);
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        Batch {
            edits: vec![
                create("main"),
                Edit::SourceCreate {
                    source_id: SourceId::new("bg"),
                    name: "bg".into(),
                    kind: SourceKind::Builtin {
                        kind: "color".into(),
                    },
                    settings: Settings::default(),
                    duplicated_from: None,
                },
                add("main", "item", "bg"),
                Edit::FilterAdd {
                    owner: FilterOwner::Source {
                        source_id: SourceId::new("bg"),
                    },
                    chain: FilterChain::Video,
                    filter_id: FilterId::new("tint"),
                    kind: KIND.into(),
                    settings: Settings::default(),
                    enabled: None,
                    index: None,
                },
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a scene drawing a pack filter");
    engine
        .set_source_frame(&SourceId::new("bg"), 1, 1, &[255, 255, 255, 255])
        .expect("a frame for bg");
    block_on(control.call(switch_call("main"))).expect("scene.switch");
    let quarantined = |control: &InProcessControl| {
        let Ok(QueryResult::KindList { kinds }) = super::query(control, Query::KindList) else {
            panic!("kind.list");
        };
        kinds
            .iter()
            .find(|k| k.kind_id == KIND)
            .expect("the pack kind is listed")
            .quarantined
    };
    assert!(!quarantined(&control));

    block_on(control.call(output_call("yt", true))).expect("output.start");
    let lost = tick_until(&clock, || {
        engine
            .output_stats()
            .is_some_and(|stats| stats.gpu_device_losses == 1)
            && opens.lock().unwrap_or_else(PoisonError::into_inner).len() == 2
    });
    assert!(lost, "no loss, or no reopen: {:?}", engine.output_stats());
    // The counter goes up before the engine hears of the loss, so wait for the event.
    let mut event = None;
    let heard = tick_until(&clock, || {
        event = event.take().or_else(|| {
            super::drain(&mut events)
                .into_iter()
                .find_map(|event| match event {
                    Event::GpuDeviceLost {
                        blamed,
                        quarantined,
                        recovering,
                        ..
                    } => Some((blamed, quarantined, recovering)),
                    _ => None,
                })
        });
        event.is_some()
    });
    assert!(heard, "no gpu.device_lost");
    assert_eq!(
        event,
        Some((vec![KIND.to_owned()], vec![KIND.to_owned()], true)),
        "the loss names the pack effect that drew"
    );
    assert!(quarantined(&control));
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    block_on(control.call(output_call("yt", false))).expect("output.stop");

    // A new engine on the same folder keeps the quarantine.
    let again = Engine::new();
    again.watch_effect_packs(&temp.0);
    let again_control = connected(&again);
    assert!(quarantined(&again_control), "kept across restarts");

    let enable = |control: &InProcessControl, kind: &str| {
        block_on(control.call(Call::Action {
            action: Action::EffectEnable {
                kind_id: kind.into(),
            },
        }))
    };
    enable(&control, KIND).expect("effect.enable");
    assert!(!quarantined(&control));
    enable(&control, KIND).expect("a kind not quarantined: nothing to do");
    assert!(
        enable(&control, "tint/none").is_err(),
        "a kind no pack has and no quarantine names"
    );
}

/// An effect-pack filter whose pass runs longer than half the frame budget on the GPU,
/// tick after tick, is quarantined before it could hang the device (#349): the device
/// is not lost, `gpu.effect_slow` names the kind, and `kind.list` marks it. Only where
/// the GPU has timestamp queries, which lavapipe, the software adapter CI draws on, has.
#[test]
fn a_pack_effect_that_runs_too_long_on_the_gpu_is_quarantined() {
    use crate::effect_packs::test_pack::{self, KIND, Temp};
    use jstream_protocol::{Event, FilterChain, FilterId, FilterOwner, Query, QueryResult};

    /// Far more than half a 30 fps frame on a software adapter at [`SOFTWARE_SIZE`], and
    /// on a GPU at [`HARDWARE_SIZE`].
    const SLOW: &str = "@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> {\n    var c = src(in.uv);\n    for (var i = 0; i < 20000; i++) {\n        c = fract(c * 1.0001 + vec4<f32>(0.0001));\n    }\n    return c;\n}\n";
    /// About 0.4 s a pass on lavapipe and 1.3 s on WARP.
    const SOFTWARE_SIZE: u32 = 128;
    /// 64 times the pixels: a Radeon 780M runs the pass over 128 × 128 in under half a
    /// frame, so the guard never tripped there (#1723). Not more, so that a pass stays
    /// well inside Windows' 2 s GPU timeout on a slower GPU.
    const HARDWARE_SIZE: u32 = 1024;

    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    // The adapter the render thread opens on: one without timestamp queries times
    // nothing, and only a device loss guards it.
    let (timed, software) = Compositor::open(OpenOptions::hardware())
        .map(|mut compositor| {
            let software = compositor.adapter().get_info().device_type == wgpu::DeviceType::Cpu;
            (compositor.time_passes(), software)
        })
        .unwrap_or((false, true));
    if !timed {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the GPU-time guard test, no timestamp queries"
        );
        return;
    }
    let temp = Temp::new("slow");
    test_pack::write(&temp.pack(), SLOW);
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Vec::new()));
    // A draw that never loses its device.
    let engine = losing_engine(
        &clock,
        Arc::new(FakeGpuInterop),
        GpuMode::None,
        losing_draw(0, 0, Arc::clone(&opens)),
    );
    engine.watch_effect_packs(&temp.0);
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        Batch {
            edits: vec![
                create("main"),
                Edit::SourceCreate {
                    source_id: SourceId::new("bg"),
                    name: "bg".into(),
                    kind: SourceKind::Builtin {
                        kind: "color".into(),
                    },
                    settings: Settings::default(),
                    duplicated_from: None,
                },
                add("main", "item", "bg"),
                Edit::FilterAdd {
                    owner: FilterOwner::Source {
                        source_id: SourceId::new("bg"),
                    },
                    chain: FilterChain::Video,
                    filter_id: FilterId::new("tint"),
                    kind: KIND.into(),
                    settings: Settings::default(),
                    enabled: None,
                    index: None,
                },
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a scene drawing a pack filter");
    let size = if software {
        SOFTWARE_SIZE
    } else {
        HARDWARE_SIZE
    };
    let pixels = vec![255; (size * size * 4) as usize];
    engine
        .set_source_frame(&SourceId::new("bg"), size, size, &pixels)
        .expect("a frame for bg");
    block_on(control.call(switch_call("main"))).expect("scene.switch");

    block_on(control.call(output_call("yt", true))).expect("output.start");
    let mut event = None;
    // The guard reports a kind after `SLOW_FRAMES` slow ticks, and each tick here draws
    // a pass meant to be slow: about 0.4 s on lavapipe and 1.3 s on WARP, where 30
    // ticks outrun `tick_until`'s 30 s. The bound allows 30 ticks of 4 s.
    let bound = Duration::from_secs(4 * u64::from(crate::runtime::pass_guard::SLOW_FRAMES));
    let heard = tick_within(&clock, bound, || {
        event = event.take().or_else(|| {
            super::drain(&mut events)
                .into_iter()
                .find_map(|event| match event {
                    Event::GpuEffectSlow {
                        kind_id,
                        took_us,
                        limit_us,
                        quarantined,
                    } => Some((kind_id, took_us, limit_us, quarantined)),
                    _ => None,
                })
        });
        event.is_some()
    });
    let stats = engine.output_stats().expect("still running");
    assert!(heard, "no gpu.effect_slow: {stats:?}");
    let (kind_id, took_us, limit_us, quarantined) = event.expect("heard");
    assert_eq!(kind_id, KIND);
    assert!(took_us > limit_us, "{took_us} µs over {limit_us} µs");
    assert_eq!(quarantined, vec![KIND.to_owned()]);
    assert_eq!(stats.gpu_device_losses, 0, "turned off before any loss");
    let Ok(QueryResult::KindList { kinds }) = super::query(&control, Query::KindList) else {
        panic!("kind.list");
    };
    assert!(
        kinds
            .iter()
            .any(|kind| kind.kind_id == KIND && kind.quarantined),
        "kind.list marks it"
    );
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// A preview's pictures are guarded as the program stage's are (#2107): an effect-pack
/// filter whose pass runs longer than half the frame budget, picture after picture, in
/// a preview stream the hub draws on its own compositor, with no output running, is
/// quarantined. `gpu.effect_slow` names it and `kind.list` marks it. Only where the GPU
/// has timestamp queries, as [`a_pack_effect_that_runs_too_long_on_the_gpu_is_quarantined`].
#[test]
fn a_pack_effect_that_runs_too_long_in_a_preview_is_quarantined() {
    use crate::effect_packs::test_pack::{self, KIND, Temp};
    use jstream_protocol::{Action, Call, FilterChain, FilterId, FilterOwner, Query, QueryResult};

    /// The program test's shader: far more than half a 30 fps frame on a software
    /// adapter at [`SIZE`].
    const SLOW: &str = "@fragment\nfn fs(in: VsOut) -> @location(0) vec4<f32> {\n    var c = src(in.uv);\n    for (var i = 0; i < 20000; i++) {\n        c = fract(c * 1.0001 + vec4<f32>(0.0001));\n    }\n    return c;\n}\n";
    /// The source's frame, which the filter is drawn at. Only a software adapter runs
    /// this test: on a GPU the pass may well fit in half a frame.
    const SIZE: u32 = 128;

    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let (timed, software) = Compositor::open(OpenOptions::hardware())
        .map(|mut compositor| {
            let software = compositor.adapter().get_info().device_type == wgpu::DeviceType::Cpu;
            (compositor.time_passes(), software)
        })
        .unwrap_or((false, true));
    if !(timed && software) {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the preview GPU-time guard test, no timestamp queries on a software adapter"
        );
        return;
    }
    let temp = Temp::new("slow-preview");
    test_pack::write(&temp.pack(), SLOW);
    let clock = FakeClock::new(Timebase::MICROS);
    let engine = Engine::new()
        .with_backends(backends(&clock, Arc::new(FakeGpuInterop), GpuMode::None))
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .without_preview_stage()
        .with_preview_draw(crate::preview::gpu_draw(None));
    engine.watch_effect_packs(&temp.0);
    let control = connected(&engine);
    let mut events = control.events();
    batch(
        &control,
        Batch {
            edits: vec![
                create("main"),
                Edit::SourceCreate {
                    source_id: SourceId::new("bg"),
                    name: "bg".into(),
                    kind: SourceKind::Builtin {
                        kind: "color".into(),
                    },
                    settings: Settings::default(),
                    duplicated_from: None,
                },
                add("main", "item", "bg"),
                Edit::FilterAdd {
                    owner: FilterOwner::Source {
                        source_id: SourceId::new("bg"),
                    },
                    chain: FilterChain::Video,
                    filter_id: FilterId::new("tint"),
                    kind: KIND.into(),
                    settings: Settings::default(),
                    enabled: None,
                    index: None,
                },
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a scene drawing a pack filter");
    let pixels = vec![255; (SIZE * SIZE * 4) as usize];
    engine
        .set_source_frame(&SourceId::new("bg"), SIZE, SIZE, &pixels)
        .expect("a frame for bg");
    block_on(control.call(switch_call("main"))).expect("scene.switch");
    let mut frames = control.binary();
    block_on(control.call(Call::Action {
        action: Action::PreviewSubscribe {
            channel: 1,
            max_width: Some(SIZE),
            max_height: Some(SIZE),
            fps: Some(30),
            codecs: Vec::new(),
            scene_id: None,
            source: None,
            source_id: None,
        },
    }))
    .expect("preview.subscribe");
    // Each picture draws the slow pass, about 0.4 s on lavapipe, and a new frame for
    // the source each time keeps the stream drawing; the guard reports the kind after
    // `SLOW_FRAMES` slow pictures. The bound allows 4 s a picture.
    let bound = Duration::from_secs(4 * u64::from(crate::runtime::pass_guard::SLOW_FRAMES));
    let deadline = Instant::now() + bound;
    let mut event = None;
    let mut shade = 0u8;
    while event.is_none() && Instant::now() < deadline {
        shade = shade.wrapping_add(1);
        let pixels = vec![shade; (SIZE * SIZE * 4) as usize];
        engine
            .set_source_frame(&SourceId::new("bg"), SIZE, SIZE, &pixels)
            .expect("a frame for bg");
        drop(super::preview::frame_within(
            &mut frames,
            Duration::from_secs(10),
        ));
        event = drain(&mut events)
            .into_iter()
            .find_map(|event| match event {
                Event::GpuEffectSlow {
                    kind_id,
                    took_us,
                    limit_us,
                    quarantined,
                } => Some((kind_id, took_us, limit_us, quarantined)),
                _ => None,
            });
    }
    let (kind_id, took_us, limit_us, quarantined) = event.expect("no gpu.effect_slow");
    assert_eq!(kind_id, KIND);
    assert!(took_us > limit_us, "{took_us} µs over {limit_us} µs");
    assert_eq!(quarantined, vec![KIND.to_owned()]);
    let Ok(QueryResult::KindList { kinds }) = super::query(&control, Query::KindList) else {
        panic!("kind.list");
    };
    assert!(
        kinds
            .iter()
            .any(|kind| kind.kind_id == KIND && kind.quarantined),
        "kind.list marks it"
    );
}

/// When the platform context's device is lost mid-run, the render thread leaves the GPU
/// path at once, without waiting for [`GPU_FALLBACK_ERRORS`]: the compositor opens on a
/// device of its own and the capture moves to the CPU path (#349, #451).
#[test]
fn an_output_leaves_a_lost_gpu_context_at_once() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let engine = losing_engine(
        &clock,
        Arc::new(SoftwareGpu),
        GpuMode::Deliver,
        losing_draw(1, 5, Arc::clone(&opens)),
    );
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let mut stats = None;
    let left = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = now.gpu_device_losses == 1 && now.gpu_fallbacks == 1;
        stats = Some(now);
        done
    });
    assert!(left, "the lost context was not left: {stats:?}");
    let stats = stats.expect("read");
    let mut later = None;
    let drew = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = now.readbacks >= stats.readbacks + 3;
        later = Some(now);
        done
    });
    let later = later.expect("read");
    assert!(drew, "the CPU path draws: {later:?}");
    assert_eq!(later.gpu_captures, stats.gpu_captures, "off the GPU path");
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    assert_eq!(
        *opens.lock().unwrap_or_else(PoisonError::into_inner),
        vec![true, false],
        "opened on the context, then on its own device"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
}

/// A GPU that keeps being lost is not reopened for ever: the third loss within a minute
/// fails the output (#349).
#[test]
fn an_output_fails_at_its_third_gpu_loss_in_a_minute() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let engine = losing_engine(
        &clock,
        Arc::new(FakeGpuInterop),
        GpuMode::None,
        losing_draw(usize::MAX, 3, Arc::clone(&opens)),
    );
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let failed = tick_until(&clock, || {
        output_state(&control, "yt") == OutputState::Failed && engine.output_stats().is_none()
    });
    assert!(
        failed,
        "the output did not fail: {:?}",
        engine.output_stats()
    );
    assert_eq!(
        *opens.lock().unwrap_or_else(PoisonError::into_inner),
        vec![false, false, false],
        "reopened after the first two losses, not after the third"
    );
}

/// Lets a [`hanging_fallback`]'s open return when dropped, so a failing test unwinds
/// instead of waiting on the hung thread.
struct Release(Arc<(Mutex<bool>, Condvar)>);

impl Drop for Release {
    fn drop(&mut self) {
        let (released, wake) = &*self.0;
        *released.lock().unwrap_or_else(PoisonError::into_inner) = true;
        wake.notify_all();
    }
}

/// An [`OpenDraw`] whose compositor on the platform's context draws the mix's first draw
/// and one frame (the CPU stand-in's) and then fails every frame, and whose open on a
/// device of its own hangs until `release` is set.
fn hanging_fallback(release: Arc<(Mutex<bool>, Condvar)>) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        if context.is_none() {
            let (released, wake) = &*release;
            let mut released = released.lock().unwrap_or_else(PoisonError::into_inner);
            while !*released {
                released = wake.wait(released).unwrap_or_else(PoisonError::into_inner);
            }
            return Err("released after the test".to_owned());
        }
        let mut inner = (cpu_draw())(context)?;
        let mut drawn = 0;
        let draw: DrawFn = Box::new(
            move |shot, scenes, live, captures, frames, at, meter, warm| {
                // The first draw is pushed to no one; the second is the frame.
                if drawn == 2 {
                    return Err(DrawError::Failed("device removed".to_owned()));
                }
                drawn += 1;
                inner(shot, scenes, live, captures, frames, at, meter, warm)
            },
        );
        Ok(draw)
    })
}

/// A fallback whose compositor hangs while opening on a device of its own neither
/// freezes the output nor leaves it hanging: the render thread keeps repeating the last
/// frame while it waits, and fails the output at the open deadline (#577).
#[test]
fn a_hung_gpu_fallback_fails_the_output_at_its_deadline() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let gate = Arc::new((Mutex::new(false), Condvar::new()));
    let timeout = Duration::from_secs(2);
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends(&clock, Arc::new(SoftwareGpu), GpuMode::Deliver))
        .with_open_timeout(timeout)
        .with_draw(hanging_fallback(Arc::clone(&gate)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    // Dropped before the engine, which joins the render thread.
    let _release = Release(gate);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    // The first frame draws; the next third of a second fails and sets the fallback off.
    let mut received = 0;
    tick_until(&clock, || {
        received = engine
            .output_stats()
            .map_or(0, |stats| stats.video.received);
        received >= 15
    });
    let started = Instant::now();
    // While the fallback hangs the last frame repeats, and the output is still active.
    for _ in 0..20 {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(10));
    }
    let repeating = engine.output_stats().expect("still running");
    assert!(
        repeating.video.received > received,
        "the output froze: {repeating:?}"
    );
    assert_eq!(repeating.readbacks, 1, "{repeating:?}");
    assert_eq!(repeating.gpu_fallbacks, 0, "{repeating:?}");
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    let failed = tick_until(&clock, || {
        output_state(&control, "yt") == OutputState::Failed
    });
    assert!(
        failed,
        "the output did not fail: {:?}",
        engine.output_stats()
    );
    assert!(
        started.elapsed() >= timeout.saturating_sub(Duration::from_millis(500)),
        "failed before the deadline"
    );
}

/// GPU interop on a software device with NV12 textures, whose encode targets are plain
/// `NV12` textures counting their stages: the platform's encode path, minus the
/// platform. `None` where the adapter has no `TEXTURE_FORMAT_NV12`.
struct Nv12Gpu {
    stages: Arc<AtomicU64>,
}

impl Nv12Gpu {
    fn open_context() -> Result<GpuContext, PlatformError> {
        let compositor = Compositor::open(OpenOptions::headless()).map_err(|err| {
            PlatformError::Unsupported {
                what: format!("a software adapter: {err}"),
            }
        })?;
        let adapter = compositor.adapter().clone();
        if !adapter
            .features()
            .contains(wgpu::Features::TEXTURE_FORMAT_NV12)
        {
            return Err(PlatformError::Unsupported {
                what: "NV12 textures on the software adapter".into(),
            });
        }
        let (device, queue) = block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            label: Some("jstream-core-test-nv12"),
            required_features: wgpu::Features::TEXTURE_FORMAT_NV12,
            ..Default::default()
        }))
        .map_err(|err| PlatformError::Unsupported {
            what: format!("an NV12 device: {err}"),
        })?;
        Ok(GpuContext::new(
            adapter,
            device,
            queue,
            AdapterId {
                luid: None,
                vendor: 0,
            },
            None,
        ))
    }
}

impl GpuInterop for Nv12Gpu {
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        Self::open_context()
    }

    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        let texture = context.device().create_texture(&wgpu::TextureDescriptor {
            label: Some("jstream-core-test-encode-target"),
            size: wgpu::Extent3d {
                width: size.width(),
                height: size.height(),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::NV12,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Nv12,
            color: ColorInfo::default(),
            pts: MediaTime::zero(Timebase::MICROS),
        };
        Ok(GpuFrame::new(
            texture,
            info,
            Arc::new(CountSync(Arc::clone(&self.stages))),
        ))
    }
}

/// The fake codecs, whose encoders take GPU frames on any context. The fake encoder
/// takes frames of its configured format only, so one opened in NV12 fails its session
/// on a CPU RGBA frame.
struct GpuCodecs;

impl Codecs for GpuCodecs {
    fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
        FakeCodecs.list()
    }

    fn video_encoder(
        &self,
        config: &VideoEncoderConfig,
    ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
        FakeCodecs.video_encoder(config)
    }

    fn audio_encoder(
        &self,
        config: &AudioEncoderConfig,
    ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
        FakeCodecs.audio_encoder(config)
    }

    fn video_decoder(
        &self,
        config: &VideoDecoderConfig,
    ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
        FakeCodecs.video_decoder(config)
    }

    fn on_context(&self, _context: &GpuContext) -> Result<Option<Arc<dyn Codecs>>, PlatformError> {
        Ok(Some(Arc::new(FakeCodecs)))
    }
}

/// An output whose encoder takes GPU frames gets the program converted into the
/// platform's encode targets: each conversion stages a target, the encoder encodes
/// them, and nothing is read back to the CPU. (The conversion's values are checked in
/// `jstream-render`; lavapipe draws NV12 plane views wrongly, so they aren't here.)
#[test]
fn a_gpu_encoder_gets_nv12_encode_targets_and_no_readback() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    if let Err(err) = Nv12Gpu::open_context() {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the encode-target test: {err}"
        );
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let stages = Arc::new(AtomicU64::new(0));
    let gpu = Arc::new(Nv12Gpu {
        stages: Arc::clone(&stages),
    });
    let mut backends = backends(&clock, gpu, GpuMode::Deliver);
    backends.codecs = Arc::new(GpuCodecs);
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(gpu_draw())
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut encoded = false;
    while Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
        let stats = engine.output_stats().expect("running");
        if stats.video.encoded >= 3 && stages.load(Ordering::Relaxed) >= 3 {
            encoded = true;
            break;
        }
    }
    let stats = engine.output_stats().expect("running");
    assert!(
        encoded,
        "no encode target was converted and encoded: {stats:?}"
    );
    assert_eq!(stats.readbacks, 0, "a GPU-only program reads nothing back");
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
}

/// The fake codecs, whose encoders on any context take GPU frames and say they are
/// hardware ones, as AMF and NVENC are; off a context they are the fake
/// software encoder.
struct HardwareGpuCodecs;

/// The fake encoder, named as a hardware one.
struct HardwareEncoder {
    inner: Box<dyn VideoEncoder>,
    info: CodecInfo,
}

impl VideoEncoder for HardwareEncoder {
    fn info(&self) -> &CodecInfo {
        &self.info
    }

    fn can_accept(&self) -> bool {
        self.inner.can_accept()
    }

    fn encode(&mut self, frame: VideoSurface) -> Result<(), PlatformError> {
        self.inner.encode(frame)
    }

    fn poll(&mut self, out: &mut Vec<jstream_media::Packet>) -> Result<(), PlatformError> {
        self.inner.poll(out)
    }

    fn request_keyframe(&mut self) -> Result<(), PlatformError> {
        self.inner.request_keyframe()
    }

    fn finish(&mut self, out: &mut Vec<jstream_media::Packet>) -> Result<(), PlatformError> {
        self.inner.finish(out)
    }
}

/// [`HardwareGpuCodecs`] on a context.
struct OnContextCodecs;

impl Codecs for OnContextCodecs {
    fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
        FakeCodecs.list()
    }

    fn video_encoder(
        &self,
        config: &VideoEncoderConfig,
    ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
        let inner = FakeCodecs.video_encoder(config)?;
        let info = CodecInfo {
            name: "Fake hardware H.264 encoder (direct)".into(),
            hardware: true,
            ..inner.info().clone()
        };
        Ok(Box::new(HardwareEncoder { inner, info }))
    }

    fn audio_encoder(
        &self,
        config: &AudioEncoderConfig,
    ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
        FakeCodecs.audio_encoder(config)
    }

    fn video_decoder(
        &self,
        config: &VideoDecoderConfig,
    ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
        FakeCodecs.video_decoder(config)
    }
}

impl Codecs for HardwareGpuCodecs {
    fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
        FakeCodecs.list()
    }

    fn video_encoder(
        &self,
        config: &VideoEncoderConfig,
    ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
        FakeCodecs.video_encoder(config)
    }

    fn audio_encoder(
        &self,
        config: &AudioEncoderConfig,
    ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
        FakeCodecs.audio_encoder(config)
    }

    fn video_decoder(
        &self,
        config: &VideoDecoderConfig,
    ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
        FakeCodecs.video_decoder(config)
    }

    fn on_context(&self, _context: &GpuContext) -> Result<Option<Arc<dyn Codecs>>, PlatformError> {
        Ok(Some(Arc::new(OnContextCodecs)))
    }
}

/// A canvas preview of the program, which the program stage draws, encodes from the
/// stage's encode targets when a hardware encoder takes GPU frames on its context, as an
/// output's does: each picture is converted into a target and staged for the encoder,
/// with no readback and no CPU copy (#1831). `profile.get` names that encoder.
#[test]
fn a_staged_preview_encodes_from_gpu_encode_targets() {
    use jstream_protocol::{PreviewCodec, ProfileStream, Query, QueryResult};

    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    if let Err(err) = Nv12Gpu::open_context() {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the preview encode-target test: {err}"
        );
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let stages = Arc::new(AtomicU64::new(0));
    let gpu = Arc::new(Nv12Gpu {
        stages: Arc::clone(&stages),
    });
    let mut backends = backends(&clock, gpu, GpuMode::Deliver);
    backends.codecs = Arc::new(HardwareGpuCodecs);
    let engine = Engine::new()
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(gpu_draw())
        // A preview thread that drew would fail the stream.
        .with_preview_draw(Arc::new(|| Err("the preview thread drew".to_owned())));
    let control = connected(&engine);
    let mut frames = control.binary();
    block_on(control.call(super::preview::subscribe(
        1,
        Some(30),
        vec![PreviewCodec::H264],
    )))
    .expect("preview.subscribe");
    let ticking = Arc::new(());
    let pump = {
        let alive = Arc::downgrade(&ticking);
        let clock = clock.clone();
        thread::spawn(move || {
            while alive.upgrade().is_some() {
                clock.advance(33_333);
                thread::sleep(Duration::from_millis(10));
            }
        })
    };
    // The first picture waits for the program stage to open on the adapter, as the
    // other tests here wait for their first output; the next ones come a frame apart.
    for n in 0..3 {
        let picture = if n == 0 {
            super::preview::frame_within(&mut frames, Duration::from_secs(60))
        } else {
            super::preview::frame(&mut frames)
        };
        assert!(!picture.header.end, "the stream ended: {picture:?}");
        assert_eq!(picture.header.codec, Some(PreviewCodec::H264));
    }
    assert!(
        stages.load(Ordering::Relaxed) >= 3,
        "the preview's pictures were not staged as encode targets"
    );
    let profile = match super::query(
        &control,
        Query::ProfileGet {
            seconds: Some(60),
            top: None,
        },
    )
    .expect("profile.get")
    {
        QueryResult::ProfileGet { profile } => profile,
        other => panic!("not a profile: {other:?}"),
    };
    let stream = profile
        .streams
        .iter()
        .find(|stream| matches!(stream.stream, ProfileStream::Preview { .. }))
        .unwrap_or_else(|| panic!("no preview stream: {:?}", profile.streams));
    assert!(stream.hardware, "not on hardware: {stream:?}");
    assert_eq!(stream.encoder, "Fake hardware H.264 encoder (direct)");
    drop(ticking);
    pump.join().expect("pump");
}

/// GPU interop on the software device whose encode targets are two-plane frames
/// (`GpuFrame::planar`): an `R8Unorm` Y texture and a half-size `Rg8Unorm` CbCr texture
/// with one hold, as on a backend with no NV12 texture format (wgpu's Metal backend).
/// It keeps the context and every target's two textures (not the frame, whose holds the
/// ring counts), so a test can read them back.
#[derive(Default)]
struct PlanarGpu {
    stages: Arc<AtomicU64>,
    /// The context it opened, and each target's Y and CbCr textures with the number of
    /// its last stage.
    made: Mutex<(Option<GpuContext>, Vec<PlanarTarget>)>,
}

/// A target [`PlanarGpu`] made: its Y and CbCr textures, and the number of its last
/// stage among all targets' (0 before its first).
type PlanarTarget = (wgpu::Texture, wgpu::Texture, Arc<AtomicU64>);

/// A hold counting its stages into a total, and keeping the number of its last.
#[derive(Debug)]
struct PlaneSync {
    total: Arc<AtomicU64>,
    own: Arc<AtomicU64>,
}

impl FrameSync for PlaneSync {
    fn stage(&self, _queue: &wgpu::Queue) -> Result<(), PlatformError> {
        let at = self.total.fetch_add(1, Ordering::Relaxed) + 1;
        self.own.store(at, Ordering::Relaxed);
        Ok(())
    }
}

impl GpuInterop for PlanarGpu {
    fn open_device(&self) -> Result<GpuContext, PlatformError> {
        let context = SoftwareGpu.open_device()?;
        self.made.lock().unwrap_or_else(PoisonError::into_inner).0 = Some(context.clone());
        Ok(context)
    }

    fn encode_target(
        &self,
        context: &GpuContext,
        size: FrameSize,
    ) -> Result<GpuFrame, PlatformError> {
        let plane = |label, format, width, height| {
            context.device().create_texture(&wgpu::TextureDescriptor {
                label: Some(label),
                size: wgpu::Extent3d {
                    width,
                    height,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                view_formats: &[],
            })
        };
        let (width, height) = (size.width(), size.height());
        let y = plane(
            "jstream-core-test-y",
            wgpu::TextureFormat::R8Unorm,
            width,
            height,
        );
        let uv = plane(
            "jstream-core-test-uv",
            wgpu::TextureFormat::Rg8Unorm,
            width / 2,
            height / 2,
        );
        let info = VideoFrameInfo {
            size,
            format: PixelFormat::Nv12,
            color: ColorInfo::default(),
            pts: MediaTime::zero(Timebase::MICROS),
        };
        let own = Arc::new(AtomicU64::new(0));
        let sync = Arc::new(PlaneSync {
            total: Arc::clone(&self.stages),
            own: Arc::clone(&own),
        });
        self.made
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .1
            .push((y.clone(), uv.clone(), own));
        Ok(GpuFrame::planar(y, uv, info, sync))
    }
}

/// The texel at `(x, y)` of a one-mip `texture` of `texel` bytes a texel, copied back on
/// `context`'s queue.
fn read_texel(
    context: &GpuContext,
    texture: &wgpu::Texture,
    texel: u32,
    x: u32,
    y: u32,
) -> Vec<u8> {
    let device = context.device();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("jstream-core-test-texel"),
        size: u64::from(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor::default());
    encoder.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture,
            mip_level: 0,
            origin: wgpu::Origin3d { x, y, z: 0 },
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: 1,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    {
        let _submitting = context.submit_lock().lock();
        context.queue().submit([encoder.finish()]);
    }
    let (send, recv) = std::sync::mpsc::channel();
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, move |result| {
            let _ = send.send(result);
        });
    device
        .poll(wgpu::PollType::wait_indefinitely())
        .expect("poll");
    recv.recv_timeout(Duration::from_secs(30))
        .expect("the map finishes")
        .expect("the map succeeds");
    buffer.slice(..).get_mapped_range().expect("mapped")[..texel as usize].to_vec()
}

/// An output whose encoder takes GPU frames, on a platform whose encode targets are
/// two-plane frames (`GpuFrame::planar`), gets the program converted into them as into
/// native NV12 ones: each conversion stages the target's one hold, the encoder encodes
/// them, nothing is read back, and the Y and CbCr textures of the target written last
/// hold the program's red in BT.709 limited range.
#[test]
fn a_gpu_encoder_gets_planar_encode_targets_written() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let gpu = Arc::new(PlanarGpu::default());
    let mut backends = backends(
        &clock,
        Arc::clone(&gpu) as Arc<dyn GpuInterop>,
        GpuMode::Deliver,
    );
    backends.codecs = Arc::new(GpuCodecs);
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(gpu_draw())
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    let deadline = Instant::now() + Duration::from_secs(20);
    let mut encoded = false;
    while Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
        let stats = engine.output_stats().expect("running");
        // A few ticks past the capture's first frames, so the last one converted shows
        // the capture.
        if stats.video.encoded >= 3
            && stats.gpu_captures >= 3
            && gpu.stages.load(Ordering::Relaxed) >= 6
        {
            encoded = true;
            break;
        }
    }
    let stats = engine.output_stats().expect("running");
    assert!(
        encoded,
        "no planar encode target was converted and encoded: {stats:?}"
    );
    assert_eq!(stats.readbacks, 0, "a GPU-only program reads nothing back");
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());

    // The target written last holds the program's red, read from its two textures. (The
    // first ticks' may hold black, drawn before the capture's first frame.)
    let made = gpu.made.lock().unwrap_or_else(PoisonError::into_inner);
    let context = made.0.as_ref().expect("the context was opened");
    let (y, uv, _) = made
        .1
        .iter()
        .max_by_key(|(_, _, staged)| staged.load(Ordering::Relaxed))
        .expect("a target was made");
    let (w, h) = (y.width(), y.height());
    for (x, row) in [(0, 0), (w / 2, h / 2), (w - 2, h - 2)] {
        let luma = read_texel(context, y, 1, x, row)[0];
        let chroma = read_texel(context, uv, 2, x / 2, row / 2);
        assert!(
            is_red(limited_to_rgb(luma, chroma[0], chroma[1])),
            "({x}, {row}) of the last target holds Y {luma}, CbCr {chroma:?}, not red"
        );
    }
}

/// A GPU that has not finished the conversions of two earlier ticks gets no more of
/// them: the render thread stages no encode target while it is behind,
/// counts each tick's frame as dropped for the session, and converts again once the
/// GPU has caught up. Before, it went on submitting a frame a tick, so on a GPU slower
/// than the frame rate the queue grew without end and the encoder's frames came later
/// and later.
#[test]
fn a_gpu_that_is_behind_is_handed_no_more_encode_targets() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    if let Err(err) = Nv12Gpu::open_context() {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the frames-in-flight test: {err}"
        );
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let stages = Arc::new(AtomicU64::new(0));
    let gpu = Arc::new(Nv12Gpu {
        stages: Arc::clone(&stages),
    });
    let mut backends = backends(&clock, gpu, GpuMode::Deliver);
    backends.codecs = Arc::new(GpuCodecs);
    let flights = EncodeFlights::default();
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(gpu_draw_flying(flights.clone()))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    let mut events = control.events();
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let staged = || stages.load(Ordering::Relaxed);
    // Ticks until `done`, or 20 s.
    let run_until = |done: &dyn Fn() -> bool| {
        let deadline = Instant::now() + Duration::from_secs(20);
        while Instant::now() < deadline && !done() {
            clock.advance(50_000);
            thread::sleep(Duration::from_millis(20));
        }
        done()
    };
    let mut encode_drops = || {
        engine.emit_stats_tick();
        drain(&mut events)
            .into_iter()
            .filter_map(|event| match event {
                Event::StatsTick { drops, .. } => Some(drops.encode_frames),
                _ => None,
            })
            .next_back()
            .unwrap_or_default()
    };
    assert!(run_until(&|| staged() >= 3), "no encode target was staged");
    // A software GPU slower than the fake clock's ticks may really be behind for some
    // of them, so what it dropped so far is only where the count starts.
    let before = encode_drops();

    // Two ticks' conversions that never come back: the GPU is behind.
    flights
        .counter()
        .fetch_add(FRAMES_IN_FLIGHT, Ordering::AcqRel);
    // The tick under way when the count rose may still stage its target.
    thread::sleep(Duration::from_millis(200));
    let held = staged();
    for _ in 0..20 {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(
        staged(),
        held,
        "a target was staged while the GPU was behind"
    );
    assert!(
        encode_drops() >= before + 10,
        "the ticks the session missed were not counted"
    );

    // The GPU catches up, and the frames flow again.
    flights
        .counter()
        .fetch_sub(FRAMES_IN_FLIGHT, Ordering::AcqRel);
    assert!(
        run_until(&|| staged() >= held + 3),
        "no target was staged once the GPU had caught up"
    );
    block_on(control.call(output_call("yt", false))).expect("output.stop");
}

/// [`gpu_draw`], failing draws `from` to `to` (counted from 1) with a composite error.
fn flaky_draw(from: u64, to: u64, draws: Arc<AtomicU64>) -> OpenDraw {
    Arc::new(move |context: Option<&GpuContext>| {
        let mut inner = (gpu_draw())(context)?;
        let draws = Arc::clone(&draws);
        let draw: DrawFn = Box::new(
            move |shot, scenes, live, captures, frames, at, meter, warm| {
                let n = draws.fetch_add(1, Ordering::Relaxed) + 1;
                if (from..=to).contains(&n) {
                    return Err(DrawError::Failed("unsupported format".to_owned()));
                }
                inner(shot, scenes, live, captures, frames, at, meter, warm)
            },
        );
        Ok(draw)
    })
}

/// An output whose encoder takes the context's GPU frames can't follow a fallback, so
/// it rides out composite errors as an output did before the fallback existed: 20 in a
/// row (past the fallback's 10, short of the 31st that fails) leave it `active` on the
/// context, with no fallback, and encoding goes on after them (review B1 on #695).
#[test]
fn a_gpu_encoder_rides_out_errors_past_the_fallback_count() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    if let Err(err) = Nv12Gpu::open_context() {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the encode-target error test: {err}"
        );
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let gpu = Arc::new(Nv12Gpu {
        stages: Arc::new(AtomicU64::new(0)),
    });
    let mut backends = backends(&clock, gpu, GpuMode::Deliver);
    backends.codecs = Arc::new(GpuCodecs);
    let draws = Arc::new(AtomicU64::new(0));
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(flaky_draw(3, 22, Arc::clone(&draws)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");

    let mut errors_done = None;
    let past = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = draws.load(Ordering::Relaxed) > 22;
        errors_done = Some(now);
        done
    });
    let errors_done = errors_done.expect("read");
    assert!(past, "the errors never ran out: {errors_done:?}");
    let mut later = None;
    let encoded = tick_until(&clock, || {
        let now = engine.output_stats().expect("still running");
        let done = now.video.encoded >= errors_done.video.encoded + 3;
        later = Some(now);
        done
    });
    let later = later.expect("read");
    assert!(encoded, "encoding didn't go on: {later:?}");
    assert_eq!(later.gpu_fallbacks, 0, "no fallback with a GPU encoder");
    assert_eq!(later.readbacks, 0, "still on the GPU encode path");
    assert_eq!(output_state(&control, "yt"), OutputState::Active);
    block_on(control.call(output_call("yt", false))).expect("output.stop");
    assert!(engine.output_stats().is_none());
}

/// An output whose encoder takes the context's GPU frames can't follow the program off
/// the context, so a lost context device fails it at once instead of switching: the
/// compositor is never reopened (review B2/N10 on #695).
#[test]
fn a_gpu_encoder_fails_at_once_on_a_lost_context() {
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    if let Err(err) = Nv12Gpu::open_context() {
        let _ = writeln!(
            std::io::stderr(),
            "jstream-core: skipping the lost-context encode-target test: {err}"
        );
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let gpu = Arc::new(Nv12Gpu {
        stages: Arc::new(AtomicU64::new(0)),
    });
    let mut backends = backends(&clock, gpu, GpuMode::Deliver);
    backends.codecs = Arc::new(GpuCodecs);
    let opens = Arc::new(Mutex::new(Vec::new()));
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(losing_draw(1, 5, Arc::clone(&opens)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let failed = tick_until(&clock, || {
        output_state(&control, "yt") == OutputState::Failed && engine.output_stats().is_none()
    });
    assert!(
        failed,
        "the output did not fail: {:?}",
        engine.output_stats()
    );
    assert_eq!(
        *opens.lock().unwrap_or_else(PoisonError::into_inner),
        vec![true],
        "opened on the context only: no switch off it"
    );
}

/// The fake codecs, whose encoders take GPU frames on any context once `gpu` is set,
/// and only CPU frames before: so an output started first runs on the CPU path, where a
/// fallback can follow it.
struct LateGpuCodecs {
    gpu: Arc<AtomicBool>,
}

impl Codecs for LateGpuCodecs {
    fn list(&self) -> Result<Vec<CodecInfo>, PlatformError> {
        FakeCodecs.list()
    }

    fn video_encoder(
        &self,
        config: &VideoEncoderConfig,
    ) -> Result<Box<dyn VideoEncoder>, PlatformError> {
        FakeCodecs.video_encoder(config)
    }

    fn audio_encoder(
        &self,
        config: &AudioEncoderConfig,
    ) -> Result<Box<dyn AudioEncoder>, PlatformError> {
        FakeCodecs.audio_encoder(config)
    }

    fn video_decoder(
        &self,
        config: &VideoDecoderConfig,
    ) -> Result<Box<dyn VideoDecoder>, PlatformError> {
        FakeCodecs.video_decoder(config)
    }

    fn on_context(&self, _context: &GpuContext) -> Result<Option<Arc<dyn Codecs>>, PlatformError> {
        Ok(self
            .gpu
            .load(Ordering::Acquire)
            .then(|| Arc::new(FakeCodecs) as Arc<dyn Codecs>))
    }
}

/// After the render thread has fallen back off the context, an output whose codecs
/// could take the context's GPU frames opens its session on the CPU path instead: the
/// render thread has no encode targets to give it, and a GPU session would fail every
/// output on the stage, the running stream included (#699).
#[test]
fn an_output_started_after_a_gpu_fallback_reads_back_and_fails_nothing() {
    use jstream_protocol::{
        EncoderProfile, EncoderProfileId, OutputKind, RateControl, RecordContainer,
    };

    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let gpu_codecs = Arc::new(AtomicBool::new(false));
    let mut backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::Deliver);
    backends.codecs = Arc::new(LateGpuCodecs {
        gpu: Arc::clone(&gpu_codecs),
    });
    let opens = Arc::new(Mutex::new(Opens::default()));
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_draw(breaking_draw(Breaks::Context, Arc::clone(&opens)))
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    let dir = std::env::temp_dir().join(format!("jstream-core-699-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("a temp dir");
    let path = dir.join("show.mp4");
    // A recording on a profile of its own, so it opens a session rather than sharing
    // `yt`'s.
    let mut profile = EncoderProfile::DEFAULT;
    profile.video.rate_control = RateControl::Cbr { kbps: 6000 };
    batch(
        &control,
        Batch {
            edits: vec![
                Edit::OutputCreate {
                    output_id: OutputId::new("rec"),
                    kind: OutputKind::Record {
                        path: path.to_str().expect("a UTF-8 temp path").into(),
                        container: RecordContainer::Mp4,
                        folder: false,
                    },
                },
                Edit::EncoderCreate {
                    profile_id: EncoderProfileId::new("hq"),
                    name: "Recording".into(),
                    profile,
                },
                Edit::OutputSetEncoder {
                    output_id: OutputId::new("rec"),
                    profile_id: Some(EncoderProfileId::new("hq")),
                },
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("encoder edits");

    block_on(control.call(output_call("yt", true))).expect("yt start");
    let fell_back = tick_until(&clock, || {
        engine
            .output_stats()
            .is_some_and(|stats| stats.gpu_fallbacks == 1)
    });
    assert!(fell_back, "no fallback: {:?}", engine.output_stats());

    // From here a new session could take the context's GPU frames.
    gpu_codecs.store(true, Ordering::Release);
    block_on(control.call(output_call("rec", true))).expect("rec start");
    let rec = OutputId::new("rec");
    let before = engine.output_stats().expect("running").readbacks;
    let mut later = None;
    let encoded = tick_until(&clock, || {
        let now = engine.output_stats_of(&rec);
        let done = now
            .as_ref()
            .is_some_and(|stats| stats.video.encoded >= 3 && stats.readbacks >= before + 3);
        later = now;
        done
    });
    assert!(
        encoded,
        "the recording never encoded read-back frames: {later:?}"
    );
    assert_eq!(
        output_state(&control, "yt"),
        OutputState::Active,
        "the stream"
    );
    assert_eq!(
        output_state(&control, "rec"),
        OutputState::Active,
        "the recording"
    );
    assert_eq!(later.map(|stats| stats.gpu_fallbacks), Some(1));
    block_on(control.call(output_call("rec", false))).expect("rec stop");
    block_on(control.call(output_call("yt", false))).expect("yt stop");
    let _ = std::fs::remove_dir_all(&dir);
}

/// A display that captures solid green CPU frames, in BGRA.
struct GreenCapture {
    clock: FakeClock,
    size: FrameSize,
    /// How many captures were started.
    starts: Arc<AtomicU64>,
}

impl Capture for GreenCapture {
    fn targets(&self) -> Result<Vec<CaptureTargetInfo>, PlatformError> {
        FakeCapture::new(self.clock.clone(), self.size).targets()
    }

    fn start(&self, _target: &CaptureTarget) -> Result<Box<dyn CaptureStream>, PlatformError> {
        self.starts.fetch_add(1, Ordering::Relaxed);
        Ok(Box::new(GreenStream {
            clock: self.clock.clone(),
            size: self.size,
            last: None,
        }))
    }
}

struct GreenStream {
    clock: FakeClock,
    size: FrameSize,
    last: Option<MediaTime>,
}

impl CaptureStream for GreenStream {
    fn latest(&mut self) -> Result<Option<VideoSurface>, PlatformError> {
        let now = self.clock.now();
        if self.last == Some(now) {
            return Ok(None);
        }
        self.last = Some(now);
        let (width, height) = (self.size.width() as usize, self.size.height() as usize);
        let data = [0, 255, 0, 255].repeat(width * height);
        let info = VideoFrameInfo {
            size: self.size,
            format: PixelFormat::Bgra8,
            color: ColorInfo {
                range: ColorRange::Full,
                ..ColorInfo::default()
            },
            pts: now,
        };
        let frame =
            jstream_media::VideoFrame::new(info, vec![jstream_media::Plane::new(data, width * 4)])
                .expect("a green frame");
        Ok(Some(VideoSurface::Cpu(frame)))
    }

    fn stats(&self) -> CaptureStats {
        CaptureStats::default()
    }
}

/// #1184: `video.snapshot` draws a display the program shows, with no output running:
/// the snapshot thread captures it itself and waits for its first frame. It drew it as
/// nothing, with no captures at all. The capture keeps running between snapshots.
#[test]
fn a_snapshot_draws_a_display_capture() {
    use crate::snapshot::{decode_base64, decode_png};
    use jstream_protocol::{Query, QueryResult};
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let starts = Arc::new(AtomicU64::new(0));
    let mut backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::None);
    backends.capture = Arc::new(GreenCapture {
        clock: clock.clone(),
        size: FrameSize::new(64, 36).expect("size"),
        starts: Arc::clone(&starts),
    });
    let engine = Engine::new().with_backends(backends);
    let control = connected(&engine);
    batch(
        &control,
        Batch {
            edits: vec![
                create("main"),
                Edit::SourceCreate {
                    source_id: SourceId::new("screen"),
                    name: "Screen".into(),
                    kind: SourceKind::Builtin {
                        kind: "display".into(),
                    },
                    settings: Settings::default(),
                    duplicated_from: None,
                },
                add("main", "item", "screen"),
            ],
            expected_rev: None,
            idempotency_key: None,
            ends_gesture: None,
        },
    )
    .expect("a scene showing the display");
    block_on(control.call(switch_call("main"))).expect("scene.switch");
    // The display source opens on the sources thread, and the published shot names its
    // capture only from the plan after that: a snapshot before then draws without it,
    // as it would any source not open yet.
    assert!(
        super::audio::eventually(|| {
            let screen = SourceId::new("screen");
            engine
                .render_hub()
                .load()
                .shot()
                .captures()
                .iter()
                .any(|key| key.source.as_ref() == Some(&screen))
        }),
        "the published shot never named the display's capture"
    );

    let green = || {
        let result = super::query(&control, Query::VideoSnapshot).expect("video.snapshot");
        let QueryResult::VideoSnapshot { png, .. } = result else {
            panic!("not a snapshot: {result:?}");
        };
        let (width, height, rgba) = decode_png(&decode_base64(&png).expect("base64")).expect("png");
        let count = rgba
            .chunks_exact(4)
            .filter(|px| px[1] > 200 && px[0] < 40 && px[2] < 40)
            .count();
        // What the picture holds instead, for a failure message.
        let mut colours = std::collections::BTreeMap::<[u8; 4], usize>::new();
        for px in rgba.chunks_exact(4) {
            *colours.entry([px[0], px[1], px[2], px[3]]).or_default() += 1;
        }
        let mut colours: Vec<_> = colours.into_iter().collect();
        colours.sort_by_key(|entry| std::cmp::Reverse(entry.1));
        colours.truncate(6);
        (
            count,
            format!(
                "{width}x{height}, most common colours {colours:?}, {} capture start(s)",
                starts.load(Ordering::Relaxed)
            ),
        )
    };
    // The first snapshot waits for the capture's first frame rather than drawing none.
    let (count, seen) = green();
    assert!(
        count > 0,
        "the first snapshot did not draw the display: {seen}"
    );
    clock.advance(50_000);
    let (count, seen) = green();
    assert!(
        count > 0,
        "the second snapshot did not draw the display: {seen}"
    );
    assert_eq!(starts.load(Ordering::Relaxed), 1, "started once for both");
}

/// With a GPU context the snapshot thread shares with the program stage, a scene
/// `scene.warm` warms is drawn ahead there, and `studio.get` reports it ready once that
/// prime is drawn; `studio.warm_changed` says so.
#[test]
fn a_warmed_scene_is_ready_once_it_is_drawn_ahead_on_the_shared_device() {
    use jstream_protocol::{
        Action, Edit, Event, Query, QueryResult, SceneId, SourceId, SourceKind,
    };
    let _gpu = one_gpu_test_at_a_time();
    if !have_software_gpu() {
        return;
    }
    let clock = FakeClock::new(Timebase::MICROS);
    let backends = backends(&clock, Arc::new(SoftwareGpu), GpuMode::Deliver);
    let engine = Engine::new()
        .with_output(OutputId::new("yt"))
        .with_backends(backends)
        .with_open_timeout(GPU_OPEN_TIMEOUT)
        .with_publish(Box::new(RecordingPublish::new()));
    let control = connected(&engine);
    batch(
        &control,
        super::edits(vec![
            create("main"),
            create("b"),
            Edit::SourceCreate {
                source_id: SourceId::new("red"),
                name: "Red".into(),
                kind: SourceKind::Builtin {
                    kind: "color".into(),
                },
                settings: Default::default(),
                duplicated_from: None,
            },
            add("b", "red_item", "red"),
        ]),
    )
    .expect("scenes");
    block_on(control.call(output_call("yt", true))).expect("output.start");
    let mut events = control.events();
    block_on(control.call(jstream_protocol::Call::Action {
        action: Action::SceneWarm {
            scene_id: SceneId::new("b"),
        },
    }))
    .expect("scene.warm");
    let ready = || match super::query(&control, Query::StudioGet) {
        Ok(QueryResult::StudioGet { warm, .. }) => warm
            .iter()
            .any(|scene| scene.scene_id.as_str() == "b" && scene.ready),
        other => panic!("studio.get answered {other:?}"),
    };
    let deadline = Instant::now() + Duration::from_secs(60);
    while !ready() && Instant::now() < deadline {
        clock.advance(50_000);
        thread::sleep(Duration::from_millis(20));
    }
    assert!(ready(), "b was drawn ahead and is ready");
    let readied = drain(&mut events).into_iter().any(|event| {
        matches!(event, Event::StudioWarmChanged { warm }
            if warm.iter().any(|scene| scene.scene_id.as_str() == "b" && scene.ready))
    });
    assert!(readied, "studio.warm_changed said b is ready");
}
