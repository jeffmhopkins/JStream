//! The media-file host's messages and their framing: a little-endian `u32` length, then
//! that many bytes, the first a tag. The engine sends a [`Request`] and reads one
//! [`Reply`]; the host does the reverse.
//!
//! The engine treats every byte the host writes as untrusted: the host parses files
//! someone else made, so it may be running an attacker's code. `read_reply` refuses
//! a frame over [`MAX_MESSAGE`], an unknown tag, a field past the end, trailing bytes,
//! a string that isn't UTF-8, a size, rate or time base out of range, and a frame or
//! audio block that doesn't fit its own format, so nothing it returns can make the
//! engine allocate past the bound or build an inconsistent frame.

use std::io::{self, Read, Write};
use std::sync::{Arc, Mutex, PoisonError};

use jstream_media::{
    AudioBuffer, AudioFormat, ChannelLayout, ColorInfo, ColorRange, ColorSpace, FrameSize,
    MediaTime, PixelFormat, Plane, SampleFormat, Timebase, VideoFrame, VideoFrameInfo,
};

use crate::{
    HardwarePreference, MediaAudioInfo, MediaDecoderConfig, MediaInfo, MediaVideoInfo,
    PlatformError,
};

/// The largest message either side sends: a 7680 x 4320 BGRA frame with room for row
/// padding, more than any decoder hands out.
pub const MAX_MESSAGE: usize = 7680 * 4320 * 4 + (1 << 20);

/// The widest or tallest decoded frame taken.
pub const MAX_DIMENSION: u32 = 16_384;

/// The most audio samples (all channels) in one block: ten seconds of 5.1 at 192 kHz.
pub const MAX_AUDIO_SAMPLES: usize = 192_000 * 6 * 10;

/// The longest text in an error or a path.
pub const MAX_TEXT: usize = 4096;

/// What the engine asks of the host.
#[derive(Clone, Debug, PartialEq)]
pub enum Request {
    /// Opens a file. Sent once, first.
    Open {
        /// The file, as a UTF-8 path.
        path: String,
        /// What to open it for.
        config: MediaDecoderConfig,
    },
    /// [`MediaDecoder::next_video`](crate::MediaDecoder::next_video).
    NextVideo,
    /// [`MediaDecoder::next_audio`](crate::MediaDecoder::next_audio).
    NextAudio,
    /// [`MediaDecoder::seek`](crate::MediaDecoder::seek).
    Seek(MediaTime),
}

/// What the host answers.
#[derive(Clone, Debug, PartialEq)]
pub enum Reply {
    /// The file opened, holding this.
    Opened(MediaInfo),
    /// The next video frame, or the end of the stream.
    Video(Option<VideoFrame>),
    /// The next audio block, or the end of the stream.
    Audio(Option<AudioBuffer>),
    /// The seek is done.
    Sought,
    /// The call failed.
    Failed(PlatformError),
}

