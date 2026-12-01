//! What a DAW or MIDI controller is doing, as a shader source's DAW data image holds it
//! (ADR-0304).
//!
//! Planning gives a program that reads the `daw` input a [`DawFeed`]: a watch on each of
//! a JTunnel sender's 32 Mods (the `params` key's `values`, from whichever sender sent
//! it last, ADR-0181) and the MIDI state every bindable input feeds (ADR-0123 §3), so a
//! sender whose MIDI the person didn't let in moves nothing here either. The render
//! thread keeps a [`DawReader`] per running program, made when its chain changes, which
//! reads them each frame with atomic loads into a [`ProgramDaw`]: no lock and no
//! allocation ([R-RT-003](../../../docs/RULES.md#R-RT-003)).

use std::sync::Arc;

use jstream_media::{MediaTime, Rounding, Timebase};
use jstream_render::{PROGRAM_DAW_MODS, PROGRAM_DAW_WIDTH, ProgramDaw};
use jstream_sources::{
    DataCell, DataReading, DataWatch, LiveData, MidiInputs, MidiState, NoteEvent,
};

use crate::jtunnel::names::PARAMS_KEY;

/// How long a note's hit takes to halve, in milliseconds.
const HIT_HALF_LIFE_MS: f64 = 100.0;

/// A hit below this reads 0, so a quiet image stops being written.
const HIT_FLOOR: f32 = 1.0 / 1024.0;

/// The most note events a MIDI state's log holds, which [`DawReader`] reads at most per
/// frame: its list has room for them all, so a busy frame allocates nothing.
const NOTE_LOG: usize = 1024;

/// What a program that reads the DAW data image reads it from: equal when it reads the
/// same cells and state.
#[derive(Clone)]
pub(crate) struct DawFeed {
    /// Each Mod's watch; `None` without live data (a test's assets).
    mods: Option<Arc<[Arc<DataCell>]>>,
    /// The bindable inputs' MIDI; `None` without MIDI inputs.
    midi: Option<Arc<MidiState>>,
}

impl PartialEq for DawFeed {
    fn eq(&self, other: &Self) -> bool {
        let mods = match (&self.mods, &other.mods) {
            (Some(a), Some(b)) => a.iter().zip(b.iter()).all(|(a, b)| Arc::ptr_eq(a, b)),
            (None, None) => true,
            _ => false,
        };
        let midi = match (&self.midi, &other.midi) {
            (Some(a), Some(b)) => Arc::ptr_eq(a, b),
            (None, None) => true,
            _ => false,
        };
        mods && midi
    }
}

impl std::fmt::Debug for DawFeed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DawFeed")
            .field("mods", &self.mods.is_some())
            .field("midi", &self.midi.is_some())
            .finish()
    }
}

impl DawFeed {
    /// The feed from `data`'s Mods and `midi`'s bindable inputs. The same watch asked
    /// for again shares its cell, so every program that reads the image shares 32.
    pub(crate) fn new(data: Option<&LiveData>, midi: Option<&MidiInputs>) -> Self {
        Self {
            mods: data.map(|data| {
                (0..PROGRAM_DAW_MODS)
                    .map(|slot| {
                        data.watch(&DataWatch {
                            input: None,
                            key: PARAMS_KEY.into(),
                            field: format!("values.{slot}"),
                            color: false,
                        })
                    })
                    .collect()
            }),
            midi: midi.map(MidiInputs::bound),
        }
    }
}

/// One running program's reading of its [`DawFeed`], from frame to frame.
pub(crate) struct DawReader {
    feed: DawFeed,
    /// The note events read so far, as [`MidiState::notes_since`] counts them.
    from: u64,
    /// Each note's last hit: when, in milliseconds, and its velocity, 0 to 1.
    hits: [(u64, f32); PROGRAM_DAW_WIDTH],
    /// Room for one frame's note events.
    events: Vec<NoteEvent>,
    out: ProgramDaw,
}

impl DawReader {
    /// A reader of `feed` that hears the notes from now on.
    pub(crate) fn new(feed: DawFeed) -> Self {
        Self {
            from: feed.midi.as_ref().map_or(0, |midi| midi.pushed()),
            feed,
            hits: [(0, 0.0); PROGRAM_DAW_WIDTH],
            events: Vec::with_capacity(NOTE_LOG),
            out: ProgramDaw::default(),
        }
    }

    /// Whether it reads `feed`.
    pub(crate) fn reads(&self, feed: &DawFeed) -> bool {
        self.feed == *feed
    }

