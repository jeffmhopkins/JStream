//! Hot reload: a watcher over a folder of pack folders, polled by its owner.
//!
//! Each [`PackWatcher::poll`] lists the pack folders (sub-folders holding an
//! `effect.toml`) and stamps each one's manifest and the shader files that manifest
//! named when it was last read, by modification time and size (or absence). A folder
//! whose stamp changed is reloaded, and the poll reports which kinds appeared,
//! changed or disappeared, for the engine's `kind.changed` events (ADR-0025). A reload
//! that fails keeps the last good version of the pack live and reports the error once,
//! so a half-saved shader never takes an effect off the air. A load that panics (naga
//! parsing or validating a pack's WGSL, which is untrusted) is caught around that one
//! pack, which loads on a [`LOAD_THREAD`] of its own, and counts as a load that failed,
//! so the other packs keep loading and the poll keeps every change it found. A folder refused because another folder holds its pack
//! ID is retried in the poll that frees the ID.
//!
//! Polling, not OS notifications: it needs no dependency and behaves the same on every
//! platform and file system, and a pack is a handful of small files. The cost is the
//! poll interval's latency, and an edit that keeps a file's size within the file
//! system's timestamp resolution (two seconds on FAT) is seen only on the next change.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

use crate::error::PackError;
use crate::pack::{Effect, MANIFEST, Pack};
use crate::source::ShaderSource;
use jstream_render::{ProgramImage, ProgramPass};

/// A poll interval that feels immediate to someone editing a shader.
pub const DEFAULT_POLL_INTERVAL: Duration = Duration::from_millis(500);

/// What happened to one kind in a poll.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum KindChange {
    /// A new kind: its pack loaded, or gained the effect.
    Added(String),
    /// The kind's descriptor or WGSL changed.
    Changed(String),
    /// The kind is gone: its pack folder was removed, or the effect left the manifest.
    Removed(String),
}

/// The outcome of one poll.
#[derive(Debug, Default)]
pub struct Changes {
    /// Kind changes, grouped by pack folder.
    pub kinds: Vec<KindChange>,
    /// Packs that failed to load or reload since the last poll. A pack that fails a
    /// reload keeps its last good version.
    pub errors: Vec<PackError>,
}

/// A stamp of a pack folder's watched files: each one's modification time and size, or
/// `None` while it is missing.
type Stamp = Vec<Option<(Option<SystemTime>, u64)>>;

#[derive(Debug)]
struct Folder {
    /// The manifest, then the shaders it named when last read.
    watched: Vec<PathBuf>,
    stamp: Stamp,
    pack: Option<Pack>,
    /// Why its latest load failed, with the root folder's path taken off, while it
    /// failed: [`PackWatcher::error`].
    error: Option<String>,
}

/// Watches `root`, a folder of pack folders, for packs to load, reload and drop.
#[derive(Debug)]
pub struct PackWatcher {
    root: PathBuf,
    prelude: String,
    folders: BTreeMap<PathBuf, Folder>,
    /// Loads one pack folder: [`Pack::load`], or a test's stand-in.
    load: Loader,
}

/// Loads the pack in a folder, validating its shaders against a prelude.
type Loader = fn(&Path, &str) -> Result<Pack, PackError>;

impl PackWatcher {
    /// A watcher of the pack folders in `root`, validating shaders against the host's
    /// `prelude`. Nothing is loaded until the first [`Self::poll`].
    pub fn new(root: impl Into<PathBuf>, prelude: impl Into<String>) -> Self {
        Self {
            root: root.into(),
            prelude: prelude.into(),
            folders: BTreeMap::new(),
            load: Pack::load,
        }
    }

    /// A watcher that loads each pack folder with `load`, for tests.
    #[cfg(test)]
    pub(crate) fn with_loader(root: impl Into<PathBuf>, prelude: &str, load: Loader) -> Self {
        Self {
            load,
            ..Self::new(root, prelude)
        }
    }

