//! The receiver against a sender this test makes, as Spout's protocol describes one: a
//! shared D3D11 texture, its name in `SpoutSenderNames`, its info block, and optionally
//! its access mutex and frame counter. Needs a DX12 GPU (platform test, `hw-tests`).
//!
//! The sender adds its own uniquely named entry to the list, and takes it off again when
//! it drops, so a real Spout sender running beside the test keeps its own.

use std::time::{Duration, Instant};

use jstream_platform::media::PixelFormat;
use jstream_platform::{
    Capture, CaptureOptions, CaptureStream, CaptureTarget, GpuFrame, GpuInterop,
};
use jstream_platform::{GpuContext, PlatformError, VideoSurface};
use windows::Win32::Foundation::{HANDLE, HMODULE, INVALID_HANDLE_VALUE};
use windows::Win32::Graphics::Direct3D::D3D_DRIVER_TYPE_HARDWARE;
use windows::Win32::Graphics::Direct3D11::{
    D3D11_BIND_RENDER_TARGET, D3D11_BIND_SHADER_RESOURCE, D3D11_CREATE_DEVICE_BGRA_SUPPORT,
    D3D11_RESOURCE_MISC_SHARED, D3D11_SDK_VERSION, D3D11_TEXTURE2D_DESC, D3D11_USAGE_DEFAULT,
    D3D11CreateDevice, ID3D11Device, ID3D11DeviceContext, ID3D11RenderTargetView, ID3D11Texture2D,
};
use windows::Win32::Graphics::Dxgi::Common::{
    DXGI_FORMAT, DXGI_FORMAT_B8G8R8A8_UNORM, DXGI_FORMAT_R8G8B8A8_UNORM,
    DXGI_FORMAT_R16G16B16A16_FLOAT, DXGI_SAMPLE_DESC,
};
use windows::Win32::Graphics::Dxgi::IDXGIResource;
use windows::Win32::System::Memory::{
    CreateFileMappingW, FILE_MAP_ALL_ACCESS, MEMORY_MAPPED_VIEW_ADDRESS, MapViewOfFile,
    PAGE_READWRITE, UnmapViewOfFile,
};
use windows::Win32::System::Threading::{
    CreateMutexW, CreateSemaphoreW, ReleaseMutex, ReleaseSemaphore, WaitForSingleObject,
};
use windows::core::{HSTRING, Interface};

use super::super::{NAME_SLOT, sender_id};
use super::{Handle, senders};
use crate::{WgcCapture, WindowsGpu};

/// The list's slots this test makes room for when it creates the list: Spout's default.
const SLOTS: usize = 64;

/// A writable named mapping.
struct Writable {
    handle: Handle,
    view: MEMORY_MAPPED_VIEW_ADDRESS,
    len: usize,
}

impl Writable {
    fn create(name: &str, len: usize) -> Self {
        // SAFETY: plain call; a page-file-backed section of `len` bytes (or the existing
        // one of that name).
        let handle = unsafe {
            CreateFileMappingW(
                INVALID_HANDLE_VALUE,
                None,
                PAGE_READWRITE,
                0,
                u32::try_from(len).expect("small"),
                &HSTRING::from(name),
            )
        }
        .expect("CreateFileMappingW");
        let handle = Handle(handle);
        // SAFETY: a live section handle; `len` bytes are mapped.
        let view = unsafe { MapViewOfFile(handle.0, FILE_MAP_ALL_ACCESS, 0, 0, len) };
        assert!(!view.Value.is_null(), "MapViewOfFile");
        Self { handle, view, len }
    }

    fn bytes(&mut self) -> &mut [u8] {
        // SAFETY: `len` bytes mapped read-write until `self` drops.
        unsafe { std::slice::from_raw_parts_mut(self.view.Value.cast::<u8>(), self.len) }
    }
}

impl Drop for Writable {
    fn drop(&mut self) {
        // SAFETY: unmapped once; the handle closes after.
        unsafe {
            let _ = UnmapViewOfFile(self.view);
        }
        let _ = &self.handle;
    }
}

