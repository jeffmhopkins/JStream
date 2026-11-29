//! Errors from creating, updating and running sources.

use jstream_protocol::AssetRoot;

/// Why a source could not be created, updated or asked for a frame.
///
/// No variant carries a host path: an asset is named by the root and path its setting
/// holds, which the client already knows (ADR-0025, docs/adr/0025-typed-settings-kind-descriptors.md).
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum SourceError {
    /// No kind with this ID is registered.
    #[error("unknown source kind `{kind_id}`")]
    UnknownKind {
        /// The kind asked for.
        kind_id: String,
    },
    /// The kind is described, so sources of it can be created in the collection, but
    /// nothing produces its frames yet.
    #[error("the `{kind_id}` source kind is described but not built yet")]
    NotBuilt {
        /// The kind asked for.
        kind_id: String,
    },
    /// The kind is audio-only: the engine records its sources through the platform's
    /// audio I/O ([`AudioTarget`](crate::AudioTarget)), and they make no frames.
    #[error("the `{kind_id}` source kind is audio-only and makes no frames")]
    AudioOnly {
        /// The kind asked for.
        kind_id: String,
    },
    /// The source is a `display` or `window` capture: the platform's capture backend
    /// delivers its frames to the engine's render thread, so it has none to hand out
    /// ([`Source::capture`](crate::Source::capture)).
    #[error("the `{kind_id}` source's frames come from the platform's capture")]
    Captured {
        /// The source's kind.
        kind_id: String,
    },
    /// A setting is missing or doesn't have its descriptor's type. The engine checks
    /// settings before a source exists, so this means a caller skipped that check.
    #[error("setting `{param}`: {reason}")]
    Setting {
        /// The parameter ID.
        param: String,
        /// What is wrong with it.
        reason: String,
    },
    /// An update changed a parameter that isn't `live`; the source has to be created
    /// again with the new settings ([`needs_restart`](crate::needs_restart)).
    #[error("setting `{param}` is not live; the source must be restarted")]
    NotLive {
        /// The parameter that changed.
        param: String,
    },
    /// The asset's root has no folder: an unsaved collection has no `collection`
    /// folder, and an engine may be run without an `app` one.
    #[error("{}", no_root(*root))]
    NoAssetRoot {
        /// The root the reference names.
        root: AssetRoot,
    },
    /// The asset path, once symlinks are resolved, leaves its root.
    #[error("asset `{path}` is outside its {root:?} folder")]
    AssetEscapesRoot {
        /// The root the reference names.
        root: AssetRoot,
        /// The path the reference holds.
        path: String,
    },
    /// The asset could not be read.
    #[error("asset `{path}` could not be read: {}", io_reason(*kind))]
    AssetRead {
        /// The path the reference holds.
        path: String,
        /// What went wrong, without the host path.
        kind: std::io::ErrorKind,
    },
    /// The file's type is not one the image source decodes.
    #[error("asset `{path}` is not a PNG, JPEG, WebP or GIF image")]
    UnsupportedFormat {
        /// The path the reference holds.
        path: String,
    },
    /// The decoder rejected the file.
    #[error("asset `{path}` could not be decoded as {format}: {reason}")]
    Decode {
        /// The path the reference holds.
        path: String,
        /// The format it was decoded as.
        format: &'static str,
        /// The decoder's message.
        reason: String,
    },
    /// The image or its decoded frames are larger than [`Limits`](crate::Limits) allow.
    #[error("asset `{path}` is too large: {what}")]
    TooLarge {
        /// The path the reference holds.
        path: String,
        /// Which limit it passed.
        what: String,
    },
    /// A 3D model file the `model` source can't build (ADR-0107): not valid glTF, a
    /// required extension it can't read, or a model past a cap.
    #[error("asset `{path}` is not a model JStream can draw: {reason}")]
    Model {
        /// The path the reference holds.
        path: String,
        /// What is wrong with it.
        reason: String,
    },
    /// The kind plays through a platform backend the engine wasn't given, such as media
    /// files on a platform without a media backend, or a browser source in an engine
    /// built without browser sources.
    #[error("this engine has no {backend} backend")]
    NoBackend {
        /// The backend, such as "media file" or "browser".
        backend: &'static str,
    },
    /// The browser backend could not open a `browser` source's page.
    #[error(transparent)]
    Browser(#[from] jstream_browser::BrowserError),
    /// A frame could not be built.
    #[error(transparent)]
    Media(#[from] jstream_media::MediaError),
}

/// Why a root has no folder, and what to do about it.
fn no_root(root: AssetRoot) -> String {
    match root {
        AssetRoot::Collection => "the collection hasn't been saved, so it has no folder for its \
             files: save the collection first, or pick the file by its full path"
            .to_owned(),
        AssetRoot::App => "this engine was started without an app asset folder".to_owned(),
        other => format!("no {other:?} asset folder is configured"),
    }
}

/// What a failed read means for the person who picked the file.
fn io_reason(kind: std::io::ErrorKind) -> String {
    use std::io::ErrorKind;
    match kind {
        ErrorKind::NotFound => {
            "no file is there (it may have been moved, renamed or deleted)".to_owned()
        }
        ErrorKind::PermissionDenied => "JStream isn't allowed to read it".to_owned(),
        ErrorKind::IsADirectory => "it is a folder, not a file".to_owned(),
        ErrorKind::UnexpectedEof => "it ended early: it is cut short".to_owned(),
        other => other.to_string(),
    }
}
