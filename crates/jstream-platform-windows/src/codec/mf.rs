//! Media Foundation plumbing shared by the codecs: starting MF, finding MFTs, and moving
//! bytes in and out of `IMFSample`s.

use std::mem::ManuallyDrop;

use jstream_platform::PlatformError;
use windows::Win32::Media::MediaFoundation::{
    IMFActivate, IMFAttributes, IMFMediaType, IMFSample, IMFTransform,
    MF_E_TRANSFORM_NEED_MORE_INPUT, MF_E_TRANSFORM_STREAM_CHANGE, MF_VERSION, MFCreateAttributes,
    MFCreateMemoryBuffer, MFCreateSample, MFSTARTUP_NOSOCKET, MFSampleExtension_CleanPoint,
    MFShutdown, MFStartup, MFT_ENUM_ADAPTER_LUID, MFT_ENUM_FLAG, MFT_FRIENDLY_NAME_Attribute,
    MFT_MESSAGE_NOTIFY_END_STREAMING, MFT_OUTPUT_DATA_BUFFER,
    MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES, MFT_OUTPUT_STREAM_PROVIDES_SAMPLES,
    MFT_REGISTER_TYPE_INFO, MFTEnum2, MFTEnumEx,
};
use windows::Win32::System::Com::{
    CO_MTA_USAGE_COOKIE, CoDecrementMTAUsage, CoIncrementMTAUsage, CoTaskMemFree,
};
use windows::core::{GUID, PWSTR};

use crate::com::{OsResult, take_pwstr};

/// Media Foundation started, and the process's multithreaded apartment kept alive, for as
/// long as a codec session lives. Both are reference-counted by the OS, so every session
/// holds its own.
///
/// Keeping the MTA alive lets a session be driven from a thread that never initialised
/// COM (the engine's encode thread): such a thread is an implicit MTA member while the
/// MTA exists.
pub(crate) struct MfRuntime {
    mta: CO_MTA_USAGE_COOKIE,
}

impl MfRuntime {
    pub(crate) fn start() -> Result<Self, PlatformError> {
        // SAFETY: plain call; balanced by CoDecrementMTAUsage in Drop.
        let mta = unsafe { CoIncrementMTAUsage() }.os("CoIncrementMTAUsage")?;
        // SAFETY: plain call; balanced by MFShutdown in Drop.
        if let Err(e) = unsafe { MFStartup(MF_VERSION, MFSTARTUP_NOSOCKET) } {
            // SAFETY: balances the increment above.
            let _ = unsafe { CoDecrementMTAUsage(mta) };
            return Err(crate::com::os_error("MFStartup", &e));
        }
        Ok(Self { mta })
    }
}

impl Drop for MfRuntime {
    fn drop(&mut self) {
        // SAFETY: balances the successful MFStartup and CoIncrementMTAUsage in `start`.
        unsafe {
            let _ = MFShutdown();
            let _ = CoDecrementMTAUsage(self.mta);
        }
    }
}

/// An MFT that enumeration found.
pub(crate) struct Found {
    activate: IMFActivate,
    /// Its friendly name.
    pub(crate) name: String,
}

impl Found {
    /// Creates the transform.
    pub(crate) fn activate(&self) -> Result<Mft, PlatformError> {
        // SAFETY: plain COM call on a live activation object.
        let transform: IMFTransform =
            unsafe { self.activate.ActivateObject() }.os("IMFActivate::ActivateObject")?;
        Ok(Mft {
            transform,
            activate: self.activate.clone(),
        })
    }
}

/// A transform and the activation object that created it. Dropping it ends streaming and
/// shuts the object down, as Microsoft asks for objects made by `ActivateObject`.
pub(crate) struct Mft {
    pub(crate) transform: IMFTransform,
    activate: IMFActivate,
}

impl Drop for Mft {
    fn drop(&mut self) {
        // SAFETY: plain COM calls on live objects; errors at teardown change nothing. A
        // transform that never started streaming ignores END_STREAMING.
        unsafe {
            let _ = self
                .transform
                .ProcessMessage(MFT_MESSAGE_NOTIFY_END_STREAMING, 0);
            let _ = self.activate.ShutdownObject();
        }
    }
}

/// The MFTs in `category` that take `input` and produce `output` (major type, subtype),
/// in the order Media Foundation ranks them.
pub(crate) fn enumerate(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    input: (GUID, GUID),
    output: (GUID, GUID),
) -> Result<Vec<Found>, PlatformError> {
    enumerate_on(category, flags, input, output, None)
}

