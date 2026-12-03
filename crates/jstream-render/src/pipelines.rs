//! The render pipelines made on one device, shared by every compositor on it.
//!
//! Making a pipeline compiles its shaders for the backend, which on Direct3D 12 takes
//! from tens of milliseconds to seconds each. A compositor is made at every output
//! start, beside the preview's and the snapshot thread's, all on the engine's one
//! context, so each of them asks here first ([`Built::render`]) and compiles only what
//! no compositor on the device has made yet. A pipeline another thread is making is
//! waited for, not made twice, so one made ahead of time on a thread of its own
//! ([`crate::Compositor::warm_3d`]) is ready, or at least under way, when a draw asks.
//!
//! A pipeline is found by everything it was made from ([`Key`]). Its bind group
//! layouts are named by the caller, which makes them again for each compositor: wgpu
//! treats two bind group layouts with the same entries as one, so a pipeline made with
//! one compositor's layouts draws with another's bind groups.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, VecDeque};
use std::fmt::{Debug, Write as _};
use std::hash::{BuildHasher, RandomState};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex, OnceLock, PoisonError};
use std::time::{Duration, Instant};

thread_local! {
    /// What [`waits_on_this_thread`] reads.
    static WAITS: Cell<PipelineWaits> = const { Cell::new(PipelineWaits::NONE) };
    /// What [`take_stalls_on_this_thread`] takes.
    static STALLS: RefCell<Vec<PipelineStall>> = const { RefCell::new(Vec::new()) };
}

/// The most stalls [`take_stalls_on_this_thread`] keeps between two takes: the first
/// ones, which name what a frame waited for.
const MOST_STALLS: usize = 8;

/// One pipeline the calling thread made or waited for ([`take_stalls_on_this_thread`]).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PipelineStall {
    /// The pipeline's label, or "unlabelled".
    pub label: String,
    /// Whether this thread made it, rather than waited while another thread did.
    pub made: bool,
    /// How long it took this thread.
    pub time: Duration,
}

impl std::fmt::Display for PipelineStall {
    /// `label (made, 12 ms)` or `label (waited, 12 ms)`.
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let how = if self.made { "made" } else { "waited" };
        write!(f, "{} ({how}, {} ms)", self.label, self.time.as_millis())
    }
}

/// The first few pipelines (at most 8) the calling thread made or waited for since it
/// last took them, as [`waits_on_this_thread`] counts them, leaving none. A drawing
/// thread takes them before a frame and after it, so a frame that stalled on a compile
/// can name what it stalled on.
pub fn take_stalls_on_this_thread() -> Vec<PipelineStall> {
    STALLS.with_borrow_mut(std::mem::take)
}

/// What the calling thread spent on pipelines no compositor had ready
/// ([`waits_on_this_thread`]).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct PipelineWaits {
    /// Pipelines this thread made, compiling their shaders.
    pub made: u64,
    /// Pipelines it waited for while another thread made them.
    pub waited: u64,
    /// The time it spent on both.
    pub time: Duration,
}

impl PipelineWaits {
    const NONE: Self = Self {
        made: 0,
        waited: 0,
        time: Duration::ZERO,
    };

    /// What was spent since `earlier`, a reading of the same thread.
    pub fn since(self, earlier: Self) -> Self {
        Self {
            made: self.made.saturating_sub(earlier.made),
            waited: self.waited.saturating_sub(earlier.waited),
            time: self.time.saturating_sub(earlier.time),
        }
    }
}

/// What the calling thread has spent, since it started, on render pipelines no
/// compositor on its device had made: making them (compiling their shaders) or waiting
/// for another thread that was. A drawing thread reads it after each frame: a frame
/// whose reading moved stalled on a compile, which priming a scene
/// ([`crate::Compositor::warm_3d`], the snapshot thread's prime) is meant to prevent.
pub fn waits_on_this_thread() -> PipelineWaits {
    WAITS.get()
}

/// What a pipeline was made from: every field of its descriptor, its shader's source,
/// and what the caller says its layout is.
#[derive(Clone, PartialEq, Eq, Hash)]
pub(crate) struct Key(String);

