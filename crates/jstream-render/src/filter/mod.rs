//! Built-in video filters, and the harness that draws them and pack effects. Each kind is
//! a `video_filter` descriptor plus a GPU pass that reads one premultiplied linear image
//! and writes another, possibly of a different size. The kinds are grouped one module
//! each: `pack` (single-pass), `aspect`, `multipass`, `assets` and `depth`. A test checks
//! that every kind is unique, that its defaults pass its descriptor, and that they build
//! its pass; `tests/kinds.rs` snapshots every descriptor.
//!
//! **Where they run.** `jstream-core`'s chain runtime keeps a [`VideoFilter`] per enabled
//! filter and runs them in order, each into a layer it keeps, through
//! [`crate::Compositor::apply_filter_into`]: a source's video chain before placement, a
//! scene's over its composite, an item's effects over its box (in a layer grown by their
//! summed [`outset`]s), and the master's and an output's over the mix. [`descriptors`] is
//! how its `kind.list` gets these kinds.
//!
//! **The harness.**
//! - [`VideoFilter::new`] builds a kind's pass and `set_settings` updates it in place,
//!   keeping its state. `output_size` is the size it draws for an input; only aspect
//!   ratio changes it.
//! - `apply_filter_into` refuses an output of another size than the filter reports, the
//!   input itself, or an image that isn't a layer. Its [`FilterClock`] carries the
//!   media-clock time and the song (beat, tempo, bar, playing). The prelude's
//!   `frame.time` is that time wrapped to a day, so a kind that moves with time works
//!   its phase out on the CPU in `f64` and passes it in its `Params`. An imported input's
//!   `FrameSync`, and any image the filter reads besides it, is staged right before the
//!   submit, as `render` stages.
//! - Every filter shader is appended to one prelude (`prelude.wgsl`, exported as
//!   [`PRELUDE`]): the fullscreen triangle, the bindings, the 64-byte `Frame` uniform and
//!   the colour helpers. `src`, `texel` and `aux` always return premultiplied linear
//!   colour, whatever the input's alpha mode.
//! - A pipeline is built on first use and kept, keyed by the shader's label and source
//!   (up to four sources per label, so a reloaded pack's old and new filters don't evict
//!   each other), and taken from the device's shared pipelines when another compositor
//!   built it. A shader wgpu refuses is a `RenderError`, not a panic, and the refusal is
//!   cached so it isn't compiled again every frame; a backend's internal error is cached
//!   in the compositor alone, so the next compositor tries again.
//! - A multi-pass filter draws into scratch layers first (`pass.rs`). A draw either
//!   replaces its target or blends premultiplied src-over it.
//!
//! **Bounded filters.** Some kinds draw transparent wherever they are far from their
//! input's visible texels and keep their input's size. Such a kind gives
//! [`Pass::reach`], how far past that content it can draw, in input texels; the reach is
//! the kind's whole support. When the input's content is known (`Image::content`: a
//! transparent scene's layer, or a bounded filter's output), `apply_filter_into` grows it
//! by the padding, the reach and a pixel into a bound on the output, and each draw shades
//! only that bound. A target whose content is known is loaded and made transparent over
//! that content rather than cleared whole, which costs about 2 ms a 1080p layer on a
//! software renderer. The output's content is then known too, so the next filter of the
//! chain is bounded, and so is the scene that places it. Every other kind (a held frame, a
//! scroll, a program, a reshaped frame, a pack effect) can draw anywhere. A kind that opts
//! in must join the test that draws each kind both bounded and whole
//! (`tests/content.rs`), because nothing else checks that promise.
//!
//! **External kinds.** [`ExternalFilter`] is the seam for a pack effect, whose WGSL arrives
//! at run time; [`ExternalProgram`] the seam for a shader source's program (`program`).
//! `jstream-effects` implements both. Pack passes can be timed on the GPU (`timer.rs`)
//! so `jstream-core` can quarantine one that runs too long.

mod aspect;
mod assets;
mod bound;
mod depth;
mod external;
mod multipass;
pub(crate) use multipass::pad;
mod pack;
pub(crate) mod params;
mod pass;
mod program;
#[cfg(test)]
pub(crate) mod testing;
mod units;

