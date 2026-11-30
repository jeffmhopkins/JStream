//! The live HLS stream a Cast device plays: the media playlist over fMP4 segments, and
//! the segments themselves, kept in a short sliding window.
//!
//! The engine feeds [`LiveWindow`] the init segment and each media segment that
//! `jstream-mux`'s fMP4 muxer yields (one per video keyframe), with each segment's
//! duration. The media server answers the device's `GET`s from it with [`LiveWindow::get`]:
//!
//! - `live.m3u8`, the playlist: version 7, `EXT-X-MAP` naming `init.mp4`, and the newest
//!   [`LiveWindow::listed`] segments. A live playlist has no `EXT-X-ENDLIST`; a finished
//!   one ([`LiveWindow::finish`]) does.
//! - `init.mp4`, and `seg<N>.m4s` for each segment still held. A segment stays fetchable
//!   for as many segments again after it leaves the playlist, so a device that read the
//!   playlist just before it moved can still fetch what it listed.
//!
//! Segment numbers are the playlist's media sequence numbers, from 0. Bodies are
//! reference-counted, so serving one copies no media.

use std::collections::VecDeque;
use std::fmt::Write as _;
use std::sync::Arc;
use std::time::Duration;

/// The playlist's path.
pub const PLAYLIST: &str = "live.m3u8";
/// The init segment's path.
pub const INIT: &str = "init.mp4";
/// The playlist's content type.
pub const PLAYLIST_TYPE: &str = "application/vnd.apple.mpegurl";
/// The segments' content type.
pub const SEGMENT_TYPE: &str = "video/mp4";

/// A body to serve and its content type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Body {
    /// The `Content-Type`.
    pub content_type: &'static str,
    /// The bytes.
    pub bytes: Arc<[u8]>,
}

#[derive(Debug)]
struct Seg {
    number: u64,
    duration: Duration,
    discontinuity: bool,
    bytes: Arc<[u8]>,
}

/// The live stream's playlist and the segments it can serve.
#[derive(Debug)]
pub struct LiveWindow {
    listed: usize,
    init: Option<Arc<[u8]>>,
    segments: VecDeque<Seg>,
    next: u64,
    discontinuity: bool,
    /// Discontinuities on segments no longer held.
    dropped_discontinuities: u64,
    finished: bool,
}

impl LiveWindow {
    /// A window that lists the newest `listed` segments (at least 3, as HLS asks of a
    /// live playlist).
    pub fn new(listed: usize) -> Self {
        let listed = listed.max(3);
        Self {
            listed,
            init: None,
            segments: VecDeque::with_capacity(2 * listed + 1),
            next: 0,
            discontinuity: false,
            dropped_discontinuities: 0,
            finished: false,
        }
    }

    /// How many segments the playlist lists.
    pub fn listed(&self) -> usize {
        self.listed
    }

    /// Sets the init segment. A new one (the encoder restarted with other settings)
    /// starts the stream over: the held segments are dropped, and the playlist says
    /// `EXT-X-DISCONTINUITY` on the next one.
    pub fn set_init(&mut self, bytes: Vec<u8>) {
        if self.init.is_some() {
            self.dropped_discontinuities +=
                self.segments.iter().filter(|s| s.discontinuity).count() as u64;
            self.segments.clear();
            self.discontinuity = true;
        }
        self.init = Some(bytes.into());
    }

    /// Adds the next media segment, which plays for `duration`.
    pub fn push_segment(&mut self, bytes: Vec<u8>, duration: Duration) {
        self.segments.push_back(Seg {
            number: self.next,
            duration,
            discontinuity: std::mem::take(&mut self.discontinuity),
            bytes: bytes.into(),
        });
        self.next += 1;
        while self.segments.len() > 2 * self.listed {
            if self.segments.pop_front().is_some_and(|s| s.discontinuity) {
                self.dropped_discontinuities += 1;
            }
        }
    }

    /// Marks the stream finished: the playlist ends with `EXT-X-ENDLIST`.
    pub fn finish(&mut self) {
        self.finished = true;
    }

    /// Whether the device has something to play: the init segment and enough segments
    /// to fill the playlist's start.
    pub fn is_ready(&self) -> bool {
        self.init.is_some() && self.segments.len() >= 2.min(self.listed)
    }

    fn listed_segments(&self) -> impl Iterator<Item = &Seg> {
        let skip = self.segments.len().saturating_sub(self.listed);
        self.segments.iter().skip(skip)
    }

    /// The playlist's text.
    pub fn playlist(&self) -> String {
        let listed: Vec<&Seg> = self.listed_segments().collect();
        let target = listed
            .iter()
            .map(|s| s.duration.as_secs_f64().round().max(1.0) as u64)
            .max()
            .unwrap_or(1);
        let first = listed.first().map_or(self.next, |s| s.number);
        let unlisted = self.segments.len() - listed.len();
        let discontinuity_sequence = self.dropped_discontinuities
            + self
                .segments
                .iter()
                .take(unlisted)
                .filter(|s| s.discontinuity)
                .count() as u64;
        let mut out = String::new();
        let _ = write!(
            out,
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:{target}\n\
             #EXT-X-MEDIA-SEQUENCE:{first}\n#EXT-X-INDEPENDENT-SEGMENTS\n\
             #EXT-X-MAP:URI=\"{INIT}\"\n"
        );
        if discontinuity_sequence > 0 {
            let _ = writeln!(
                out,
                "#EXT-X-DISCONTINUITY-SEQUENCE:{discontinuity_sequence}"
            );
        }
        for s in &listed {
            if s.discontinuity {
                out.push_str("#EXT-X-DISCONTINUITY\n");
            }
            let _ = write!(
                out,
                "#EXTINF:{:.3},\nseg{}.m4s\n",
                s.duration.as_secs_f64(),
                s.number
            );
        }
        if self.finished {
            out.push_str("#EXT-X-ENDLIST\n");
        }
        out
    }