/// A named mutex this test creates, taken and released around each write.
fn mutex(name: &str, owned: bool) -> Handle {
    // SAFETY: plain call.
    Handle(unsafe { CreateMutexW(None, owned, &HSTRING::from(name)) }.expect("CreateMutexW"))
}

fn locked<T>(mutex: &Handle, f: impl FnOnce() -> T) -> T {
    // SAFETY: plain calls on a live mutex this thread then owns.
    unsafe { WaitForSingleObject(mutex.0, 1000) };
    let out = f();
    // SAFETY: as above.
    unsafe { ReleaseMutex(mutex.0) }.expect("ReleaseMutex");
    out
}

/// A Spout sender, made by hand.
struct TestSender {
    name: String,
    device: ID3D11Device,
    context: ID3D11DeviceContext,
    texture: Option<ID3D11Texture2D>,
    list: Writable,
    list_mutex: Handle,
    info: Option<Writable>,
    info_mutex: Handle,
}

impl TestSender {
    fn new(tag: &str) -> Self {
        let name = format!("jstream-test-{tag}-{}", std::process::id());
        let (mut device, mut context) = (None, None);
        // SAFETY: valid out-pointers; the default hardware adapter.
        unsafe {
            D3D11CreateDevice(
                None,
                D3D_DRIVER_TYPE_HARDWARE,
                HMODULE::default(),
                D3D11_CREATE_DEVICE_BGRA_SUPPORT,
                None,
                D3D11_SDK_VERSION,
                Some(&mut device),
                None,
                Some(&mut context),
            )
        }
        .expect("D3D11CreateDevice");
        let mut list = Writable::create("SpoutSenderNames", SLOTS * NAME_SLOT);
        let list_mutex = mutex("SpoutSenderNames_mutex", false);
        locked(&list_mutex, || {
            let bytes = list.bytes();
            let free = (0..bytes.len() / NAME_SLOT)
                .find(|i| bytes[i * NAME_SLOT] == 0)
                .expect("a free slot");
            bytes[free * NAME_SLOT..free * NAME_SLOT + name.len()].copy_from_slice(name.as_bytes());
            bytes[free * NAME_SLOT + name.len()] = 0;
        });
        let info_mutex = mutex(&format!("{name}_mutex"), false);
        let info = Writable::create(&name, 280);
        Self {
            name,
            device: device.expect("device"),
            context: context.expect("context"),
            texture: None,
            list,
            list_mutex,
            info: Some(info),
            info_mutex,
        }
    }

    fn target(&self) -> CaptureTarget {
        CaptureTarget::Spout(sender_id(&self.name))
    }

    /// Makes a new `width` x `height` texture of `format`, cleared to `rgba`, and
    /// publishes its handle, as a sender that starts or resizes does.
    fn share(&mut self, (width, height): (u32, u32), format: DXGI_FORMAT, rgba: [f32; 4]) {
        let desc = D3D11_TEXTURE2D_DESC {
            Width: width,
            Height: height,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: DXGI_SAMPLE_DESC {
                Count: 1,
                Quality: 0,
            },
            Usage: D3D11_USAGE_DEFAULT,
            BindFlags: (D3D11_BIND_RENDER_TARGET.0 | D3D11_BIND_SHADER_RESOURCE.0) as u32,
            CPUAccessFlags: 0,
            MiscFlags: D3D11_RESOURCE_MISC_SHARED.0 as u32,
        };
        let mut texture = None;
        // SAFETY: valid descriptor and out-pointers.
        unsafe { self.device.CreateTexture2D(&desc, None, Some(&mut texture)) }
            .expect("CreateTexture2D");
        let texture: ID3D11Texture2D = texture.expect("texture");
        let mut rtv: Option<ID3D11RenderTargetView> = None;
        // SAFETY: as above.
        unsafe {
            self.device
                .CreateRenderTargetView(&texture, None, Some(&mut rtv))
        }
        .expect("CreateRenderTargetView");
        // SAFETY: live objects of this device.
        unsafe {
            self.context
                .ClearRenderTargetView(&rtv.expect("rtv"), &rgba);
            self.context.Flush();
        }
        // SAFETY: plain COM call on a texture created shared.
        let handle: HANDLE = unsafe {
            texture
                .cast::<IDXGIResource>()
                .expect("IDXGIResource")
                .GetSharedHandle()
        }
        .expect("GetSharedHandle");
        let mut head = [0u8; 20];
        // A legacy handle fits 32 bits; Spout stores its low 32.
        let words = [
            handle.0 as usize as u32,
            width,
            height,
            format.0.cast_unsigned(),
            0,
        ];
        for (i, w) in words.iter().enumerate() {
            head[i * 4..i * 4 + 4].copy_from_slice(&w.to_le_bytes());
        }
        let info = self.info.as_mut().expect("open");
        locked(&self.info_mutex, || {
            info.bytes()[..20].copy_from_slice(&head)
        });
        self.texture = Some(texture);
    }