    /// The folder of pack folders.
    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Loads, reloads and drops packs to match the folders on disk. A missing `root`
    /// holds no packs.
    pub fn poll(&mut self) -> Changes {
        let mut changes = Changes::default();
        let present = pack_folders(&self.root);
        let gone: Vec<PathBuf> = self
            .folders
            .keys()
            .filter(|dir| !present.contains(dir))
            .cloned()
            .collect();
        // Whether a pack ID was given up, so a folder refused as a duplicate may now load.
        let mut released = false;
        for dir in gone {
            if let Some(Folder {
                pack: Some(pack), ..
            }) = self.folders.remove(&dir)
            {
                tracing::info!(pack = pack.id(), "effect pack removed");
                diff(Some(&pack), None, &mut changes.kinds);
                released = true;
            }
        }
        for dir in &present {
            let unchanged = self
                .folders
                .get(dir)
                .is_some_and(|f| f.stamp == stamp(&f.watched));
            if !unchanged {
                released |= self.reload(dir, &mut changes);
            }
        }
        if released {
            let unloaded: Vec<PathBuf> = self
                .folders
                .iter()
                .filter(|(_, f)| f.pack.is_none())
                .map(|(dir, _)| dir.clone())
                .collect();
            for dir in unloaded {
                self.reload(&dir, &mut changes);
            }
        }
        changes
    }

    /// Loads the pack in `dir` and records what to watch. Returns whether the folder
    /// gave up a pack ID (its pack now has another one).
    fn reload(&mut self, dir: &Path, changes: &mut Changes) -> bool {
        // The stamp is taken before the load, so an edit during it is seen next poll.
        let watched = watched_files(dir);
        let now = stamp(&watched);
        let loaded = load_caught(self.load, dir, &self.prelude).and_then(|pack| {
            let taken = self.folders.iter().find(|(other, f)| {
                other.as_path() != dir && f.pack.as_ref().is_some_and(|p| p.id() == pack.id())
            });
            match taken {
                Some((first, _)) => Err(PackError::DuplicatePack {
                    path: dir.join(MANIFEST),
                    id: pack.id().to_owned(),
                    first: first.clone(),
                }),
                None => Ok(pack),
            }
        });
        let folder = self.folders.entry(dir.to_owned()).or_insert(Folder {
            watched: Vec::new(),
            stamp: Vec::new(),
            pack: None,
            error: None,
        });
        folder.watched = watched;
        folder.stamp = now;
        match loaded {
            Ok(pack) => {
                tracing::info!(
                    pack = pack.id(),
                    effects = pack.effects().len(),
                    sources = pack.sources().len(),
                    "effect pack loaded"
                );
                diff(folder.pack.as_ref(), Some(&pack), &mut changes.kinds);
                let released = folder
                    .pack
                    .as_ref()
                    .is_some_and(|old| old.id() != pack.id());
                folder.pack = Some(pack);
                folder.error = None;
                released
            }
            Err(error) => {
                tracing::warn!(%error, "effect pack not loaded");
                folder.error = Some(within(&self.root, &error.to_string()));
                changes.errors.push(error);
                false
            }
        }
    }

    /// Makes the next [`Self::poll`] reload the pack folder `dir`, whatever its files'
    /// stamps say: for a host that replaced the folder, whose new files may keep the old
    /// ones' sizes and times.
    pub fn mark_stale(&mut self, dir: &Path) {
        if let Some(folder) = self.folders.get_mut(dir) {
            folder.stamp.clear();
        }
    }

    /// Why the pack in folder `dir` failed its latest load, while it failed: the error's
    /// text with paths shown from the root folder, so it names no host path. A pack that
    /// failed a reload keeps its last good version, so it can be loaded and have one.
    pub fn error(&self, dir: &Path) -> Option<&str> {
        self.folders.get(dir)?.error.as_deref()
    }

    /// The packs loaded now, by folder.
    pub fn packs(&self) -> impl Iterator<Item = &Pack> {
        self.folders.values().filter_map(|f| f.pack.as_ref())
    }

    /// The effect whose kind ID is `kind_id`, from whichever pack has it.
    pub fn effect(&self, kind_id: &str) -> Option<&Effect> {
        self.packs().find_map(|p| p.effect(kind_id))
    }

    /// The shader source whose kind ID is `kind_id`, from whichever pack has it.
    pub fn source(&self, kind_id: &str) -> Option<&ShaderSource> {
        self.packs().find_map(|p| p.source(kind_id))
    }
}

/// Loads the pack in `dir` as a poll loads one: on a [`LOAD_THREAD`], a panic caught and
/// returned as [`PackError::Panicked`]. For a host that checks a pack before it puts it
/// where the watcher reads (ADR-0097's staging folder).
///
/// # Errors
/// What [`Pack::load`] fails with, or [`PackError::Panicked`].
pub fn load_pack(dir: &Path, prelude: &str) -> Result<Pack, PackError> {
    load_caught(Pack::load, dir, prelude)
}

/// The name of the thread each pack loads on. A panic there is caught and becomes
/// [`PackError::Panicked`], so an app's panic hook can leave it out of its crash reports
/// (#999): the pack's error already says what happened.
pub const LOAD_THREAD: &str = "jstream-pack-load";