    /// What to serve for a path under the stream's root (no leading `/`), or `None`
    /// for a 404.
    pub fn get(&self, path: &str) -> Option<Body> {
        if path == PLAYLIST {
            return Some(Body {
                content_type: PLAYLIST_TYPE,
                bytes: self.playlist().into_bytes().into(),
            });
        }
        if path == INIT {
            return self.init.clone().map(|bytes| Body {
                content_type: SEGMENT_TYPE,
                bytes,
            });
        }
        let n: u64 = path
            .strip_prefix("seg")?
            .strip_suffix(".m4s")?
            .parse()
            .ok()
            .filter(|_| path.len() <= 24 && !path[3..].starts_with('+'))?;
        let first = self.segments.front()?.number;
        let seg = self
            .segments
            .get(usize::try_from(n.checked_sub(first)?).ok()?)?;
        Some(Body {
            content_type: SEGMENT_TYPE,
            bytes: seg.bytes.clone(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn secs(s: f64) -> Duration {
        Duration::from_secs_f64(s)
    }

    #[test]
    fn the_playlist_lists_the_newest_segments() {
        let mut w = LiveWindow::new(3);
        assert!(!w.is_ready());
        w.set_init(vec![1]);
        for i in 0..5u8 {
            w.push_segment(vec![i], secs(2.0));
        }
        assert!(w.is_ready());
        assert_eq!(
            w.playlist(),
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:2\n#EXT-X-MEDIA-SEQUENCE:2\n\
             #EXT-X-INDEPENDENT-SEGMENTS\n#EXT-X-MAP:URI=\"init.mp4\"\n\
             #EXTINF:2.000,\nseg2.m4s\n#EXTINF:2.000,\nseg3.m4s\n#EXTINF:2.000,\nseg4.m4s\n"
        );
        w.finish();
        assert!(w.playlist().ends_with("seg4.m4s\n#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn the_target_duration_covers_the_longest_segment() {
        let mut w = LiveWindow::new(3);
        w.push_segment(vec![], secs(2.0));
        w.push_segment(vec![], secs(3.4));
        assert!(w.playlist().contains("#EXT-X-TARGETDURATION:3\n"));
        w.push_segment(vec![], secs(3.6));
        assert!(w.playlist().contains("#EXT-X-TARGETDURATION:4\n"));
    }

    #[test]
    fn segments_stay_fetchable_a_while_after_they_leave_the_playlist() {
        let mut w = LiveWindow::new(3);
        w.set_init(vec![9]);
        for i in 0..10u8 {
            w.push_segment(vec![i], secs(1.0));
        }
        // Holds 6 (4..=9), lists 3 (7..=9).
        assert_eq!(w.get("seg3.m4s"), None);
        assert_eq!(&*w.get("seg4.m4s").unwrap().bytes, &[4]);
        assert_eq!(&*w.get("seg9.m4s").unwrap().bytes, &[9]);
        assert_eq!(w.get("seg10.m4s"), None);
        assert_eq!(&*w.get(INIT).unwrap().bytes, &[9]);
        assert_eq!(w.get(PLAYLIST).unwrap().content_type, PLAYLIST_TYPE);
    }

    #[test]
    fn other_paths_are_not_found() {
        let mut w = LiveWindow::new(3);
        w.push_segment(vec![0], secs(1.0));
        for p in [
            "",
            "/live.m3u8",
            "seg+0.m4s",
            "seg0.mp4",
            "../seg0.m4s",
            "seg00000000000000000000000.m4s",
            "init.mp4",
        ] {
            assert_eq!(w.get(p), None, "{p}");
        }
        assert!(w.get("seg0.m4s").is_some());
    }

    #[test]
    fn a_new_init_segment_drops_the_old_segments() {
        let mut w = LiveWindow::new(3);
        w.set_init(vec![1]);
        w.push_segment(vec![0], secs(1.0));
        w.set_init(vec![2]);
        assert_eq!(w.get("seg0.m4s"), None);
        w.push_segment(vec![1], secs(1.0));
        assert!(w.playlist().contains("#EXT-X-MEDIA-SEQUENCE:1\n"));
        assert!(
            w.playlist()
                .contains("#EXT-X-DISCONTINUITY\n#EXTINF:1.000,\nseg1.m4s\n")
        );
        assert!(!w.playlist().contains("DISCONTINUITY-SEQUENCE"));
        for i in 2..6u8 {
            w.push_segment(vec![i], secs(1.0));
        }
        assert!(!w.playlist().contains("#EXT-X-DISCONTINUITY\n"));
        assert!(w.playlist().contains("#EXT-X-DISCONTINUITY-SEQUENCE:1\n"));
    }
}