pub use assets::{Lut, LutError, lut_image};
pub use depth::{
    DepthReflection, DepthShadow, DepthSurface, SCREEN_REFLECTIONS_KIND, ViewDepth,
    descriptors as depth_descriptors, reads_depth, reads_shadows, reads_surface,
    reflection_divisor, reflection_floor, reflection_reach, screen_reflections_descriptor,
};
pub use external::ExternalFilter;
pub use pass::PRELUDE;
pub(crate) use pass::{Blend, Bound, Ctx, Draw, Pass, Runtime, Scratch, Shader};
pub use program::{
    AUDIO_BANDS as PROGRAM_AUDIO_BANDS, DAW_MODS as PROGRAM_DAW_MODS,
    DAW_WIDTH as PROGRAM_DAW_WIDTH, ExternalProgram, FIRST_INPUT_BINDING,
    MAX_INPUTS as PROGRAM_MAX_INPUTS, MAX_PASSES as PROGRAM_MAX_PASSES, MAX_PROGRAM_BYTES,
    PROGRAM_PARAMS_BINDING, PROGRAM_PRELUDE, ProgramAudio, ProgramDaw, ProgramImage, ProgramInput,
    ProgramPass,
};
pub(crate) use program::{SYSTEM_BYTES as PROGRAM_SYSTEM_BYTES, system as program_system};

use jstream_protocol::{KindDescriptor, Settings};

/// A media-clock reading, for filters that move with time (scroll) or hold frames back
/// (video delay), and the song's position on it, for filters that move with the tempo
/// (a border's speed in beats).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct FilterClock {
    /// Seconds since the media clock's origin.
    pub seconds: f64,
    /// Quarter notes since the start of the song, as the engine's MIDI clock gives it at
    /// `seconds`: carried on while it plays, held while it is stopped or
    /// quiet, and 0 before any clock is heard.
    pub beat: f64,
    /// That clock's tempo in quarter notes per minute, or 0 while none is known.
    pub bpm: f64,
    /// Quarter notes in a bar, from the time signature a DAW's clock sends; 0 reads as 4,
    /// what MIDI clock, which carries no meter, is taken to count.
    pub bar: f64,
    /// Whether that clock's transport is playing.
    pub playing: bool,
}

impl FilterClock {
    /// Quarter notes in a bar: `bar`, or 4 when it isn't a usable number.
    #[must_use]
    pub fn bar_beats(&self) -> f64 {
        if self.bar.is_finite() && self.bar >= 1.0 / 16.0 {
            self.bar
        } else {
            4.0
        }
    }

    /// The song's position as a shader reads it: the beat wrapped to
    /// [`SONG_WRAP_BEATS`], where it is in its beat and in its bar (0 to 1), the bar
    /// count, the tempo, and 1 while playing or 0, worked out in `f64` so a long song
    /// keeps its phase exact.
    #[must_use]
    pub fn song(&self) -> [f32; 6] {
        let beat = if self.beat.is_finite() {
            self.beat.max(0.0)
        } else {
            0.0
        };
        let bar = self.bar_beats();
        let bars = (beat / bar).floor();
        [
            beat.rem_euclid(SONG_WRAP_BEATS) as f32,
            beat.fract() as f32,
            ((beat - bars * bar) / bar).clamp(0.0, 1.0) as f32,
            bars as f32,
            if self.bpm.is_finite() {
                self.bpm.max(0.0) as f32
            } else {
                0.0
            },
            if self.playing { 1.0 } else { 0.0 },
        ]
    }
}

/// A shader's `beat` is wrapped to this many quarter notes, so an `f32` keeps better
/// than a thousandth of a beat: a whole number of bars in 2/4, 3/4, 4/4, 5/4, 6/8 and
/// 7/8.
pub const SONG_WRAP_BEATS: f64 = 3360.0;

/// Every built-in video filter kind, ordered by ID.
pub fn descriptors() -> Vec<KindDescriptor> {
    let mut kinds = pack::descriptors();
    kinds.extend(aspect::descriptors());
    kinds.extend(multipass::descriptors());
    kinds.extend(assets::descriptors());
    kinds.sort_by(|a, b| a.kind_id.cmp(&b.kind_id));
    kinds
}

