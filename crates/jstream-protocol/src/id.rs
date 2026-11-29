//! Opaque identifiers and the state revision.
//!
//! IDs are opaque strings on the wire (R-API-002, docs/RULES.md#R-API-002): clients
//! never parse them. Creating edits carry a client-chosen ID, so a batch can refer to an
//! object it creates earlier in the same batch, and an undo can re-create it under the
//! same ID.

use schemars::JsonSchema;
use serde::de::{self, Visitor};
use serde::{Deserialize, Deserializer, Serialize, Serializer};
use std::fmt;
use std::sync::Arc;

/// Defines an opaque string ID newtype with the same API and wire form as the others.
///
/// The text is shared (`Arc<str>`), so cloning an ID costs a reference count, not an
/// allocation: the engine builds keys from IDs many times a frame (one per model and
/// layer it looks up), and each `String` clone was a heap allocation.
macro_rules! opaque_id {
    ($(#[$meta:meta])* $name:ident) => {
        $(#[$meta])*
        #[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
        #[derive(JsonSchema)]
        #[schemars(transparent)]
        pub struct $name(#[schemars(with = "String")] Arc<str>);

        impl $name {
            /// Wraps a string. The protocol layer does not validate it; the engine
            /// rejects IDs it cannot use with `invalid_argument`.
            pub fn new(id: impl Into<String>) -> Self {
                Self(Arc::from(id.into()))
            }

            /// The ID as a string slice.
            pub fn as_str(&self) -> &str {
                &self.0
            }
        }

        impl fmt::Display for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                f.write_str(&self.0)
            }
        }

        impl From<&str> for $name {
            fn from(id: &str) -> Self {
                Self::new(id)
            }
        }

        impl From<String> for $name {
            fn from(id: String) -> Self {
                Self(Arc::from(id))
            }
        }

        impl Serialize for $name {
            fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
                serializer.serialize_str(&self.0)
            }
        }

        impl<'de> Deserialize<'de> for $name {
            fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
                deserializer.deserialize_str(IdVisitor).map(Self)
            }
        }
    };
}

/// Reads an ID's text straight into its shared form: one allocation, not a `String`'s
/// and then the `Arc`'s.
struct IdVisitor;

impl Visitor<'_> for IdVisitor {
    type Value = Arc<str>;

    fn expecting(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("an ID string")
    }

    fn visit_str<E: de::Error>(self, id: &str) -> Result<Self::Value, E> {
        Ok(Arc::from(id))
    }
}

opaque_id!(
    /// A scene in the collection.
    SceneId
);
opaque_id!(
    /// A timeline a scene holds (ADR-0115). Unique across the collection, so an action
    /// names it alone.
    TimelineId
);
opaque_id!(
    /// A show in the collection (ADR-0210): 1 to 64 bytes of ASCII letters, digits, `_`
    /// and `-`.
    ShowId
);
opaque_id!(
    /// A scene item: one placement of a source inside a scene. Unique across scenes.
    ItemId
);
opaque_id!(
    /// A source (capture, media, color, ...). One instance however many scenes use it.
    SourceId
);
opaque_id!(
    /// An output (RTMP(S), recording, virtual camera).
    OutputId
);
opaque_id!(
    /// A filter in one of a source's chains. Unique within its source, not across
    /// sources, so a duplicated source keeps its filters' IDs (ADR-0026).
    FilterId
);
opaque_id!(
    /// An encoder profile in the collection.
    EncoderProfileId
);
opaque_id!(
    /// A video mix in the collection: what an output's video shows.
    VideoMixId
);
opaque_id!(
    /// An installed WASM automation plugin (ADR-0069), chosen by the person who installs
    /// it.
    PluginId
);
opaque_id!(
    /// A folder of the scene list (ADR-0024 §3). Folders organise only.
    FolderId
);
opaque_id!(
    /// A label that sources carry (ADR-0024 §4).
    LabelId
);
opaque_id!(
    /// A paired device: one browser or other client admitted with its own device token
    /// (ADR-0044). Assigned by the server when the device pairs.
    DeviceId
);
opaque_id!(
    /// A transition preset in the collection (ADR-0029).
    TransitionPresetId
);
opaque_id!(
    /// An audio bus in the collection (ADR-0028). [`BusId::master`] names the master
    /// bus, which every collection has.
    BusId
);
opaque_id!(
    /// A connected client, assigned by the server in `welcome`. Undo history and the
    /// audit log are keyed by it.
    ClientId
);
opaque_id!(
    /// Chosen by the client for each request and echoed in its response or error.
    RequestId
);
opaque_id!(
    /// A live-value gesture (ADR-0032): a drag, a fader move or a live dialog. Chosen by
    /// the client that opens it, and unique among that client's open gestures.
    GestureId
);
opaque_id!(
    /// Makes a retried batch safe: the engine applies a batch with a given key at most
    /// once per client and answers a retry with the original result.
    IdempotencyKey
);

impl BusId {
    /// The master bus's ID, `master`: the bus every collection has, which is never
    /// deleted.
    pub fn master() -> Self {
        Self::new(MASTER_BUS)
    }

    /// Whether this is the master bus's ID.
    pub fn is_master(&self) -> bool {
        *self.0 == *MASTER_BUS
    }
}

/// The master bus's ID on the wire.
const MASTER_BUS: &str = "master";

/// The collection state revision.
///
/// Every applied batch increments it by exactly one. Queries report the revision they
/// read, and a batch may name the revision it was computed against (`expected_rev`).
#[derive(
    Clone,
    Copy,
    Debug,
    Default,
    PartialEq,
    Eq,
    PartialOrd,
    Ord,
    Hash,
    Serialize,
    Deserialize,
    JsonSchema,
)]
#[serde(transparent)]
pub struct Rev(pub u64);

impl Rev {
    /// The revision after this one, or `None` on overflow.
    pub fn next(self) -> Option<Rev> {
        self.0.checked_add(1).map(Rev)
    }
}

impl fmt::Display for Rev {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

#[cfg(test)]
mod tests {
    use super::{Rev, SceneId};

    #[test]
    fn a_clone_shares_the_text() {
        let id = SceneId::new("scn_main");
        let copy = id.clone();
        assert!(std::ptr::eq(id.as_str(), copy.as_str()));
    }

    #[test]
    fn an_id_schema_is_a_string() {
        let schema = serde_json::to_value(schemars::schema_for!(SceneId)).expect("schema");
        assert_eq!(schema["type"], "string");
    }

    #[test]
    fn ids_are_bare_strings_on_the_wire() {
        let id = SceneId::new("scn_main");
        assert_eq!(
            serde_json::to_string(&id).ok().as_deref(),
            Some("\"scn_main\"")
        );
        let back: SceneId = serde_json::from_str("\"scn_main\"").expect("parses");
        assert_eq!(back, id);
        assert_eq!(back.to_string(), "scn_main");
    }

    #[test]
    fn rev_is_a_bare_number_and_increments() {
        assert_eq!(serde_json::to_string(&Rev(7)).ok().as_deref(), Some("7"));
        assert_eq!(Rev(7).next(), Some(Rev(8)));
        assert_eq!(Rev(u64::MAX).next(), None);
    }
}
