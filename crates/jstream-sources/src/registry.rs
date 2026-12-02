//! The kind registry: every source kind by ID, for `kind.list`, `kind.describe` and
//! creating sources.

use crate::audio;
use crate::backdrop::BackdropKind;
use crate::browser::BrowserKind;
use crate::capture::CaptureKind;
use crate::chat::ChatKind;
use crate::color::ColorKind;
use crate::fog_card::FogCardKind;
use crate::image::ImageKind;
use crate::light::LightKind;
use crate::media::MediaKind;
use crate::midi::{BeatKind, CcKind, KeyboardKind, PadsKind, ParticlesKind, PianoRollKind};
use crate::model::{ModelKind, ModelTextureKind};
use crate::probe::ProbeKind;
use crate::scope::{SpectrumKind, WaveformKind};
use crate::shape::ShapeKind;
use crate::text::TextKind;
use crate::timer::TimerKind;
use crate::youtube_chat::YoutubeChatKind;
use crate::{Context, Source, SourceError, SourceKind};
use jstream_protocol::{KindDescriptor, Settings};
use std::collections::BTreeMap;

/// Every source kind the engine knows, keyed and ordered by kind ID.
pub struct Registry {
    kinds: BTreeMap<String, Box<dyn SourceKind>>,
}

impl Registry {
    /// The built-in kinds (ADR-0140, docs/adr/0140-source-types-and-decoding-scope-v3.md).
    /// `backdrop`, `browser`, `chat_message`, `color`, `fog_card`, `image`, `media`, `model_texture` (ADR-0300), `shape`, `text`, `timer`, `waveform`,
    /// `spectrum`, `youtube_chat` and the MIDI kinds (`midi_keyboard`, `midi_piano_roll`,
    /// `midi_pads`, `midi_particles`, `midi_beat`, `midi_cc`) produce frames (`browser` and its `youtube_chat`
    /// preset through the injected backend, on the GPU). `display` and `window` say what
    /// the platform captures ([`Source::capture`]), and so do `webcam`, a webcam or
    /// capture card, and `spout`, a Spout sender on Windows (ADR-0317). `audio_input`, `desktop_audio`, `app_audio` and `network_audio` are audio-only: the
    /// engine records them, and `create` fails with [`SourceError::AudioOnly`].
    pub fn builtin() -> Self {
        let mut kinds: BTreeMap<String, Box<dyn SourceKind>> = BTreeMap::new();
        let mut add = |kind: Box<dyn SourceKind>| {
            kinds.insert(kind.descriptor().kind_id.clone(), kind);
        };
        add(Box::new(BackdropKind::new()));
        add(Box::new(BrowserKind::new()));
        add(Box::new(YoutubeChatKind::new()));
        add(Box::new(ColorKind::new()));
        add(Box::new(FogCardKind::new()));
        add(Box::new(CaptureKind::display()));
        add(Box::new(CaptureKind::window()));
        add(Box::new(CaptureKind::webcam()));
        add(Box::new(CaptureKind::spout()));
        add(Box::new(crate::grid::GridKind::new()));
        add(Box::new(ImageKind::new()));
        add(Box::new(LightKind::new()));
        add(Box::new(MediaKind::new()));
        add(Box::new(crate::remote_camera::RemoteCameraKind::new()));
        add(Box::new(KeyboardKind::new()));
        add(Box::new(PianoRollKind::new()));
        add(Box::new(PadsKind::new()));
        add(Box::new(ParticlesKind::new()));
        add(Box::new(BeatKind::new()));
        add(Box::new(CcKind::new()));
        add(Box::<ModelKind>::default());
        add(Box::new(ModelTextureKind::new()));
        add(Box::new(ProbeKind::new()));
        add(Box::new(ShapeKind::new()));
        add(Box::new(TextKind::new()));
        add(Box::new(TimerKind::new()));
        add(Box::new(WaveformKind::new()));
        add(Box::new(SpectrumKind::new()));
        add(Box::new(ChatKind::new()));
        for kind in audio::kinds() {
            add(Box::new(kind));
        }
        Self { kinds }
    }

    /// Every kind's descriptor, ordered by kind ID: what the engine's graph validates
    /// settings against.
    pub fn descriptors(&self) -> Vec<KindDescriptor> {
        self.kinds
            .values()
            .map(|k| k.descriptor().clone())
            .collect()
    }

    /// One kind's descriptor.
    pub fn descriptor(&self, kind_id: &str) -> Option<&KindDescriptor> {
        self.kinds.get(kind_id).map(|k| k.descriptor())
    }

    /// Creates a source of `kind_id` from a complete settings map, as the graph stores
    /// it. This may block on reading and decoding an asset.
    ///
    /// # Errors
    /// [`SourceError::UnknownKind`] for an unregistered kind, and the kind's own errors.
    pub fn create(
        &self,
        kind_id: &str,
        settings: &Settings,
        ctx: &Context,
    ) -> Result<Box<dyn Source>, SourceError> {
        self.kinds
            .get(kind_id)
            .ok_or_else(|| SourceError::UnknownKind {
                kind_id: kind_id.to_owned(),
            })?
            .create(settings, ctx)
    }

    /// Whether a `kind_id` source built from `new` in place of one running with `old`
    /// keeps the old one's time zero ([`SourceKind::keeps_time`]). `false` for an
    /// unregistered kind.
    pub fn keeps_time(&self, kind_id: &str, old: &Settings, new: &Settings) -> bool {
        self.kinds
            .get(kind_id)
            .is_some_and(|k| k.keeps_time(old, new))
    }
}

impl std::fmt::Debug for Registry {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_list().entries(self.kinds.keys()).finish()
    }
}