/// How far a built-in filter of `kind_id` draws past each edge of its input at
/// `settings`, in the pixels its settings count in (the input's extent), never more than its kind's `max_outset_px`:
/// a drop shadow its offset plus its blur, a glow or a bloom its radius, an outline
/// outside its width, a border its outer stroke after its gap. `None` for a kind that declares no outset, or one this crate
/// doesn't draw; a caller then takes the declared `max_outset_px`.
pub fn outset(kind_id: &str, settings: &Settings) -> Option<f32> {
    multipass::outset(kind_id, settings)
        .or_else(|| depth::outset(kind_id, settings))
        .or_else(|| pack::outset(kind_id, settings))
}

/// The pass for a filter of `kind_id`, or `None` when it is not a built-in video kind.
fn build(kind_id: &str, settings: &Settings) -> Option<Box<dyn Pass>> {
    pack::build(kind_id, settings)
        .or_else(|| aspect::build(kind_id, settings))
        .or_else(|| multipass::build(kind_id, settings))
        .or_else(|| assets::build(kind_id, settings))
        .or_else(|| depth::build(kind_id, settings))
}

/// One built-in video filter with its settings read, ready to draw. It keeps whatever
/// state its kind needs between frames (a video delay's ring of frames), and a
/// multi-pass kind's intermediate layers (`Scratch`).
pub struct VideoFilter {
    kind: String,
    pass: Box<dyn Pass>,
    scratch: Scratch,
    /// Transparent texels the input is grown by on every side before the pass draws.
    pad: u32,
    /// Its settings as the graph stores them, for a kind with pixel-unit settings
    /// (`units`): the pass has them scaled to its input's texels.
    settings: Option<Settings>,
    /// Its kind's pixel-unit settings ([`units::of`]).
    units: &'static [units::Scaled],
    /// The texels per extent pixel the pass's settings are scaled by, across and down.
    scale: [f32; 2],
}

impl VideoFilter {
    /// The filter for `kind_id` with `settings`, complete as the graph stores them. A
    /// missing or mistyped setting reads as its default. `None` when `kind_id` is not a
    /// built-in video filter kind.
    pub fn new(kind_id: &str, settings: &Settings) -> Option<Self> {
        let pass = build(kind_id, settings)?;
        let units = units::of(kind_id);
        Some(Self {
            settings: (!units.is_empty()).then(|| settings.clone()),
            units,
            ..Self::of(kind_id, pass)
        })
    }

    /// A filter of `kind` drawn by `pass`, with no layers kept yet.
    pub(crate) fn of(kind: &str, pass: Box<dyn Pass>) -> Self {
        Self {
            kind: kind.to_owned(),
            pass,
            scratch: Scratch::default(),
            pad: 0,
            settings: None,
            units: &[],
            scale: [1.0, 1.0],
        }
    }

    /// A filter of a kind defined outside this crate (an effect pack), with `settings`
    /// complete as the graph stores them.
    pub fn external(
        kind_id: &str,
        filter: std::sync::Arc<dyn ExternalFilter>,
        settings: &Settings,
    ) -> Self {
        Self::of(kind_id, Box::new(external::External::new(filter, settings)))
    }

    /// A shader source's program, a kind defined outside this crate, with
    /// `settings` complete as the graph stores them. It ignores its input and draws the
    /// program's picture at [`ExternalProgram::size`].
    pub fn program(
        kind_id: &str,
        program: std::sync::Arc<dyn ExternalProgram>,
        settings: &Settings,
    ) -> Self {
        Self::of(kind_id, Box::new(program::Program::new(program, settings)))
    }

    /// Fills a shader source's input slot `slot` with `image` (a scene's composite, the
    /// audio data image), or empties it with `None`, from the next frame. The image must
    /// come from the compositor that draws the filter. Other kinds ignore it.
    pub fn set_input(&mut self, slot: usize, image: Option<std::sync::Arc<crate::Image>>) {
        self.pass.set_input(slot, image);
    }

    /// Hands a shader source its audio levels for the next frame. Other kinds ignore it.
    pub fn set_audio(&mut self, audio: ProgramAudio) {
        self.pass.set_audio(audio);
    }

    /// Hands a shader source that reads the DAW data image what a DAW or MIDI
    /// controller is doing this frame; the image is written again only when
    /// it changed. Other kinds ignore it.
    pub fn set_daw(&mut self, daw: &ProgramDaw) {
        self.pass.set_daw(daw);
    }

    /// Starts a shader source over, as when it is shown again: its `time` and frame
    /// count from 0 and its feedback transparent. Other kinds ignore it.
    pub fn restart(&mut self) {
        self.pass.restart();
    }