/// [`enumerate`], keeping only the hardware MFTs on the adapter with LUID `adapter`
/// when one is given (`MFTEnum2` with `MFT_ENUM_ADAPTER_LUID`).
pub(crate) fn enumerate_on(
    category: GUID,
    flags: MFT_ENUM_FLAG,
    input: (GUID, GUID),
    output: (GUID, GUID),
    adapter: Option<u64>,
) -> Result<Vec<Found>, PlatformError> {
    let input = MFT_REGISTER_TYPE_INFO {
        guidMajorType: input.0,
        guidSubtype: input.1,
    };
    let output = MFT_REGISTER_TYPE_INFO {
        guidMajorType: output.0,
        guidSubtype: output.1,
    };
    let mut array: *mut Option<IMFActivate> = std::ptr::null_mut();
    let mut count = 0u32;
    match adapter {
        // SAFETY: the type infos outlive the call; the out-pointers point to valid locals.
        None => unsafe {
            MFTEnumEx(
                category,
                flags,
                Some(&input),
                Some(&output),
                &mut array,
                &mut count,
            )
        }
        .os("MFTEnumEx")?,
        Some(luid) => {
            let mut attributes: Option<IMFAttributes> = None;
            // SAFETY: valid out-pointer; then plain COM calls on the new store. The LUID
            // is the blob `{ LowPart: u32, HighPart: i32 }`, little-endian, which is
            // `luid`'s low then high half.
            unsafe {
                MFCreateAttributes(&mut attributes, 1).os("MFCreateAttributes")?;
                let attributes = attributes.as_ref().ok_or_else(|| PlatformError::Os {
                    call: "MFCreateAttributes",
                    code: None,
                    message: "returned no attribute store".into(),
                })?;
                attributes
                    .SetBlob(&MFT_ENUM_ADAPTER_LUID, &luid.to_le_bytes())
                    .os("IMFAttributes::SetBlob (MFT_ENUM_ADAPTER_LUID)")?;
                // SAFETY: as for MFTEnumEx; the attribute store outlives the call.
                MFTEnum2(
                    category,
                    flags,
                    Some(&input),
                    Some(&output),
                    attributes,
                    &mut array,
                    &mut count,
                )
                .os("MFTEnum2")?;
            }
        }
    }
    if array.is_null() {
        return Ok(Vec::new());
    }
    // SAFETY: MFTEnumEx returned `count` initialised entries at `array`. Each reference is
    // moved out exactly once, then the array itself is freed with CoTaskMemFree.
    let activates: Vec<IMFActivate> = unsafe {
        let items = std::slice::from_raw_parts_mut(array, count as usize);
        let out = items.iter_mut().filter_map(Option::take).collect();
        CoTaskMemFree(Some(array as *const _));
        out
    };
    Ok(activates
        .into_iter()
        .map(|activate| Found {
            name: friendly_name(&activate),
            activate,
        })
        .collect())
}

fn friendly_name(activate: &IMFActivate) -> String {
    let mut ptr = PWSTR::null();
    let mut len = 0u32;
    // SAFETY: valid out-pointers; the string is CoTaskMem-allocated and take_pwstr frees it.
    match unsafe { activate.GetAllocatedString(&MFT_FRIENDLY_NAME_Attribute, &mut ptr, &mut len) } {
        Ok(()) => take_pwstr(ptr),
        Err(_) => "(unnamed Media Foundation transform)".into(),
    }
}

/// A sample holding a copy of `bytes`, with a time and duration in 100 ns units.
pub(crate) fn sample_from(
    bytes: &[u8],
    time: i64,
    duration: i64,
) -> Result<IMFSample, PlatformError> {
    let len = u32::try_from(bytes.len()).map_err(|_| PlatformError::Unsupported {
        what: format!("a {}-byte media sample", bytes.len()),
    })?;
    // SAFETY: plain constructor and method calls on live objects. The locked pointer is
    // valid for `len` bytes (the buffer was created with that capacity) until Unlock, and
    // nothing else holds the buffer yet.
    unsafe {
        let buffer = MFCreateMemoryBuffer(len).os("MFCreateMemoryBuffer")?;
        let mut ptr = std::ptr::null_mut();
        buffer
            .Lock(&mut ptr, None, None)
            .os("IMFMediaBuffer::Lock")?;
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), ptr, bytes.len());
        buffer.Unlock().os("IMFMediaBuffer::Unlock")?;
        buffer
            .SetCurrentLength(len)
            .os("IMFMediaBuffer::SetCurrentLength")?;
        let sample = MFCreateSample().os("MFCreateSample")?;
        sample.AddBuffer(&buffer).os("IMFSample::AddBuffer")?;
        sample.SetSampleTime(time).os("IMFSample::SetSampleTime")?;
        sample
            .SetSampleDuration(duration)
            .os("IMFSample::SetSampleDuration")?;
        Ok(sample)
    }
}

