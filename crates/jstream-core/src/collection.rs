//! The collection file: loaded when the host names it, and written only when someone
//! saves. Every change in between goes to a recovery file instead.
//!
//! `jstream-graph` turns the collection into versioned JSON and back
//! ([`Graph::to_collection_json`], [`Graph::with_collection_json`]); this module does the
//! file system part. A write replaces the file atomically: the JSON goes to a temporary
//! file beside it, which is flushed to disk and then renamed over the old file, so a
//! crash or a full disk leaves either the old collection or the new one, never a torn
//! file.
//!
//! - **The project file** holds what was last saved: `collection.save`,
//!   `collection.save_as`, `collection.new`, or the file the host named being created
//!   at start. Nothing else writes it, and an open only reads it.
//! - **The recovery file** holds the unsaved changes. When the host names a recovery
//!   folder, every change that leaves the collection different from the project file
//!   writes it there, named by the project's key scope (a hash of its path,
//!   [`key_scope`](crate::projects::key_scope)), and a change that makes them the same
//!   again (an undo back to it, a save, a revert) removes it. So after a crash or a quit
//!   without saving, the file there is the work the project file lacks, and the next
//!   open of that project restores it, marked unsaved and recovered.
//! - **Unsaved** compares contents, not revisions: the collection's JSON with its `rev`
//!   left out ([`content`]). An undo back to the saved collection is saved again, and a
//!   change that moves only `rev` changes nothing.
//!
//! # Collection file
//!
//! `Engine::with_collection_file(path)` loads the collection from `path` (`jstream-graph`'s
//! `Graph::with_collection_json`, checked against the engine's kinds) and replaces the
//! engine's collection and `rev` with it; the outputs' runtime state follows, so a loaded
//! output is `stopped`. With no file at `path` it saves the current collection there at
//! once, with `Graph::with_sample_labels`'s four labels when it has none and
//! `Graph::with_default_recording`'s `recording` output when it has no recording output,
//! still at its `rev`, and keeps that as the engine's collection, so the file and the
//! engine agree and an unwritable path fails at startup rather than at the first change. A
//! file that doesn't read or load is refused with `CollectionFileError` (`Read`, `Load` or
//! `Create`, each naming the path but never the contents) and left as it is. A loaded
//! collection's channels, bindings and triggers are followed at once (the `jstream-values`
//! thread starts with it), as an opened one's are. It is configured before `connect`, like
//! the other builders.
//!
//! The file is written only when someone saves it: `collection.save`
//! (`Engine::save_collection_file`), `collection.save_as`, `collection.new`, and the start
//! above that creates a missing file. After each applied batch, undo or redo,
//! `Engine::execute` takes the change in (`Engine::autosave`) before the call returns: it
//! takes the collection file's mutex, then the collection lock only long enough to
//! serialize the graph, and works with only the file's mutex held, so one whose `rev` it
//! has already seen does nothing. `CollectionFile::changed` hashes the JSON with its
//! top-level `rev` left out (`collection::content`) and compares it with the file's: a
//! different collection is *unsaved*, the same one (an undo back to it) saved again. The
//! show scene marker is in the file but is no revision, so `Engine::set_show_scene` takes
//! it in whatever the `rev` (`Shared::save_marker`). When the unsaved flag changes, every
//! client gets `collection.unsaved_changed`, and `collection.info` reports it with
//! `recovered`. `Engine::collection_unsaved` answers it for a host.
//!
//! **Recovery file.** With a folder named (`Engine::with_recovery_folder`, before
//! `with_collection_file`), an unsaved collection is also written to
//! `<folder>/<key scope>.json`, the scope being the project path's hash
//! (`collection::recovery_path`), once per different content; a save, a revert, a change
//! back to the saved collection or `Engine::discard_unsaved` (a host's quit without saving)
//! removes it. Loading a project (`CollectionFile::open` at start, `CollectionFile::load`
//! for `collection.open`) reads its recovery file too and, when it loads and differs from
//! the file, uses it as the collection, unsaved and *recovered*, at the later of the two
//! `rev`s; one that doesn't load is logged and left, and one equal to the file is removed.
//! A failed write of the recovery file is logged at `error` and leaves the call's result as
//! it is.
//!
//! Every write is atomic: a temporary `.<name>.<pid>.tmp` beside the file, flushed to disk,
//! renamed over it, and on Unix the directory flushed too. The temporary file is user-only
//! (mode `0600` on Unix, a protected DACL for SYSTEM and the user on Windows, which the
//! rename keeps), so a file that only inherited its folder's ACL is replaced by a private
//! one at the first save; it is not checked on load. A failed `collection.save` is
//! `action_failed` with the path and the OS error, removes the temporary file, and leaves
//! the changes unsaved. Undo history, idempotency keys and the program and preview scenes
//! are not saved (see *Program scene*).
//!
//! `jstream-daemon`'s `--collection` option turns this on (see `jstream-daemon`).