    /// The filter's kind ID.
    pub fn kind(&self) -> &str {
        &self.kind
    }

    /// Applies new settings in place, keeping the filter's state. A built-in kind's
    /// pixel-unit settings count in its input's extent (`units`).
    pub fn set_settings(&mut self, settings: &Settings) {
        match &mut self.settings {
            Some(kept) => {
                kept.clone_from(settings);
                self.pass
                    .update(&units::apply(settings, self.units, self.scale));
            }
            None => self.pass.update(settings),
        }
    }

    /// Scales its pixel-unit settings to `input`'s texels per extent pixel, before it
    /// draws over `input`: a blur reaches as far across the picture whatever
    /// texels the image holds. Nothing changes while the scale holds, so a steady input
    /// costs a comparison; a kind with no such settings ignores it.
    pub(crate) fn fit(&mut self, input: &crate::Image) {
        let Some(settings) = &self.settings else {
            return;
        };
        let scale = units::scale_of(input);
        if scale != self.scale {
            self.scale = scale;
            self.pass.update(&units::apply(settings, self.units, scale));
        }
    }

    /// The size this filter draws for an input of `width` by `height`. Most filters keep
    /// the size; aspect ratio reshapes it, which changes the source's reported size for
    /// every placement. An effect that draws outside its input (a drop shadow, an outside
    /// outline, a glow) keeps it, and what falls past the frame is cut,
    /// unless it is padded ([`Self::set_pad`]).
    pub fn output_size(&self, width: u32, height: u32) -> (u32, u32) {
        let grow = |side: u32| side.saturating_add(self.pad.saturating_mul(2));
        self.pass.output_size(grow(width), grow(height))
    }

    /// Grows the input by `pad` transparent texels on every side before the filter
    /// draws, so it sees and keeps that room: 0 (the default) for none. The padding
    /// counts in texels, as the pass's reach does once its settings are scaled
    /// ([`Self::set_settings`]); only an item's effects pad, over a layer placed at
    /// its box's size, whose texels per extent pixel are the scale its pad is worked
    /// out at. An item's
    /// effects pad their layer at the first effect that draws past its input, so the
    /// ones before it frame the item's box itself.
    pub fn set_pad(&mut self, pad: u32) {
        self.pad = pad;
        self.pass.set_pad(pad);
    }

    /// The padding [`Self::set_pad`] set.
    pub(crate) fn pad(&self) -> u32 {
        self.pad
    }

    /// Sets the image an asset or scene-reference filter reads (`apply_lut`'s table,
    /// `image_mask`'s mask, `scene_mask`'s scene layer), or clears it with `None`. The
    /// chain runtime resolves the reference and calls this whenever the image changes,
    /// for a scene every frame. Without one those kinds pass their input through; other
    /// kinds ignore it. The image must come from the compositor that draws the filter.
    pub fn set_reference(&mut self, image: Option<std::sync::Arc<crate::Image>>) {
        self.pass.set_reference(image);
    }

    /// Whether it reads a scene's view depth ([`reads_depth`] of its kind), so the engine
    /// draws one for the scene chain that holds it.
    pub fn reads_depth(&self) -> bool {
        reads_depth(&self.kind)
    }

    /// Hands a depth-aware filter its scene's view depth for the next frame, or `None`
    /// where there is none (a 2D scene, a chain that isn't a scene's): it then passes its
    /// input through. The image must come from the compositor that
    /// draws the filter. Other kinds ignore it.
    pub fn set_depth(&mut self, depth: Option<ViewDepth>) {
        self.pass.set_depth(depth);
    }

    /// Its pass and the pool its scratch layers come from, to draw it.
    pub(crate) fn parts(&mut self) -> (&mut dyn Pass, &mut Scratch) {
        (self.pass.as_mut(), &mut self.scratch)
    }

    /// About how many bytes the filter's scratch layers take, with what was made for
    /// them, for the GPU memory log.
    pub fn scratch_bytes(&self) -> u64 {
        self.scratch.bytes()
    }

    /// The scratch layers it keeps, for tests.
    #[cfg(test)]
    pub(crate) fn scratch(&self) -> &Scratch {
        &self.scratch
    }
}

impl std::fmt::Debug for VideoFilter {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("VideoFilter")
            .field("kind", &self.kind)
            .finish_non_exhaustive()
    }
}