/// A message that can't be read: the stream failed or ended, or the bytes are
/// malformed.
#[derive(Debug, thiserror::Error)]
pub enum WireError {
    /// Reading or writing failed, or the other side closed the stream.
    #[error("{0}")]
    Io(#[from] io::Error),
    /// The bytes are not a message this side accepts.
    #[error("malformed message: {0}")]
    Malformed(&'static str),
}

const REQ_OPEN: u8 = 1;
const REQ_NEXT_VIDEO: u8 = 2;
const REQ_NEXT_AUDIO: u8 = 3;
const REQ_SEEK: u8 = 4;

const REP_OPENED: u8 = 1;
const REP_VIDEO: u8 = 2;
const REP_AUDIO: u8 = 3;
const REP_SOUGHT: u8 = 4;
const REP_FAILED: u8 = 5;

const ERR_UNSUPPORTED: u8 = 1;
const ERR_NOT_FOUND: u8 = 2;
const ERR_MISSING: u8 = 3;
const ERR_OS: u8 = 4;
const ERR_OTHER: u8 = 5;

/// Writes `request` as one frame.
///
/// # Errors
/// Writing failed.
pub fn write_request(out: &mut impl Write, request: &Request) -> io::Result<()> {
    let mut b = Vec::new();
    match request {
        Request::Open { path, config } => {
            b.push(REQ_OPEN);
            text(&mut b, path);
            b.push(pixel_code(config.video_format));
            b.push(match config.hardware {
                HardwarePreference::Prefer => 0,
                HardwarePreference::Require => 1,
                HardwarePreference::Avoid => 2,
            });
            b.push(u8::from(config.audio));
        }
        Request::NextVideo => b.push(REQ_NEXT_VIDEO),
        Request::NextAudio => b.push(REQ_NEXT_AUDIO),
        Request::Seek(to) => {
            b.push(REQ_SEEK);
            time(&mut b, *to);
        }
    }
    frame(out, &b)
}

/// Reads one request.
///
/// # Errors
/// The stream failed or ended, or the request is malformed.
pub fn read_request(input: &mut impl Read) -> Result<Request, WireError> {
    let bytes = read_frame(input)?;
    let mut r = Reader(&bytes);
    let request = match r.u8()? {
        REQ_OPEN => {
            let path = r.text()?;
            let video_format = pixel_from(r.u8()?)?;
            let hardware = match r.u8()? {
                0 => HardwarePreference::Prefer,
                1 => HardwarePreference::Require,
                2 => HardwarePreference::Avoid,
                _ => return Err(WireError::Malformed("hardware preference")),
            };
            let audio = r.bool()?;
            Request::Open {
                path,
                config: MediaDecoderConfig {
                    video_format,
                    hardware,
                    audio,
                },
            }
        }
        REQ_NEXT_VIDEO => Request::NextVideo,
        REQ_NEXT_AUDIO => Request::NextAudio,
        REQ_SEEK => Request::Seek(r.time()?),
        _ => return Err(WireError::Malformed("request tag")),
    };
    r.end()?;
    Ok(request)
}

/// Writes `reply` as one frame.
///
/// # Errors
/// Writing failed, or a frame is larger than [`MAX_MESSAGE`].
pub fn write_reply(out: &mut impl Write, reply: &Reply) -> io::Result<()> {
    let mut b = Vec::new();
    match reply {
        Reply::Opened(info) => {
            b.push(REP_OPENED);
            match &info.video {
                Some(video) => {
                    b.push(1);
                    size(&mut b, video.size);
                    match video.frame_period {
                        Some(period) => {
                            b.push(1);
                            timebase(&mut b, period);
                        }
                        None => b.push(0),
                    }
                }
                None => b.push(0),
            }
            match &info.audio {
                Some(audio) => {
                    b.push(1);
                    audio_format(&mut b, audio.format);
                }
                None => b.push(0),
            }
            match info.duration {
                Some(duration) => {
                    b.push(1);
                    time(&mut b, duration);
                }
                None => b.push(0),
            }
        }
        Reply::Video(frame) => {
            b.push(REP_VIDEO);
            match frame {
                Some(frame) => {
                    b.push(1);
                    let info = frame.info();
                    size(&mut b, info.size);
                    b.push(pixel_code(info.format));
                    b.push(match info.color.space {
                        ColorSpace::Bt601 => 0,
                        ColorSpace::Bt709 => 1,
                        ColorSpace::Bt2020 => 2,
                        // A space added later reads as the default.
                        _ => 1,
                    });
                    b.push(match info.color.range {
                        ColorRange::Limited => 0,
                        ColorRange::Full => 1,
                    });
                    time(&mut b, info.pts);
                    for plane in frame.planes() {
                        u32_le(&mut b, u32::try_from(plane.stride()).unwrap_or(u32::MAX));
                        u32_le(
                            &mut b,
                            u32::try_from(plane.data().len()).unwrap_or(u32::MAX),
                        );
                        b.extend_from_slice(plane.data());
                    }
                }
                None => b.push(0),
            }
        }
        Reply::Audio(block) => {
            b.push(REP_AUDIO);
            match block {
                Some(block) => {
                    b.push(1);
                    audio_format(&mut b, block.format());
                    time(&mut b, block.pts());
                    u32_le(
                        &mut b,
                        u32::try_from(block.samples().len()).unwrap_or(u32::MAX),
                    );
                    for sample in block.samples() {
                        b.extend_from_slice(&sample.to_le_bytes());
                    }
                }
                None => b.push(0),
            }
        }
        Reply::Sought => b.push(REP_SOUGHT),
        Reply::Failed(error) => {
            b.push(REP_FAILED);
            let (kind, first, second, code) = match error {
                PlatformError::Unsupported { what } => {
                    (ERR_UNSUPPORTED, what.clone(), String::new(), None)
                }
                PlatformError::NotFound { kind, id } => {
                    (ERR_NOT_FOUND, (*kind).to_owned(), id.clone(), None)
                }
                PlatformError::MissingComponent { component, remedy } => {
                    (ERR_MISSING, (*component).to_owned(), remedy.clone(), None)
                }
                PlatformError::Os {
                    call,
                    code,
                    message,
                } => (ERR_OS, (*call).to_owned(), message.clone(), *code),
                other => (ERR_OTHER, other.to_string(), String::new(), None),
            };
            b.push(kind);
            text(&mut b, &first);
            text(&mut b, &second);
            match code {
                Some(code) => {
                    b.push(1);
                    u32_le(&mut b, code);
                }
                None => b.push(0),
            }
        }
    }
    if b.len() > MAX_MESSAGE {
        return Err(io::Error::other("a media-file host message over the limit"));
    }
    frame(out, &b)
}

/// Reads one reply, checking every field (the module docs say what is refused).
///
/// # Errors
/// The stream failed or ended, or the reply is malformed.
pub(crate) fn read_reply(input: &mut impl Read, names: &Names) -> Result<Reply, WireError> {
    let bytes = read_frame(input)?;
    let mut r = Reader(&bytes);
    let reply = match r.u8()? {
        REP_OPENED => {
            let video = if r.bool()? {
                let size = r.size()?;
                let frame_period = if r.bool()? { Some(r.timebase()?) } else { None };
                Some(MediaVideoInfo { size, frame_period })
            } else {
                None
            };
            let audio = if r.bool()? {
                Some(MediaAudioInfo {
                    format: r.audio_format()?,
                })
            } else {
                None
            };
            let duration = if r.bool()? { Some(r.time()?) } else { None };
            Reply::Opened(MediaInfo {
                video,
                audio,
                duration,
            })
        }
        REP_VIDEO => Reply::Video(if r.bool()? { Some(r.frame()?) } else { None }),
        REP_AUDIO => Reply::Audio(if r.bool()? { Some(r.audio()?) } else { None }),
        REP_SOUGHT => Reply::Sought,
        REP_FAILED => {
            let kind = r.u8()?;
            let first = r.text()?;
            let second = r.text()?;
            let code = if r.bool()? { Some(r.u32()?) } else { None };
            Reply::Failed(error_from(names, kind, first, second, code)?)
        }
        _ => return Err(WireError::Malformed("reply tag")),
    };
    r.end()?;
    Ok(reply)
}

/// The error the host reported, as the engine names it. A name the engine holds as
/// `&'static str` is kept in `names`; once its table is full, a new name
/// becomes the host's own and its text moves into the message.
fn error_from(
    names: &Names,
    kind: u8,
    first: String,
    second: String,
    code: Option<u32>,
) -> Result<PlatformError, WireError> {
    Ok(match kind {
        ERR_UNSUPPORTED => PlatformError::Unsupported { what: first },
        ERR_NOT_FOUND => PlatformError::NotFound {
            kind: names.intern(&first).unwrap_or("media file"),
            id: second,
        },
        ERR_MISSING => match names.intern(&first) {
            Some(component) => PlatformError::MissingComponent {
                component,
                remedy: second,
            },
            None => PlatformError::MissingComponent {
                component: "a media component",
                remedy: format!("{first}: {second}"),
            },
        },
        ERR_OS => match names.intern(&first) {
            Some(call) => PlatformError::Os {
                call,
                code,
                message: second,
            },
            None => PlatformError::Os {
                call: "the media-file host",
                code,
                message: format!("{first}: {second}"),
            },
        },
        ERR_OTHER => PlatformError::Os {
            call: "the media-file host",
            code: None,
            message: first,
        },
        _ => return Err(WireError::Malformed("error kind")),
    })
}

/// The most distinct names a [`Names`] keeps. The backends name a few dozen calls and
/// components; the cap bounds what a host that makes names up can make the engine keep
/// (this many times [`MAX_TEXT`]).
const MAX_NAMES: usize = 256;

/// The error names hosts have sent, kept as `&'static str` for [`PlatformError`]'s
/// fields: one table per [`IsolatedMediaDecoders`](super::IsolatedMediaDecoders), shared
/// by its hosts.
#[derive(Clone, Debug, Default)]
pub(crate) struct Names(Arc<Mutex<Vec<&'static str>>>);

impl Names {
    /// `name` as a `&'static str`: the one kept the first time it came, or, while fewer
    /// than [`MAX_NAMES`] are kept, a new one kept for the life of the process. `None`
    /// once the table is full and `name` isn't in it.
    fn intern(&self, name: &str) -> Option<&'static str> {
        let mut names = self.0.lock().unwrap_or_else(PoisonError::into_inner);
        if let Some(kept) = names.iter().find(|kept| **kept == name) {
            return Some(kept);
        }
        if names.len() >= MAX_NAMES {
            return None;
        }
        let kept: &'static str = Box::leak(name.to_owned().into_boxed_str());
        names.push(kept);
        Some(kept)
    }
}

fn frame(out: &mut impl Write, bytes: &[u8]) -> io::Result<()> {
    let len = u32::try_from(bytes.len()).map_err(|_| io::Error::other("message too long"))?;
    out.write_all(&len.to_le_bytes())?;
    out.write_all(bytes)?;
    out.flush()
}

fn read_frame(input: &mut impl Read) -> Result<Vec<u8>, WireError> {
    let mut len = [0_u8; 4];
    input.read_exact(&mut len)?;
    let len = u32::from_le_bytes(len) as usize;
    if len == 0 || len > MAX_MESSAGE {
        return Err(WireError::Malformed("message length"));
    }
    let mut bytes = Vec::with_capacity(len);
    input.take(len as u64).read_to_end(&mut bytes)?;
    if bytes.len() != len {
        return Err(io::Error::from(io::ErrorKind::UnexpectedEof).into());
    }
    Ok(bytes)
}

fn u32_le(b: &mut Vec<u8>, v: u32) {
    b.extend_from_slice(&v.to_le_bytes());
}

fn text(b: &mut Vec<u8>, s: &str) {
    // Cut at a character boundary, so the other side's bound holds.
    let mut end = s.len().min(MAX_TEXT);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    u32_le(b, end as u32);
    b.extend_from_slice(&s.as_bytes()[..end]);
}

fn timebase(b: &mut Vec<u8>, t: Timebase) {
    u32_le(b, t.num());
    u32_le(b, t.den());
}

fn time(b: &mut Vec<u8>, t: MediaTime) {
    b.extend_from_slice(&t.ticks().to_le_bytes());
    timebase(b, t.timebase());
}

fn size(b: &mut Vec<u8>, s: FrameSize) {
    u32_le(b, s.width());
    u32_le(b, s.height());
}

fn audio_format(b: &mut Vec<u8>, f: AudioFormat) {
    u32_le(b, f.sample_rate());
    b.push(match f.layout() {
        ChannelLayout::Mono => 0,
        ChannelLayout::Stereo => 1,
        ChannelLayout::Surround51 => 2,
        // A layout added later is refused by the reader.
        _ => 255,
    });
    b.push(match f.sample_format() {
        SampleFormat::F32Interleaved => 0,
        SampleFormat::F32Planar => 1,
        _ => 255,
    });
}

fn pixel_code(format: PixelFormat) -> u8 {
    match format {
        PixelFormat::Nv12 => 0,
        PixelFormat::P010 => 1,
        PixelFormat::I420 => 2,
        PixelFormat::Bgra8 => 3,
        PixelFormat::Rgba8 => 4,
        // A format added later is refused by the reader.
        _ => 255,
    }
}

fn pixel_from(code: u8) -> Result<PixelFormat, WireError> {
    Ok(match code {
        0 => PixelFormat::Nv12,
        1 => PixelFormat::P010,
        2 => PixelFormat::I420,
        3 => PixelFormat::Bgra8,
        4 => PixelFormat::Rgba8,
        _ => return Err(WireError::Malformed("pixel format")),
    })
}

/// Reads fields off a message, refusing anything past its end.
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn take(&mut self, n: usize) -> Result<&[u8], WireError> {
        if n > self.0.len() {
            return Err(WireError::Malformed("a field past the end"));
        }
        let (head, rest) = self.0.split_at(n);
        self.0 = rest;
        Ok(head)
    }

    fn u8(&mut self) -> Result<u8, WireError> {
        Ok(self.take(1)?[0])
    }

    fn bool(&mut self) -> Result<bool, WireError> {
        match self.u8()? {
            0 => Ok(false),
            1 => Ok(true),
            _ => Err(WireError::Malformed("flag")),
        }
    }

    fn u32(&mut self) -> Result<u32, WireError> {
        let b = self.take(4)?;
        Ok(u32::from_le_bytes([b[0], b[1], b[2], b[3]]))
    }

    fn i64(&mut self) -> Result<i64, WireError> {
        let b = self.take(8)?;
        let mut a = [0_u8; 8];
        a.copy_from_slice(b);
        Ok(i64::from_le_bytes(a))
    }

    fn text(&mut self) -> Result<String, WireError> {
        let len = self.u32()? as usize;
        if len > MAX_TEXT {
            return Err(WireError::Malformed("text length"));
        }
        let bytes = self.take(len)?;
        String::from_utf8(bytes.to_vec()).map_err(|_| WireError::Malformed("text not UTF-8"))
    }

    fn timebase(&mut self) -> Result<Timebase, WireError> {
        let (num, den) = (self.u32()?, self.u32()?);
        Timebase::new(num, den).map_err(|_| WireError::Malformed("time base"))
    }

    fn time(&mut self) -> Result<MediaTime, WireError> {
        let ticks = self.i64()?;
        Ok(MediaTime::new(ticks, self.timebase()?))
    }

    fn size(&mut self) -> Result<FrameSize, WireError> {
        let (width, height) = (self.u32()?, self.u32()?);
        if width > MAX_DIMENSION || height > MAX_DIMENSION {
            return Err(WireError::Malformed("frame size"));
        }
        FrameSize::new(width, height).map_err(|_| WireError::Malformed("frame size"))
    }

    fn audio_format(&mut self) -> Result<AudioFormat, WireError> {
        let rate = self.u32()?;
        if rate > 768_000 {
            return Err(WireError::Malformed("sample rate"));
        }
        let layout = match self.u8()? {
            0 => ChannelLayout::Mono,
            1 => ChannelLayout::Stereo,
            2 => ChannelLayout::Surround51,
            _ => return Err(WireError::Malformed("channel layout")),
        };
        let sample_format = match self.u8()? {
            0 => SampleFormat::F32Interleaved,
            1 => SampleFormat::F32Planar,
            _ => return Err(WireError::Malformed("sample format")),
        };
        AudioFormat::new(rate, layout, sample_format)
            .map_err(|_| WireError::Malformed("sample rate"))
    }

    fn frame(&mut self) -> Result<VideoFrame, WireError> {
        let size = self.size()?;
        let format = pixel_from(self.u8()?)?;
        let space = match self.u8()? {
            0 => ColorSpace::Bt601,
            1 => ColorSpace::Bt709,
            2 => ColorSpace::Bt2020,
            _ => return Err(WireError::Malformed("color space")),
        };
        let range = match self.u8()? {
            0 => ColorRange::Limited,
            1 => ColorRange::Full,
            _ => return Err(WireError::Malformed("color range")),
        };
        let pts = self.time()?;
        let mut planes = Vec::with_capacity(format.plane_count());
        for _ in 0..format.plane_count() {
            let stride = self.u32()? as usize;
            let len = self.u32()? as usize;
            planes.push(Plane::new(self.take(len)?.to_vec(), stride));
        }
        let info = VideoFrameInfo {
            size,
            format,
            color: ColorInfo { space, range },
            pts,
        };
        VideoFrame::new(info, planes).map_err(|_| WireError::Malformed("frame planes"))
    }

    fn audio(&mut self) -> Result<AudioBuffer, WireError> {
        let format = self.audio_format()?;
        let pts = self.time()?;
        let count = self.u32()? as usize;
        if count > MAX_AUDIO_SAMPLES {
            return Err(WireError::Malformed("audio block length"));
        }
        let bytes = self.take(
            count
                .checked_mul(4)
                .ok_or(WireError::Malformed("audio block length"))?,
        )?;
        let samples = bytes
            .chunks_exact(4)
            .map(|b| f32::from_le_bytes([b[0], b[1], b[2], b[3]]))
            .collect();
        AudioBuffer::new(format, pts, samples).map_err(|_| WireError::Malformed("audio block"))
    }

    fn end(&self) -> Result<(), WireError> {
        if self.0.is_empty() {
            Ok(())
        } else {
            Err(WireError::Malformed("trailing bytes"))
        }
    }
}