use jstream_graph::{Graph, LoadError};
use jstream_protocol::Rev;
use std::fs;
use std::io::{self, Write as _};
use std::path::{Path, PathBuf};

/// Why [`Engine::with_collection_file`](crate::Engine::with_collection_file) could not
/// load or create the collection file. Each names the file; none quotes its contents.
#[derive(Debug, thiserror::Error)]
#[non_exhaustive]
pub enum CollectionFileError {
    /// The file exists but could not be read.
    #[error("cannot read the collection file {}: {source}", path.display())]
    Read {
        /// The file.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
    /// The file was read but holds no collection this engine can load. It is left as
    /// it is.
    #[error("cannot load the collection file {}: {source}", path.display())]
    Load {
        /// The file.
        path: PathBuf,
        /// What is wrong with it.
        source: LoadError,
    },
    /// The file did not exist, and creating it failed.
    #[error("cannot create the collection file {}: {source}", path.display())]
    Create {
        /// The file.
        path: PathBuf,
        /// The OS error.
        source: io::Error,
    },
}

/// The open project: its file, what the file holds, and its unsaved changes.
pub(crate) struct CollectionFile {
    path: PathBuf,
    /// The content of the project file as last loaded or written ([`content`]).
    saved: blake3::Hash,
    /// The last `rev` looked at, so a change call that moved no `rev` costs nothing.
    seen: Rev,
    /// Where this project's unsaved changes are kept, when the host named a folder.
    recovery: Option<PathBuf>,
    /// The content the recovery file holds now, or `None` while there is none.
    written: Option<blake3::Hash>,
    /// Whether the collection differs from the project file.
    unsaved: bool,
    /// Whether the unsaved changes were restored from the recovery file when the
    /// project opened, and nothing has changed since.
    recovered: bool,
}

/// The content of collection `json` from [`Graph::to_collection_json`], `rev` left
/// out, as a hash: two collections that differ only in `rev` have the same content. The
/// top-level `rev` is the file's second field, after `schema_version`, so its first
/// `"rev":` is the top level's.
pub(crate) fn content(json: &str) -> blake3::Hash {
    let mut hasher = blake3::Hasher::new();
    match json.find("\"rev\":") {
        Some(at) => {
            let after = at + "\"rev\":".len();
            let rest = json[after..].trim_start_matches(' ');
            let digits = rest.len() - rest.trim_start_matches(|c: char| c.is_ascii_digit()).len();
            hasher.update(&json.as_bytes()[..at]);
            hasher.update(&rest.as_bytes()[digits..]);
        }
        None => {
            hasher.update(json.as_bytes());
        }
    }
    hasher.finalize()
}

/// Where the recovery file of the project at `path` goes in `folder`.
pub(crate) fn recovery_path(folder: &Path, path: &Path) -> PathBuf {
    folder.join(format!("{}.json", crate::projects::key_scope(path)))
}

impl CollectionFile {
    /// The project at `path`, whose file holds `graph` as it is now, clean.
    fn clean(path: PathBuf, graph: &Graph, recovery: Option<&Path>) -> CollectionFile {
        let recovery = recovery.map(|folder| recovery_path(folder, &path));
        CollectionFile {
            path,
            saved: content(&graph.to_collection_json()),
            seen: graph.rev(),
            recovery,
            written: None,
            unsaved: false,
            recovered: false,
        }
    }