/// `load(dir, prelude)` on a [`LOAD_THREAD`] of its own, with a panic caught and
/// returned as [`PackError::Panicked`]. If that thread can't start, the load runs here,
/// still caught.
fn load_caught(load: Loader, dir: &Path, prelude: &str) -> Result<Pack, PackError> {
    let joined = std::thread::scope(|scope| {
        std::thread::Builder::new()
            .name(LOAD_THREAD.to_owned())
            .spawn_scoped(scope, || load(dir, prelude))
            .map(std::thread::ScopedJoinHandle::join)
    });
    let caught = match joined {
        Ok(joined) => joined,
        Err(error) => {
            tracing::warn!(%error, "no thread for a pack load; loading it here");
            std::panic::catch_unwind(|| load(dir, prelude))
        }
    };
    caught.unwrap_or_else(|panic| {
        let message = panic
            .downcast_ref::<&str>()
            .map(|s| (*s).to_owned())
            .or_else(|| panic.downcast_ref::<String>().cloned())
            .unwrap_or_else(|| "<not a string>".to_owned());
        Err(PackError::Panicked {
            path: dir.join(MANIFEST),
            message,
        })
    })
}

/// The sub-folders of `root` that hold a manifest, sorted.
fn pack_folders(root: &Path) -> Vec<PathBuf> {
    let Ok(entries) = std::fs::read_dir(root) else {
        return Vec::new();
    };
    let mut dirs: Vec<PathBuf> = entries
        .filter_map(Result::ok)
        .map(|e| e.path())
        .filter(|p| p.join(MANIFEST).is_file())
        .collect();
    dirs.sort();
    dirs
}

/// The manifest in `dir`, then each shader it names, if it reads and parses.
fn watched_files(dir: &Path) -> Vec<PathBuf> {
    let manifest = dir.join(MANIFEST);
    let mut files = vec![manifest.clone()];
    if let Ok(shaders) = crate::pack::shader_files(&manifest) {
        files.extend(shaders.into_iter().map(|s| dir.join(s)));
    }
    files
}

/// Each file's modification time and size, or `None` while it is missing.
fn stamp(files: &[PathBuf]) -> Stamp {
    files
        .iter()
        .map(|f| {
            std::fs::metadata(f)
                .ok()
                .map(|m| (m.modified().ok(), m.len()))
        })
        .collect()
}

/// What a kind draws, to tell a changed kind from an unchanged one: its descriptor, an
/// effect's WGSL, and a shader source's passes (WGSL, scale and inputs) and images
/// (size and pixels).
#[derive(PartialEq)]
struct Drawn<'a> {
    descriptor: &'a jstream_protocol::KindDescriptor,
    wgsl: Option<&'a str>,
    passes: &'a [ProgramPass],
    images: &'a [ProgramImage],
}

/// The kind changes from `old` to `new`.
fn diff(old: Option<&Pack>, new: Option<&Pack>, out: &mut Vec<KindChange>) {
    fn kinds(pack: Option<&Pack>) -> BTreeMap<String, Drawn<'_>> {
        let Some(pack) = pack else {
            return BTreeMap::new();
        };
        let effects = pack.effects().iter().map(|e| {
            let drawn = Drawn {
                descriptor: e.descriptor(),
                wgsl: Some(e.wgsl()),
                passes: &[],
                images: &[],
            };
            (e.kind_id().to_owned(), drawn)
        });
        let sources = pack.sources().iter().map(|s| {
            let drawn = Drawn {
                descriptor: s.descriptor(),
                wgsl: None,
                passes: s.passes(),
                images: jstream_render::ExternalProgram::images(s),
            };
            (s.kind_id().to_owned(), drawn)
        });
        effects.chain(sources).collect()
    }
    let (old, new) = (kinds(old), kinds(new));
    for (id, drawn) in &new {
        match old.get(id) {
            None => out.push(KindChange::Added(id.clone())),
            Some(before) if before != drawn => out.push(KindChange::Changed(id.clone())),
            Some(_) => {}
        }
    }
    for id in old.keys().filter(|id| !new.contains_key(*id)) {
        out.push(KindChange::Removed(id.clone()));
    }
}

/// `text` with `root`'s path, and the separator after it, taken off wherever it names a
/// file below it.
fn within(root: &Path, text: &str) -> String {
    let root = root.display().to_string();
    text.replace(&format!("{root}/"), "")
        .replace(&format!("{root}\\"), "")
}
