//! The audio sources a collection starts with (ADR-0276): the system's default input
//! and what its default output plays, each an ordinary `audio_input` or `desktop_audio`
//! source on the master bus, so the Mixer shows them and the person can change, mute or
//! delete them like any other. Before, the program recorded both without a source while
//! the collection had no audio-only source, and nothing showed or controlled them.

use crate::apply::apply_edit;
use crate::model::Graph;
use jstream_protocol::{Edit, Settings, SourceId, SourceKind};
use std::collections::BTreeSet;

/// The built-in audio-only kinds: a collection with a source of any of them records
/// what the person chose, so it gains no default audio.
pub const AUDIO_ONLY_KINDS: [&str; 4] =
    ["audio_input", "desktop_audio", "app_audio", "network_audio"];

/// The default audio sources: ID, name and kind, each following the system's default
/// device (an empty `device`).
pub const DEFAULT_AUDIO: [(&str, &str, &str); 2] = [
    ("microphone", "Microphone", "audio_input"),
    ("desktop_audio", "Desktop audio", "desktop_audio"),
];

impl Graph {
    /// This graph with the default audio sources ([`DEFAULT_AUDIO`]) when it has no
    /// audio-only source ([`AUDIO_ONLY_KINDS`]); else unchanged. Each follows the
    /// system's default device, `always`, sent to the master at 0 dB, as a new audio
    /// source is. A kind the graph doesn't describe, or an ID already taken, is
    /// skipped. The revision stays as it is: it is what a new collection starts with,
    /// not an edit, so there is nothing to undo.
    #[must_use]
    pub fn with_default_audio(mut self) -> Graph {
        let has_audio = self.state.sources.values().any(|source| {
            matches!(&source.kind, SourceKind::Builtin { kind } if AUDIO_ONLY_KINDS.contains(&kind.as_str()))
        });
        if has_audio {
            return self;
        }
        for (id, name, kind) in DEFAULT_AUDIO {
            let source_id = SourceId::new(id);
            if !self.kinds.contains_key(kind) || self.state.sources.contains_key(&source_id) {
                continue;
            }
            let edit = Edit::SourceCreate {
                source_id,
                name: name.to_owned(),
                kind: SourceKind::Builtin {
                    kind: kind.to_owned(),
                },
                settings: Settings::default(),
                duplicated_from: None,
            };
            // A failed create changes nothing: the source checks come before it inserts.
            let _ = apply_edit(&mut self.state, &self.kinds, &edit, 0, &BTreeSet::new());
        }
        self
    }
}

#[cfg(test)]
mod tests {
    use super::{AUDIO_ONLY_KINDS, DEFAULT_AUDIO};
    use crate::Graph;
    use jstream_protocol::{
        AudioFollow, BusId, Edit, Finite32, KindCategory, KindDescriptor, SourceId, SourceKind,
    };

    fn audio_kind(kind_id: &str) -> KindDescriptor {
        KindDescriptor {
            kind_id: kind_id.into(),
            category: KindCategory::Source,
            name: kind_id.into(),
            version: 1,
            video: false,
            audio: true,
            max_outset_px: None,
            params: vec![],
        }
    }

    fn graph() -> Graph {
        Graph::new().with_kinds(AUDIO_ONLY_KINDS.map(audio_kind))
    }

    #[test]
    fn a_new_collection_hears_the_default_devices_through_sources() {
        let graph = graph().with_default_audio();
        assert_eq!(graph.rev(), Graph::new().rev());
        for (id, name, kind) in DEFAULT_AUDIO {
            let id = SourceId::new(id);
            let source = graph.state().source(&id).expect("a default audio source");
            assert_eq!(source.name(), name);
            assert_eq!(source.kind(), &SourceKind::Builtin { kind: kind.into() });
            assert_eq!(source.audio().map(|a| a.follow), Some(AudioFollow::Always));
            assert_eq!(
                graph.state().sends.get(&(BusId::master(), id)),
                Some(&Finite32::ZERO)
            );
        }
    }

    #[test]
    fn a_collection_with_audio_or_without_the_kinds_gains_none() {
        let mut chosen = graph();
        chosen
            .apply(
                &[Edit::SourceCreate {
                    source_id: SourceId::new("daw"),
                    name: "DAW".into(),
                    kind: SourceKind::Builtin {
                        kind: "network_audio".into(),
                    },
                    settings: Default::default(),
                    duplicated_from: None,
                }],
                None,
            )
            .expect("a network audio source");
        let before = chosen.state().clone();
        assert_eq!(chosen.with_default_audio().state(), &before);
        let bare = Graph::new();
        let before = bare.state().clone();
        assert_eq!(bare.with_default_audio().state(), &before);
    }
}