    /// The folder the file is in, which `collection` asset references are relative to.
    pub(crate) fn folder(&self) -> Option<&Path> {
        match self.path.parent() {
            Some(parent) if parent.as_os_str().is_empty() => Some(Path::new(".")),
            parent => parent,
        }
    }

    /// Loads the collection at `path` into a copy of `graph` (whose kinds check its
    /// sources), or, when there is no file there, creates it: `graph` with the sample
    /// labels when it has none yet ([`Graph::with_sample_labels`]), the default
    /// recording output when it has no recording output
    /// ([`Graph::with_default_recording`]) and the default audio sources when
    /// it has no audio-only source ([`Graph::with_default_audio`]), saved
    /// there. A loaded project's recovery file in `recovery` is restored
    /// ([`load`](Self::load)).
    pub(crate) fn open(
        path: PathBuf,
        graph: &Graph,
        recovery: Option<&Path>,
    ) -> Result<(CollectionFile, Graph), CollectionFileError> {
        match fs::read_to_string(&path) {
            Ok(json) => match graph.clone().with_collection_json(&json) {
                Ok(loaded) => Ok(Self::loaded(path, loaded, graph, recovery, true)),
                Err(source) => Err(CollectionFileError::Load { path, source }),
            },
            Err(err) if err.kind() == io::ErrorKind::NotFound => {
                let graph = graph
                    .clone()
                    .with_sample_labels()
                    .with_default_recording()
                    .with_default_audio();
                match write_atomically(&path, graph.to_collection_json().as_bytes()) {
                    Ok(()) => {
                        let mut file = Self::clean(path, &graph, recovery);
                        // A recovery file of an earlier project at this path is not
                        // this one's.
                        file.discard_recovery();
                        Ok((file, graph))
                    }
                    Err(source) => Err(CollectionFileError::Create { path, source }),
                }
            }
            Err(source) => Err(CollectionFileError::Read { path, source }),
        }
    }

    /// The project in the file at `path`, loaded into a copy of `graph` (whose kinds
    /// check its sources), for `collection.open` and `collection.revert`.
    /// Unlike [`open`](Self::open), a missing file is an error, and nothing is
    /// created or written. With `restore`, the project's recovery file in `recovery`,
    /// when there is one that loads and differs from the file, is the collection
    /// returned, marked unsaved and recovered; without it, or when it doesn't load or
    /// holds the file's collection, it is removed.
    pub(crate) fn load(
        path: &Path,
        graph: Graph,
        recovery: Option<&Path>,
        restore: bool,
    ) -> Result<(CollectionFile, Graph), CollectionFileError> {
        let json = fs::read_to_string(path).map_err(|source| CollectionFileError::Read {
            path: path.to_path_buf(),
            source,
        })?;
        let loaded = graph
            .clone()
            .with_collection_json(&json)
            .map_err(|source| CollectionFileError::Load {
                path: path.to_path_buf(),
                source,
            })?;
        Ok(Self::loaded(
            path.to_path_buf(),
            loaded,
            &graph,
            recovery,
            restore,
        ))
    }

    /// The project at `path` whose file holds `loaded`, with its recovery file restored
    /// over it when `restore` and there is one that differs (into a copy of `kinds`, the
    /// graph whose kinds check it), or removed otherwise.
    fn loaded(
        path: PathBuf,
        loaded: Graph,
        kinds: &Graph,
        recovery: Option<&Path>,
        restore: bool,
    ) -> (CollectionFile, Graph) {
        let mut file = Self::clean(path, &loaded, recovery);
        let Some(recovery) = file.recovery.clone() else {
            return (file, loaded);
        };
        let restored = if restore {
            match fs::read_to_string(&recovery) {
                Ok(json) => match kinds.clone().with_collection_json(&json) {
                    Ok(restored) => Some(restored),
                    Err(err) => {
                        tracing::warn!(path = %recovery.display(), error = %err, "the unsaved changes of a project did not load, so they were not restored");
                        None
                    }
                },
                Err(err) if err.kind() == io::ErrorKind::NotFound => None,
                Err(err) => {
                    tracing::warn!(path = %recovery.display(), error = %err, "the unsaved changes of a project could not be read, so they were not restored");
                    None
                }
            }
        } else {
            None
        };
        match restored {
            Some(restored) => {
                let changes = content(&restored.to_collection_json());
                if changes == file.saved {
                    file.discard_recovery();
                    return (file, loaded);
                }
                // Revisions never go back: a client's `expected_rev` from before the
                // crash can't match a different state.
                let rev = restored.rev().max(loaded.rev());
                let restored = restored.with_rev(rev);
                tracing::info!(path = %file.path.display(), "restored the unsaved changes of a project");
                file.seen = rev;
                file.written = Some(changes);
                file.unsaved = true;
                file.recovered = true;
                (file, restored)
            }
            None => {
                file.discard_recovery();
                (file, loaded)
            }
        }
    }

