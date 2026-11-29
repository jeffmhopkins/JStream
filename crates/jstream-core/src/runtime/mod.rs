//! The media pipeline behind `output.start`: capture, a composite of each video mix
//! the outputs show, encode, the audio mix, and publish or record. Each stage runs on the thread
//! [ARCH › Threads](../../../docs/ARCHITECTURE.md#threading) assigns.
//!
//! The control thread only starts and stops the pipeline. It does not hold the
//! collection lock across a GPU wait or a thread join (R-RT-002). A publish
//! failure is a channel message; the watcher that receives it settles `failed`. A
//! lost and regained publish link is one too, settled `reconnecting` and `active`.

mod captures;
mod devices;
mod gpu;
pub(crate) mod pass_guard;
mod pipeline;
mod publish;
mod render;
mod sink;
mod vcam;

pub(crate) use captures::Backends as CaptureBackends;
#[cfg(test)]
pub(crate) use captures::{RETRY_MS, start as start_capture};
pub(crate) use captures::{RenderCaptures, SizeChange, spawn as spawn_captures};
pub(crate) use captures::{format_fps, pixel_format_name, readable as readable_format};
pub(crate) use devices::SharedVideoDevices;
pub(crate) use gpu::SharedGpu;
pub(crate) use pass_guard::{PassGuard, SlowPass};
pub use pipeline::OutputStats;
pub(crate) use pipeline::{DeviceLoss, GpuEvent};
#[cfg(test)]
pub(crate) use pipeline::{DrawError, DrawFn, STOP_DRAIN, gpu_draw, open_capture};
#[cfg(test)]
pub(crate) use pipeline::{
    DrawHook, EncodeFlights, FRAMES_IN_FLIGHT, MixFrame, gpu_draw_flying, gpu_draw_with,
};
pub(crate) use pipeline::{
    EncodeKey, Encoders, Gate, MediaHost, MixKey, OpenDraw, OutputEncode, Pending, PipelineEvent,
    Program, Release, Running, StartError, cpu_draw, frame_budget, frame_period, launch,
    launch_program, launch_vcam, on_frame_grid, output_size, parts_from,
};
pub(crate) use pipeline::{GpuClaim, PictureOutput, picture_queue};
#[cfg(test)]
pub(crate) use publish::tests::serve as serve_rtmp;
pub use publish::{
    LinkState, LivePublish, OpenPublish, PublishError, RecordingPublish, RtmpPublish, connect_rtmp,
};
pub(crate) use render::{
    Collector, Garbage, RenderHub, RenderReader, RenderSnapshot, SceneShots, WarmModels, WarmStills,
};
pub(crate) use sink::Destination;
pub(crate) use vcam::VcamOut;