impl Key {
    /// The key of the pipeline `desc` describes, whose shader modules were both made
    /// from `source`. `layout` tells apart the bind group layouts this label's pipeline
    /// can have (`()` where it has one).
    pub(crate) fn of(
        source: &str,
        layout: &dyn Debug,
        desc: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> Self {
        let mut key = String::new();
        // The descriptor's parts one by one: its modules and layout print as ids that
        // differ for each compositor.
        let _ = write!(
            key,
            "{:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {:?} {}",
            desc.label,
            layout,
            (
                desc.vertex.entry_point,
                desc.vertex.buffers,
                &desc.vertex.compilation_options,
            ),
            desc.fragment
                .as_ref()
                .map(|f| (f.entry_point, f.targets, &f.compilation_options)),
            desc.primitive,
            desc.depth_stencil,
            desc.multisample,
            desc.multiview_mask,
            source.len(),
            // The source by a hash, not held once more for each pipeline made from it.
            Self::hash(source),
        );
        Self(key)
    }

    /// The label of the pipeline the key was made of, if it has one: the key starts with
    /// it, printed as `Some("label")`.
    fn label(&self) -> Option<&str> {
        let rest = self.0.strip_prefix("Some(\"")?;
        rest.find("\")").map(|end| &rest[..end])
    }

    /// `source`'s hash, by a hasher seeded once for the process.
    fn hash(source: &str) -> u64 {
        static SEED: OnceLock<RandomState> = OnceLock::new();
        SEED.get_or_init(RandomState::new).hash_one(source)
    }
}

/// A pipeline, or why wgpu refused it.
type Made = Result<wgpu::RenderPipeline, String>;

/// The most pipelines kept. The engine's own come to a few hundred; a pack's shader
/// edited again and again adds one for each source, so the oldest is let go past this.
/// A compositor that draws with it holds its own clone, and one that asks after builds
/// it again.
const MOST: usize = 1024;

/// Each pipeline by its key, once made, and the keys from the oldest.
#[derive(Default)]
struct Slots {
    made: HashMap<Key, Arc<OnceLock<Made>>>,
    order: VecDeque<Key>,
}

/// The pipelines made on one device.
#[derive(Default)]
pub(crate) struct Built {
    made: Mutex<Slots>,
    /// How many pipelines were made, not counting the ones found.
    pub(crate) makes: AtomicU64,
}

impl Built {
    /// The pipeline of `key`, made by `make` if no compositor on the device made it
    /// yet. While another thread makes it, this waits for that one. A refusal is kept
    /// as the pipeline would be, so the shader is not compiled again.
    pub(crate) fn get(&self, key: Key, make: impl FnOnce() -> Made) -> Made {
        let slot = {
            let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
            let Slots { made, order } = &mut *made;
            if !made.contains_key(&key) {
                if order.len() >= MOST
                    && let Some(oldest) = order.pop_front()
                {
                    made.remove(&oldest);
                }
                order.push_back(key.clone());
            }
            Arc::clone(made.entry(key.clone()).or_default())
        };
        if let Some(made) = slot.get() {
            return made.clone();
        }
        // The map is not held while a pipeline is made: other keys go on.
        let started = Instant::now();
        let mut made_here = false;
        let made = slot
            .get_or_init(|| {
                made_here = true;
                self.makes.fetch_add(1, Ordering::Relaxed);
                make()
            })
            .clone();
        let took = started.elapsed();
        let mut waits = WAITS.get();
        if made_here {
            waits.made += 1;
        } else {
            waits.waited += 1;
        }
        waits.time += took;
        WAITS.set(waits);
        STALLS.with_borrow_mut(|stalls| {
            if stalls.len() < MOST_STALLS {
                stalls.push(PipelineStall {
                    label: key.label().unwrap_or("unlabelled").to_owned(),
                    made: made_here,
                    time: took,
                });
            }
        });
        made
    }

    /// Whether a pipeline labelled `label` is kept.
    #[cfg(test)]
    pub(crate) fn keeps(&self, label: &str) -> bool {
        let prefix = format!("{:?} ", Some(label));
        let made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        made.made.keys().any(|key| key.0.starts_with(&prefix))
    }

    /// Lets go of `key`'s pipeline or refusal, so the next ask makes it again. A
    /// compositor that draws with it holds its own clone.
    pub(crate) fn forget(&self, key: &Key) {
        let mut made = self.made.lock().unwrap_or_else(PoisonError::into_inner);
        if made.made.remove(key).is_some() {
            made.order.retain(|kept| kept != key);
        }
    }

    /// [`Self::get`] for a pipeline of the engine's own shaders, which wgpu does not
    /// refuse: `desc`'s, made on `device`.
    pub(crate) fn render(
        &self,
        device: &wgpu::Device,
        source: &str,
        layout: &dyn Debug,
        desc: &wgpu::RenderPipelineDescriptor<'_>,
    ) -> wgpu::RenderPipeline {
        let made = self.get(Key::of(source, layout, desc), || {
            Ok(device.create_render_pipeline(desc))
        });
        match made {
            Ok(pipeline) => pipeline,
            // `make` above never refuses.
            Err(_) => device.create_render_pipeline(desc),
        }
    }
}

#[cfg(test)]
mod tests {
    use std::sync::{Arc, Barrier};

    use super::{Built, Key, MOST, Ordering};

    fn key(name: &str) -> Key {
        Key(name.to_owned())
    }

