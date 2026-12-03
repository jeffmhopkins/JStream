//! The source and filter kinds the engine describes (`kind.list`, `kind.describe`) and validates
//! settings against: the
//! descriptors of `jstream-sources`' built-in registry, the audio filter kinds of
//! [`crate::filters`], and `jstream-render`'s built-in video filter kinds, which
//! [`crate::chain`] runs, depth-aware ones included, and the follow camera's
//! `follow_pointer`, which drives its scene's camera and draws nothing. The
//! effect packs' video filter kinds are added as their packs
//! load ([`crate::effect_packs`]), and the CLAP kinds after a scan.
//!
//! Frames still come from `Engine::set_source_frame`; rendering sources from the
//! registry is the next step.
//!
//! # Kinds
//!
//! **Kinds** (`kinds.rs`): the built-in kinds the graph validates settings against and
//! `kind.list` reports: the source kinds of `jstream-sources`' built-in registry, the audio
//! filter kinds, `jstream-render`'s video filter kinds, its depth-aware ones (`depth_fog`,
//! and `ambient_occlusion`, `volumetric_fog`, `floor_reflection` and `depth_bloom`)
//! included, since the chains draw the view depth they read, and `follow_pointer`, the
//! follow camera, which drives its scene's camera and draws nothing. Its test snapshots
//! them all (`schema/kinds.snap`, an `insta` snapshot, as `jstream-sources` and
//! `jstream-render` do for theirs), so a change to an audio filter's settings is reviewed
//! like an API diff. The CLAP kinds a scan adds aren't in it.
//! `INSTA_UPDATE=always cargo test -p jstream-core --lib kinds` rewrites it.

use jstream_protocol::KindDescriptor;

/// Every built-in kind, ordered by ID: the source kinds, the audio filter kinds and the
/// video filter kinds, merged.
pub(crate) fn builtin() -> Vec<KindDescriptor> {
    let mut kinds = jstream_sources::Registry::builtin().descriptors();
    kinds.extend(crate::filters::descriptors());
    kinds.extend(jstream_render::video_filter_descriptors());
    // The depth-aware kinds, whose view depth the chains draw.
    kinds.extend(jstream_render::depth_filter_descriptors());
    kinds.push(jstream_protocol::follow_pointer_descriptor());
    kinds.sort_by(|a, b| a.kind_id.cmp(&b.kind_id));
    kinds
}

#[cfg(test)]
mod tests {
    use super::builtin;
    use jstream_protocol::parity;
    use std::collections::BTreeSet;

    #[test]
    fn ids_are_sorted_and_unique_and_defaults_are_valid() {
        let kinds = builtin();
        let ids: Vec<&str> = kinds.iter().map(|k| k.kind_id.as_str()).collect();
        let mut sorted = ids.clone();
        sorted.sort_unstable();
        sorted.dedup();
        assert_eq!(ids, sorted);
        for kind in &kinds {
            let params: BTreeSet<&str> = kind.params.iter().map(|p| p.id.as_str()).collect();
            assert_eq!(params.len(), kind.params.len(), "{}", kind.kind_id);
            for p in &kind.params {
                assert_eq!(p.check(&p.default), Ok(()), "{}.{}", kind.kind_id, p.id);
            }
        }
    }

    /// The shared parity collection needs its kinds described exactly as the fixture
    /// does, so every implementation reports the same settings. Its audio kind, `mic`, is
    /// not a built-in kind; the engine's parity tests add it themselves.
    #[test]
    fn parity_kinds_are_builtin() {
        let kinds = builtin();
        for kind in parity::kinds().into_iter().filter(|k| !k.audio) {
            assert!(kinds.contains(&kind), "{}", kind.kind_id);
        }
    }

    /// Every built-in kind's descriptor, as `kind.list` serves it, snapshot-tested
    /// ("Kinds get their own snapshot"; #635): adding or changing a kind changes
    /// no protocol schema, so this diff is where the audio filter kinds' settings, which
    /// no other crate snapshots, are reviewed like an API. Regenerate it with
    /// `INSTA_UPDATE=always cargo test -p jstream-core --lib kinds`.
    #[test]
    fn builtin_kinds_snapshot() {
        let kinds = serde_json::to_string_pretty(&builtin()).expect("descriptors serialize");
        insta::with_settings!({
            snapshot_path => "../schema",
            prepend_module_to_snapshot => false,
            omit_expression => true,
        }, {
            insta::assert_snapshot!("kinds", kinds);
        });
    }
}