    /// Closes the sender's info block, as a sender that exits does.
    fn close(&mut self) {
        self.info = None;
    }
}

impl Drop for TestSender {
    fn drop(&mut self) {
        let name = self.name.as_bytes().to_vec();
        let list = &mut self.list;
        locked(&self.list_mutex, || {
            let bytes = list.bytes();
            let slots = bytes.len() / NAME_SLOT;
            let Some(at) = (0..slots).find(|i| {
                let slot = &bytes[i * NAME_SLOT..(i + 1) * NAME_SLOT];
                slot.starts_with(&name) && slot[name.len()] == 0
            }) else {
                return;
            };
            bytes.copy_within((at + 1) * NAME_SLOT.., at * NAME_SLOT);
            let last = bytes.len() - NAME_SLOT;
            bytes[last..].fill(0);
        });
    }
}

/// The next GPU frame within two seconds.
fn next_frame(stream: &mut dyn CaptureStream) -> GpuFrame {
    let start = Instant::now();
    loop {
        match stream.latest().expect("receiving") {
            Some(VideoSurface::Gpu(frame)) => return frame,
            Some(VideoSurface::Cpu(_)) => panic!("a CPU frame on the GPU path"),
            Some(_) => panic!("another kind of surface"),
            None => {}
        }
        assert!(start.elapsed() < Duration::from_secs(2), "no frame in 2 s");
        std::thread::sleep(Duration::from_millis(5));
    }
}

/// The texture format of the first frame of a second stream of `sender`, started with
/// `premultiplied` as given; its first texel is the sender's.
fn frame_format(
    ctx: &GpuContext,
    capture: &WgcCapture,
    sender: &TestSender,
    premultiplied: bool,
) -> wgpu::TextureFormat {
    let options = CaptureOptions::default().with_premultiplied(premultiplied);
    let mut stream = capture
        .start_with(&sender.target(), &options)
        .expect("start");
    let frame = next_frame(stream.as_mut());
    assert_eq!(first_texel(ctx, &frame), [0x20, 0x40, 0x80, 0x60]);
    frame.texture().format()
}

/// The first texel of `frame`, read back through `ctx` as render would stage it.
fn first_texel(ctx: &GpuContext, frame: &GpuFrame) -> [u8; 4] {
    let device = ctx.device();
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("spout readback"),
        size: 256,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut enc = device.create_command_encoder(&Default::default());
    enc.copy_texture_to_buffer(
        wgpu::TexelCopyTextureInfo {
            texture: frame.texture(),
            mip_level: 0,
            origin: wgpu::Origin3d::ZERO,
            aspect: wgpu::TextureAspect::All,
        },
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(256),
                rows_per_image: Some(1),
            },
        },
        wgpu::Extent3d {
            width: 64,
            height: 1,
            depth_or_array_layers: 1,
        },
    );
    enc.transition_resources(
        std::iter::empty(),
        std::iter::once(wgpu::TextureTransition {
            texture: frame.texture(),
            selector: None,
            state: wgpu::TextureUses::PRESENT,
        }),
    );
    frame.stage(ctx.queue()).expect("stage");
    ctx.queue().submit([enc.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.expect("map"));
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: Some(Duration::from_secs(5)),
        })
        .expect("the readback completes");
    let bytes = buffer
        .slice(..)
        .get_mapped_range()
        .expect("mapped")
        .to_vec();
    buffer.unmap();
    [bytes[0], bytes[1], bytes[2], bytes[3]]
}