/// One output sample's bytes and what the MFT said about it.
pub(crate) struct OutSample {
    pub(crate) data: Vec<u8>,
    /// The sample time in 100 ns units, if the MFT set one.
    pub(crate) time: Option<i64>,
    /// Whether the sample is a clean point (`MFSampleExtension_CleanPoint`): a keyframe.
    pub(crate) keyframe: bool,
}

/// How a transform's output stream wants its samples.
pub(crate) struct Output {
    /// Whether the MFT allocates its own output samples.
    provides_samples: bool,
    /// The buffer size to allocate otherwise.
    buffer_size: u32,
    /// The lower bound `buffer_size` was created with, kept for a stream change.
    min_size: u32,
    /// The output sample handed to the MFT when it doesn't allocate its own: created
    /// once and reused, so a pull that finds no output allocates nothing.
    reusable: Option<IMFSample>,
    retype_args: Option<RetypeArgs>,
    /// Re-applies the session's configured attributes to a new output type after a
    /// stream change (an encoder's offered type may not carry its bit rate or size).
    retype: Option<Retype>,
}

/// Sets a session's configured attributes on an offered output type.
pub(crate) type Retype = fn(&IMFMediaType, &RetypeArgs) -> windows::core::Result<()>;

/// What a [`Retype`] needs: the session's configured output attributes.
#[derive(Clone, Copy, Debug)]
pub(crate) struct RetypeArgs {
    pub(crate) width: u32,
    pub(crate) height: u32,
    pub(crate) fps: (u32, u32),
    pub(crate) bitrate: u32,
    pub(crate) profile: u32,
}

/// How a pull treats the MFT's event model.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum PullMode {
    /// A synchronous MFT: call `ProcessOutput` until it has something or needs input.
    Drain,
    /// An asynchronous MFT, after one `METransformHaveOutput`: call `ProcessOutput`
    /// exactly once. A stream change or an empty sample uses up the event, and the next
    /// output comes with the next event (calling again without one is `E_UNEXPECTED`).
    Once,
}

impl Output {
    /// Reads output stream 0's requirements. Call after the media types are set.
    /// `min_size` bounds the buffer size from below, for MFTs that report 0 or too
    /// little before streaming starts.
    pub(crate) fn new(transform: &IMFTransform, min_size: u32) -> Result<Self, PlatformError> {
        // SAFETY: plain COM call on a configured transform.
        let info =
            unsafe { transform.GetOutputStreamInfo(0) }.os("IMFTransform::GetOutputStreamInfo")?;
        let provides =
            (MFT_OUTPUT_STREAM_PROVIDES_SAMPLES.0 | MFT_OUTPUT_STREAM_CAN_PROVIDE_SAMPLES.0) as u32;
        Ok(Self {
            provides_samples: info.dwFlags & provides != 0,
            buffer_size: info.cbSize.max(min_size),
            min_size,
            reusable: None,
            retype_args: None,
            retype: None,
        })
    }

    /// The same, re-applying `args` with `retype` after a stream change.
    pub(crate) fn with_retype(mut self, retype: Retype, args: RetypeArgs) -> Self {
        self.retype = Some(retype);
        self.retype_args = Some(args);
        self
    }

    /// Accepts a stream change: sets the first offered output type (with the session's
    /// attributes re-applied, if it has a [`Retype`] and the MFT takes them), then reads
    /// the stream's requirements again, since a new type can need a larger buffer.
    fn accept_stream_change(&mut self, transform: &IMFTransform) -> Result<(), PlatformError> {
        // SAFETY: plain COM calls on a live transform and the type it offered.
        unsafe {
            let t = transform
                .GetOutputAvailableType(0, 0)
                .os("IMFTransform::GetOutputAvailableType")?;
            let mut set = false;
            if let (Some(retype), Some(args)) = (self.retype, self.retype_args) {
                set = retype(&t, &args).is_ok() && transform.SetOutputType(0, &t, 0).is_ok();
            }
            if !set {
                let t = transform
                    .GetOutputAvailableType(0, 0)
                    .os("IMFTransform::GetOutputAvailableType")?;
                transform
                    .SetOutputType(0, &t, 0)
                    .os("IMFTransform::SetOutputType (stream change)")?;
            }
        }
        let (retype, args) = (self.retype, self.retype_args);
        *self = Self::new(transform, self.min_size)?;
        self.retype = retype;
        self.retype_args = args;
        Ok(())
    }