    /// Writes `graph` to a new file at `path`, failing with `AlreadyExists` if anything
    /// is there, so `collection.new` and `collection.save_as` never replace a file.
    /// The check and the create are one step. A write that fails after
    /// the create removes the file again. The project is clean.
    pub(crate) fn create_new(
        path: PathBuf,
        graph: &Graph,
        recovery: Option<&Path>,
    ) -> io::Result<CollectionFile> {
        let mut file = crate::private_file::create_new(&path)?;
        let written = file
            .write_all(graph.to_collection_json().as_bytes())
            .and_then(|()| file.sync_all());
        drop(file);
        if let Err(err) = written {
            let _ = fs::remove_file(&path);
            return Err(err);
        }
        sync_folder(&path);
        let mut file = Self::clean(path, graph, recovery);
        file.discard_recovery();
        Ok(file)
    }

    /// The last `rev` looked at by [`changed`](Self::changed) or written.
    pub(crate) fn seen(&self) -> Rev {
        self.seen
    }

    /// Whether the collection differs from the project file.
    pub(crate) fn unsaved(&self) -> bool {
        self.unsaved
    }

    /// Whether the unsaved changes were restored from the recovery file when the project
    /// opened, and nothing has changed since.
    pub(crate) fn recovered(&self) -> bool {
        self.recovered
    }

    /// Takes in `json`, the collection at `rev` after a change: unsaved when its content
    /// differs from the project file, and written to the recovery file then (when there
    /// is one and it doesn't hold this content already), or the recovery file removed
    /// when it is the same. Returns whether the unsaved flag changed.
    ///
    /// # Errors
    /// The recovery file could not be written; the collection is unsaved all the same.
    pub(crate) fn changed(&mut self, rev: Rev, json: &str) -> io::Result<bool> {
        self.seen = self.seen.max(rev);
        let now = content(json);
        let was = self.unsaved;
        if self.written != Some(now) {
            self.recovered = false;
        }
        if now == self.saved {
            self.unsaved = false;
            self.discard_recovery();
            return Ok(was);
        }
        self.unsaved = true;
        let flipped = !was;
        if let Some(recovery) = &self.recovery
            && self.written != Some(now)
        {
            if let Some(folder) = recovery.parent() {
                fs::create_dir_all(folder)?;
            }
            write_atomically(recovery, json.as_bytes())?;
            self.written = Some(now);
        }
        Ok(flipped)
    }

    /// Writes `json`, the collection at `rev`, over the project file, which then holds
    /// every change: the project is clean and its recovery file is removed. Returns
    /// whether it was unsaved.
    ///
    /// # Errors
    /// The file could not be written; it and the unsaved changes are as they were.
    pub(crate) fn save(&mut self, rev: Rev, json: &str) -> io::Result<bool> {
        write_atomically(&self.path, json.as_bytes())?;
        self.saved = content(json);
        self.seen = self.seen.max(rev);
        self.recovered = false;
        let was = self.unsaved;
        self.unsaved = false;
        self.discard_recovery();
        Ok(was)
    }

    /// Removes the recovery file, so no later open restores the unsaved changes: for a
    /// quit without saving, and once the changes are saved or discarded. A failure is
    /// logged.
    pub(crate) fn discard_recovery(&mut self) {
        self.written = None;
        let Some(recovery) = &self.recovery else {
            return;
        };
        match fs::remove_file(recovery) {
            Ok(()) => {}
            Err(err) if err.kind() == io::ErrorKind::NotFound => {}
            Err(err) => {
                tracing::warn!(path = %recovery.display(), error = %err, "the recovery file of a project was not removed");
            }
        }
    }