/// 0x80 / 255 and friends, which a UNORM clear writes exactly.
const fn unorm(v: u8) -> f32 {
    v as f32 / 255.0
}

/// A sender is listed with its size, received on the GPU with its pixels and alpha, found
/// again at a new size and layout when it makes a new texture, and lost when it closes.
#[test]
#[ignore = "needs a DX12 GPU"]
fn receives_a_sender_through_a_resize_until_it_closes() {
    let gpu = WindowsGpu::new();
    let ctx = gpu.open_device().expect("open the media adapter's device");
    let capture = WgcCapture::on_gpu(&ctx).expect("our context");
    let mut sender = TestSender::new("resize");
    sender.share(
        (128, 72),
        DXGI_FORMAT_B8G8R8A8_UNORM,
        [unorm(0x80), unorm(0x40), unorm(0x20), unorm(0x60)],
    );

    let listed = senders().expect("list");
    let me = listed
        .iter()
        .find(|s| s.name == sender.name)
        .expect("the sender is listed");
    assert_eq!(me.size.map(|s| (s.width(), s.height())), Some((128, 72)));
    let targets = capture.targets().expect("targets");
    assert!(targets.iter().any(|t| t.target == sender.target()));

    let mut stream = capture.start(&sender.target()).expect("start");
    let frame = next_frame(stream.as_mut());
    assert_eq!(frame.info().format, PixelFormat::Bgra8);
    assert_eq!(
        (frame.info().size.width(), frame.info().size.height()),
        (128, 72)
    );
    // B, G, R, A, as shared: the alpha is the sender's.
    assert_eq!(first_texel(&ctx, &frame), [0x20, 0x40, 0x80, 0x60]);
    drop(frame);
    assert_eq!(
        frame_format(&ctx, &capture, &sender, false),
        wgpu::TextureFormat::Bgra8UnormSrgb
    );
    // Read as premultiplied, the same texels arrive as `Unorm`, which
    // `import_premultiplied` samples.
    assert_eq!(
        frame_format(&ctx, &capture, &sender, true),
        wgpu::TextureFormat::Bgra8Unorm
    );

    sender.share(
        (160, 90),
        DXGI_FORMAT_R8G8B8A8_UNORM,
        [unorm(0x10), unorm(0x20), unorm(0x30), unorm(0xff)],
    );
    let start = Instant::now();
    let frame = loop {
        let frame = next_frame(stream.as_mut());
        if frame.info().size.width() == 160 {
            break frame;
        }
        assert!(start.elapsed() < Duration::from_secs(2), "no resized frame");
    };
    assert_eq!(frame.info().format, PixelFormat::Rgba8);
    assert_eq!(frame.info().size.height(), 90);
    assert_eq!(first_texel(&ctx, &frame), [0x10, 0x20, 0x30, 0xff]);
    drop(frame);
    assert!(stream.stats().frames_captured >= 2);

    sender.close();
    let start = Instant::now();
    loop {
        match stream.latest() {
            Err(PlatformError::DeviceLost { .. }) => break,
            Err(e) => panic!("{e}"),
            Ok(_) => {}
        }
        assert!(
            start.elapsed() < Duration::from_secs(2),
            "the close isn't seen"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
    drop(stream);
    // Gone now, so not found, and its list entry, still there, is left out.
    assert!(matches!(
        capture.start(&sender.target()),
        Err(PlatformError::NotFound { .. })
    ));
    assert!(
        senders()
            .expect("list")
            .iter()
            .all(|s| s.name != sender.name)
    );
}

/// A sender with a frame counter is copied only when the count moves, and one holding its
/// access mutex isn't copied until it lets go.
#[test]
#[ignore = "needs a DX12 GPU"]
fn waits_for_new_frames_and_the_senders_lock() {
    let gpu = WindowsGpu::new();
    let ctx = gpu.open_device().expect("open the media adapter's device");
    let capture = WgcCapture::on_gpu(&ctx).expect("our context");
    let mut sender = TestSender::new("count");
    // Spout's counter starts at 1, and the sender adds one for each frame. A receiver
    // reads one less (it takes one to read the count), so 0 until the first frame: a
    // sender that doesn't count, which is copied on every poll, as Spout's receivers do.
    // SAFETY: plain call.
    let semaphore = Handle(
        unsafe {
            CreateSemaphoreW(
                None,
                1,
                i32::MAX,
                &HSTRING::from(format!("{}_Count_Semaphore", sender.name)),
            )
        }
        .expect("CreateSemaphoreW"),
    );
    sender.share((64, 64), DXGI_FORMAT_B8G8R8A8_UNORM, [0.0, 0.0, 0.0, 1.0]);
    // The sender's first frame: the count the receiver reads is 1 from here.
    // SAFETY: plain call on a live semaphore.
    unsafe { ReleaseSemaphore(semaphore.0, 1, None) }.expect("ReleaseSemaphore");
    let mut stream = capture.start(&sender.target()).expect("start");
    drop(next_frame(stream.as_mut()));
    std::thread::sleep(Duration::from_millis(200));
    let still = stream.stats().frames_captured;
    assert_eq!(still, 1, "copied while the count stood still");
    // SAFETY: plain call on a live semaphore.
    unsafe { ReleaseSemaphore(semaphore.0, 1, None) }.expect("ReleaseSemaphore");
    drop(next_frame(stream.as_mut()));
    assert_eq!(stream.stats().frames_captured, 2);

    // Held by this thread: the receiver waits and skips its polls.
    let access = mutex(&format!("{}_SpoutAccessMutex", sender.name), true);
    // The receiver opened the mutex with the texture: open it again by sharing anew.
    sender.share((64, 64), DXGI_FORMAT_B8G8R8A8_UNORM, [0.0, 0.0, 0.0, 1.0]);
    // SAFETY: plain call on a live semaphore.
    unsafe { ReleaseSemaphore(semaphore.0, 1, None) }.expect("ReleaseSemaphore");
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(
        stream.stats().frames_captured,
        2,
        "copied while the sender held its lock"
    );
    // SAFETY: this thread owns it.
    unsafe { ReleaseMutex(access.0) }.expect("ReleaseMutex");
    drop(next_frame(stream.as_mut()));
    assert_eq!(stream.stats().frames_captured, 3);
}

/// A texture format the receiver doesn't take fails the stream with `Unsupported`, and a
/// name no sender has is `NotFound`.
#[test]
#[ignore = "needs a DX12 GPU"]
fn refuses_a_float_texture_and_a_missing_sender() {
    let gpu = WindowsGpu::new();
    let ctx = gpu.open_device().expect("open the media adapter's device");
    let capture = WgcCapture::on_gpu(&ctx).expect("our context");
    let missing = CaptureTarget::Spout(sender_id("jstream-test-nobody"));
    assert!(matches!(
        capture.start(&missing),
        Err(PlatformError::NotFound { .. })
    ));
    assert!(matches!(
        WgcCapture::new().start(&missing),
        Err(PlatformError::Unsupported { .. })
    ));
    let mut sender = TestSender::new("float");
    sender.share((64, 64), DXGI_FORMAT_R16G16B16A16_FLOAT, [0.5; 4]);
    let mut stream = capture.start(&sender.target()).expect("start");
    let start = Instant::now();
    loop {
        match stream.latest() {
            Err(PlatformError::Unsupported { what }) => {
                assert!(what.contains("DXGI_FORMAT 10"), "{what}");
                break;
            }
            Err(e) => panic!("{e}"),
            Ok(Some(_)) => panic!("a float texture was received"),
            Ok(None) => {}
        }
        assert!(start.elapsed() < Duration::from_secs(2), "not refused");
        std::thread::sleep(Duration::from_millis(5));
    }
}