    /// Takes the next output sample, or `None` when the MFT needs more input (or, in
    /// [`PullMode::Once`], when this event produced none).
    ///
    /// A format change on the output (`MF_E_TRANSFORM_STREAM_CHANGE`) is accepted (see
    /// `accept_stream_change`). Empty output samples are skipped. In
    /// [`PullMode::Drain`] the call then retries, with separate bounds for changes and
    /// empty samples so a misbehaving MFT can't loop forever.
    pub(crate) fn pull(
        &mut self,
        transform: &IMFTransform,
        mode: PullMode,
    ) -> Result<Option<OutSample>, PlatformError> {
        const MAX_CHANGES: u32 = 2;
        const MAX_EMPTY: u32 = 64;
        let (mut changes, mut empty) = (0, 0);
        loop {
            match self.pull_once(transform)? {
                Pulled::Sample(s) if !s.data.is_empty() => return Ok(Some(s)),
                Pulled::NeedInput => return Ok(None),
                Pulled::Sample(_) => {
                    empty += 1;
                    if empty > MAX_EMPTY {
                        return Err(PlatformError::Os {
                            call: "IMFTransform::ProcessOutput",
                            code: None,
                            message: format!("{MAX_EMPTY} empty samples in a row"),
                        });
                    }
                }
                Pulled::StreamChange => {
                    changes += 1;
                    if changes > MAX_CHANGES {
                        return Err(PlatformError::Os {
                            call: "IMFTransform::ProcessOutput",
                            code: None,
                            message: "the output format kept changing".into(),
                        });
                    }
                    self.accept_stream_change(transform)?;
                }
            }
            if mode == PullMode::Once {
                return Ok(None);
            }
        }
    }

    fn pull_once(&mut self, transform: &IMFTransform) -> Result<Pulled, PlatformError> {
        let sample = if self.provides_samples {
            None
        } else {
            let sample = match &self.reusable {
                Some(s) => s.clone(),
                None => {
                    // SAFETY: plain constructor and method calls on live objects.
                    let s = unsafe {
                        let s = MFCreateSample().os("MFCreateSample")?;
                        s.AddBuffer(
                            &MFCreateMemoryBuffer(self.buffer_size).os("MFCreateMemoryBuffer")?,
                        )
                        .os("IMFSample::AddBuffer")?;
                        s
                    };
                    self.reusable = Some(s.clone());
                    s
                }
            };
            // SAFETY: plain COM calls on the sample's own buffer; emptying it lets the MFT
            // write from the start.
            unsafe {
                sample
                    .GetBufferByIndex(0)
                    .and_then(|b| b.SetCurrentLength(0))
                    .os("IMFMediaBuffer::SetCurrentLength")?;
            }
            Some(sample)
        };
        let mut buffers = [MFT_OUTPUT_DATA_BUFFER {
            dwStreamID: 0,
            pSample: ManuallyDrop::new(sample),
            dwStatus: 0,
            pEvents: ManuallyDrop::new(None),
        }];
        let mut status = 0u32;
        // SAFETY: `buffers` is a valid one-element array and `status` a valid out-pointer.
        let result = unsafe { transform.ProcessOutput(0, &mut buffers, &mut status) };
        // SAFETY: each field is taken exactly once and `buffers` is not used again, so the
        // references in it are released exactly once.
        let (sample, _events) = unsafe {
            (
                ManuallyDrop::take(&mut buffers[0].pSample),
                ManuallyDrop::take(&mut buffers[0].pEvents),
            )
        };
        match result {
            Ok(()) => {}
            Err(e) if e.code() == MF_E_TRANSFORM_NEED_MORE_INPUT => return Ok(Pulled::NeedInput),
            Err(e) if e.code() == MF_E_TRANSFORM_STREAM_CHANGE => return Ok(Pulled::StreamChange),
            Err(e) => return Err(crate::com::os_error("IMFTransform::ProcessOutput", &e)),
        }
        let sample = sample.ok_or_else(|| PlatformError::Os {
            call: "IMFTransform::ProcessOutput",
            code: None,
            message: "succeeded without a sample".into(),
        })?;
        // SAFETY: plain COM calls on live objects. The locked pointer is valid for `len`
        // bytes until Unlock, and the bytes are copied out before it.
        unsafe {
            let buffer = sample
                .ConvertToContiguousBuffer()
                .os("IMFSample::ConvertToContiguousBuffer")?;
            let mut ptr = std::ptr::null_mut();
            let mut len = 0u32;
            buffer
                .Lock(&mut ptr, None, Some(&mut len))
                .os("IMFMediaBuffer::Lock")?;
            let data = std::slice::from_raw_parts(ptr, len as usize).to_vec();
            buffer.Unlock().os("IMFMediaBuffer::Unlock")?;
            Ok(Pulled::Sample(OutSample {
                data,
                time: sample.GetSampleTime().ok(),
                keyframe: sample.GetUINT32(&MFSampleExtension_CleanPoint).unwrap_or(0) != 0,
            }))
        }
    }
}

/// What one `ProcessOutput` call gave.
enum Pulled {
    Sample(OutSample),
    NeedInput,
    StreamChange,
}