    /// A pipeline the thread made is named by its label among the thread's stalls, once:
    /// a pipeline found already made is no stall, and a take leaves none.
    #[test]
    fn a_pipeline_made_is_named_among_the_threads_stalls() {
        let built = Built::default();
        drop(super::take_stalls_on_this_thread());
        let _ = built.get(key("Some(\"jstream-a\") rest"), || Err("a".into()));
        let _ = built.get(key("None rest"), || Err("b".into()));
        let _ = built.get(key("Some(\"jstream-a\") rest"), || panic!("made twice"));
        let stalls = super::take_stalls_on_this_thread();
        let named: Vec<_> = stalls.iter().map(|s| (s.label.as_str(), s.made)).collect();
        assert_eq!(named, [("jstream-a", true), ("unlabelled", true)]);
        assert!(stalls[0].to_string().starts_with("jstream-a (made, "));
        assert!(super::take_stalls_on_this_thread().is_empty(), "taken");
    }

    /// A refusal is kept as a pipeline is: the second ask doesn't make it again.
    #[test]
    fn a_refusal_is_kept_and_not_made_again() {
        let built = Built::default();
        let first = built.get(key("a"), || Err("refused".into()));
        let again = built.get(key("a"), || panic!("made twice"));
        assert_eq!(first.err().as_deref(), Some("refused"));
        assert_eq!(again.err().as_deref(), Some("refused"));
        assert_eq!(built.makes.load(Ordering::Relaxed), 1);
    }

    /// Two threads asking for one key make it once: the second waits for the first.
    /// Another key is not held up by it.
    #[test]
    fn a_key_being_made_is_waited_for_and_other_keys_go_on() {
        let built = Arc::new(Built::default());
        let started = Arc::new(Barrier::new(2));
        let finish = Arc::new(Barrier::new(2));
        let maker = {
            let (built, started, finish) = (built.clone(), started.clone(), finish.clone());
            std::thread::spawn(move || {
                built.get(key("slow"), || {
                    started.wait();
                    finish.wait();
                    Err("slow".into())
                })
            })
        };
        started.wait();
        // While "slow" is being made, another key is made at once.
        assert!(built.get(key("quick"), || Err("quick".into())).is_err());
        let waiter = {
            let built = built.clone();
            std::thread::spawn(move || built.get(key("slow"), || Err("made twice".into())))
        };
        finish.wait();
        assert_eq!(maker.join().expect("joins").err().as_deref(), Some("slow"));
        assert_eq!(waiter.join().expect("joins").err().as_deref(), Some("slow"));
        assert_eq!(built.makes.load(Ordering::Relaxed), 2);
    }

    /// A pipeline the thread makes counts as made, one it finds ready as nothing, and
    /// one another thread is making as waited for.
    #[test]
    fn the_thread_counts_what_it_made_and_waited_for() {
        let built = Arc::new(Built::default());
        let before = super::waits_on_this_thread();
        let _ = built.get(key("a"), || {
            std::thread::sleep(std::time::Duration::from_millis(5));
            Err(String::new())
        });
        let _ = built.get(key("a"), || panic!("made twice"));
        let spent = super::waits_on_this_thread().since(before);
        assert_eq!((spent.made, spent.waited), (1, 0));
        assert!(spent.time >= std::time::Duration::from_millis(5));

        let (started, finish) = (Arc::new(Barrier::new(2)), Arc::new(Barrier::new(2)));
        let maker = {
            let (built, started, finish) = (built.clone(), started.clone(), finish.clone());
            std::thread::spawn(move || {
                built.get(key("slow"), || {
                    started.wait();
                    finish.wait();
                    Err(String::new())
                })
            })
        };
        started.wait();
        let waiter = {
            let built = built.clone();
            std::thread::spawn(move || {
                let before = super::waits_on_this_thread();
                let _ = built.get(key("slow"), || panic!("made twice"));
                super::waits_on_this_thread().since(before)
            })
        };
        // Long enough for the waiter to reach the slot.
        std::thread::sleep(std::time::Duration::from_millis(20));
        finish.wait();
        let _ = maker.join().expect("joins");
        let waited = waiter.join().expect("joins");
        // The waiter either found it made, or waited for it: never made it.
        assert_eq!(waited.made, 0);
    }

    /// Past the most kept, the oldest key is let go and made again when asked for.
    #[test]
    fn the_oldest_key_is_let_go_past_the_most_kept() {
        let built = Built::default();
        for n in 0..=MOST {
            let _ = built.get(key(&n.to_string()), || Err(String::new()));
        }
        let _ = built.get(key("1"), || panic!("the second oldest is kept"));
        built.forget(&key("1"));
        let forgotten = built.get(key("1"), || Err("forgotten".into()));
        assert_eq!(forgotten.err().as_deref(), Some("forgotten"));
        let again = built.get(key("0"), || Err("again".into()));
        assert_eq!(again.err().as_deref(), Some("again"));
    }
}