    /// What the feed says at `at` on the media clock.
    pub(crate) fn read(&mut self, at: MediaTime) -> &ProgramDaw {
        let now_ms = at
            .rescale(Timebase::MILLIS, Rounding::Down)
            .map_or(0, |t| u64::try_from(t.ticks()).unwrap_or(0));
        if let Some(mods) = &self.feed.mods {
            for (value, cell) in self.out.mods.iter_mut().zip(mods.iter()) {
                *value = match cell.read() {
                    DataReading::Number(n) => n.clamp(0.0, 1.0) as f32,
                    _ => 0.0,
                };
            }
        }
        if let Some(midi) = &self.feed.midi {
            self.events.clear();
            self.from = midi.notes_since(self.from, &mut self.events);
            for event in &self.events {
                if event.velocity > 0 {
                    self.hits[usize::from(event.key & 0x7F)] =
                        (event.at_ms, f32::from(event.velocity) / 127.0);
                }
            }
            for key in 0..PROGRAM_DAW_WIDTH {
                let note = key as u8;
                let held = (0..16).map(|ch| midi.held(ch, note)).max().unwrap_or(0);
                self.out.held[key] = f32::from(held) / 127.0;
                let (when, velocity) = self.hits[key];
                self.out.hit[key] = hit(velocity, now_ms.saturating_sub(when));
                self.out.controllers[key] = f32::from(midi.controller_any(note)) / 127.0;
            }
            self.out.bend = (f32::from(midi.bend_any()) / 8192.0).clamp(-1.0, 1.0);
            self.out.pressure = f32::from(midi.pressure_any()) / 127.0;
        }
        &self.out
    }
}

/// A hit of `velocity`, `since_ms` after it: halving every [`HIT_HALF_LIFE_MS`], 0 once
/// it is below [`HIT_FLOOR`].
fn hit(velocity: f32, since_ms: u64) -> f32 {
    let value = velocity * (0.5_f64).powf(since_ms as f64 / HIT_HALF_LIFE_MS) as f32;
    if value < HIT_FLOOR { 0.0 } else { value }
}

#[cfg(test)]
mod tests {
    use super::*;
    use jstream_midi::{Channel, Message};

    fn ch(n: u8) -> Channel {
        Channel::new(n).expect("channel")
    }

    fn ms(ms: i64) -> MediaTime {
        MediaTime::new(ms, Timebase::MILLIS)
    }

    #[test]
    fn a_hit_halves_every_tenth_of_a_second_and_then_reads_zero() {
        assert_eq!(hit(1.0, 0), 1.0);
        assert!((hit(1.0, 100) - 0.5).abs() < 1e-6);
        assert!((hit(0.8, 200) - 0.2).abs() < 1e-6);
        assert_eq!(hit(1.0, 2_000), 0.0);
    }

    /// ADR-0304: the Mods come from the `params` key whichever sender sent it, and
    /// notes, hits, controllers, bend and pressure from the bindable inputs' MIDI.
    #[test]
    fn the_reader_reads_mods_notes_and_controllers() {
        let data = LiveData::new();
        let midi = MidiInputs::new();
        let feed = DawFeed::new(Some(&data), Some(&midi));
        assert_eq!(
            feed,
            DawFeed::new(Some(&data), Some(&midi)),
            "one set of cells"
        );
        assert_ne!(feed, DawFeed::new(None, Some(&midi)));
        let mut reader = DawReader::new(feed.clone());
        assert!(reader.reads(&feed));
        assert_eq!(*reader.read(ms(0)), ProgramDaw::default(), "nothing yet");

        let mut values = vec![0.0; 32];
        values[4] = 0.25;
        values[31] = 2.0;
        let json = serde_json::to_vec(&serde_json::json!({ "values": values })).expect("json");
        data.put("Bitwig", PARAMS_KEY, &json, 1_000).expect("put");
        midi.set_bindable(["pads".to_owned()]);
        let push = |at_ms: u64, message: Message| midi.push("pads", at_ms, &message);
        push(
            1_000,
            Message::NoteOn {
                channel: ch(3),
                key: 60,
                velocity: 127,
            },
        );
        push(
            1_000,
            Message::ControlChange {
                channel: ch(0),
                controller: 7,
                value: 127,
            },
        );
        push(
            1_000,
            Message::PitchBend {
                channel: ch(0),
                value: 8191,
            },
        );

        let read = reader.read(ms(1_100)).clone();
        assert_eq!(read.mods[4], 0.25);
        assert_eq!(read.mods[31], 1.0, "a Mod reads 0 to 1");
        assert_eq!(read.held[60], 1.0);
        assert!((read.hit[60] - 0.5).abs() < 1e-3, "{}", read.hit[60]);
        assert_eq!(read.controllers[7], 1.0);
        assert!(read.bend > 0.99);

        push(
            1_150,
            Message::NoteOff {
                channel: ch(3),
                key: 60,
                velocity: 0,
            },
        );
        let read = reader.read(ms(1_200)).clone();
        assert_eq!(read.held[60], 0.0, "let go");
        assert!(
            (read.hit[60] - 0.25).abs() < 1e-3,
            "a hit fades on after the note ends"
        );
    }

    /// A program's reader hears only what comes after it starts: a note struck before
    /// is no hit.
    #[test]
    fn a_new_reader_hears_no_earlier_hit() {
        let midi = MidiInputs::new();
        midi.set_bindable(["pads".to_owned()]);
        midi.push(
            "pads",
            1_000,
            &Message::NoteOn {
                channel: ch(0),
                key: 36,
                velocity: 100,
            },
        );
        let mut reader = DawReader::new(DawFeed::new(None, Some(&midi)));
        let read = reader.read(ms(1_000));
        assert_eq!(read.hit[36], 0.0);
        assert!(read.held[36] > 0.7, "it is still held");
    }
}