    /// The file's path.
    pub(crate) fn path(&self) -> &Path {
        &self.path
    }
}

/// Replaces `path` with `bytes` atomically: writes a temporary file in the same
/// directory, flushes it to disk, renames it over `path` (`std`'s rename replaces an
/// existing file on Windows too), and on Unix flushes the directory so the rename
/// itself survives a power cut. A failure up to the rename removes the temporary file,
/// leaves `path` as it was and is returned. Once the rename is done the file holds the
/// new collection, so a failed directory flush is only logged at `warn`. The new file is
/// user-only, like the daemon's other files: mode `0600` on Unix, a protected DACL for
/// SYSTEM and the user on Windows, which the rename keeps.
///
/// The temporary name carries the process ID, so two processes saving one path don't
/// share it. Within a process, the engine's saves to one file are serialized by its
/// lock; two engines saving the same path would overwrite each other's collections
/// anyway, so that is not a supported setup.
pub(crate) fn write_atomically(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let name = path
        .file_name()
        .ok_or_else(|| io::Error::new(io::ErrorKind::InvalidInput, "the path names no file"))?;
    let mut tmp_name = std::ffi::OsString::from(".");
    tmp_name.push(name);
    tmp_name.push(format!(".{}.tmp", std::process::id()));
    let tmp = path.with_file_name(tmp_name);
    let written = write_new(&tmp, bytes).and_then(|()| fs::rename(&tmp, path));
    if written.is_err() {
        let _ = fs::remove_file(&tmp);
        return written;
    }
    sync_folder(path);
    Ok(())
}

/// On Unix, flushes the folder `path` is in, so a new name in it survives a power cut.
/// The file is already written, so a failure is only logged at `warn`.
fn sync_folder(path: &Path) {
    #[cfg(unix)]
    {
        let dir = match path.parent() {
            Some(dir) if !dir.as_os_str().is_empty() => dir,
            _ => Path::new("."),
        };
        if let Err(err) = fs::File::open(dir).and_then(|dir| dir.sync_all()) {
            tracing::warn!(
                path = %path.display(),
                error = %err,
                "file saved, but its directory was not flushed to disk"
            );
        }
    }
    #[cfg(not(unix))]
    let _ = path;
}

/// Writes `bytes` to a new user-only file at `path`, replacing a temporary file a
/// save that crashed left there (one of a process with this ID, which the name carries).
/// The replacement is created anew, so it never keeps the old file's ACL.
fn write_new(path: &Path, bytes: &[u8]) -> io::Result<()> {
    let mut file = match crate::private_file::create_new(path) {
        Err(err) if err.kind() == io::ErrorKind::AlreadyExists => {
            fs::remove_file(path)?;
            crate::private_file::create_new(path)?
        }
        opened => opened?,
    };
    file.write_all(bytes)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::{content, write_atomically};

    #[test]
    fn content_leaves_out_the_rev_alone() {
        let graph = jstream_graph::Graph::new();
        let at_0 = graph.to_collection_json();
        let at_7 = graph
            .clone()
            .with_rev(jstream_protocol::Rev(7))
            .to_collection_json();
        assert_ne!(at_0, at_7);
        assert!(at_7.contains("\"rev\": 7"), "{at_7}");
        assert_eq!(content(&at_0), content(&at_7));
        let canvas = at_7.replacen("\"canvas\"", "\"canvas2\"", 1);
        assert_ne!(content(&canvas), content(&at_7));
    }

    #[test]
    fn a_stale_temporary_file_is_replaced() {
        let dir = std::env::temp_dir().join(format!(
            "jstream-core-collection-tmp-{}",
            std::process::id()
        ));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("temp dir");
        let path = dir.join("c.json");
        let tmp = dir.join(format!(".c.json.{}.tmp", std::process::id()));
        std::fs::write(&tmp, b"left by a crashed save").expect("stale tmp");
        write_atomically(&path, b"{}").expect("saved");
        assert_eq!(std::fs::read(&path).expect("read"), b"{}");
        assert!(!tmp.exists());
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            let mode = std::fs::metadata(&path).expect("meta").permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}
