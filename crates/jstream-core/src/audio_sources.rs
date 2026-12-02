//! Audio sources: one mixer input for each audio-only source in the collection
//! (`audio_input`, `desktop_audio` and `app_audio`, from `jstream-sources`) while the
//! program stage runs, each sent to the master bus at unity.
//!
//! The engine records what it wants under the collection lock ([`AudioSources::sync`]).
//! The program stage's [`AudioInputs`] opens those inputs when it starts, and its
//! `jstream-audio-sources` thread keeps them in line from then on: it adds an input for
//! a new source, removes a deleted one's (the mixer frees its ring on the collector
//! thread), and reopens one whose settings changed. Opening a device never runs under
//! the collection lock.
//!
//! A source whose device or application can't be recorded is unavailable rather than an
//! error: the program runs without it, and the thread tries again on every tick. The
//! same tick reopens an input whose stream failed (a device unplugged, or a followed
//! default replaced by one in another format), and finds an application again when the
//! process it recorded has exited (it restarted, under a new process ID).
//!
//! Each source's input runs its audio filter chain: the thread keeps the
//! input's filters in line with the chain on the same passes, updating a filter in place
//! when only its settings changed. A filter the mixer refuses is bypassed, and new
//! settings it refuses are tried again on the next pass; both are logged.
//!
//! The thread also runs the plugin hosts of the CLAP filters on the master
//! chain, one per bus that feeds an output (the master bus's, and one for each
//! other bus an output tap reads), and on each output tap's chain, which the
//! engine's audio routing
//! (`crate::audio`) keeps in line under the collection lock: the routing names those
//! chains ([`Wanted::set_routed_chains`]), and the thread starts, supervises and stops
//! their hosts here, sends them their settings, and lists each ready host's block
//! ([`Routed::blocks`]) for the routing to put the filter on. Starting or stopping a
//! process never holds the collection lock.
//!
//! A source that makes audio of its own (a `browser` page) gets an input too, fed by
//! the running source itself ([`jstream_sources::SourceAudio`]) from when it is built
//! until it is deleted or built again, and not while its audio is turned off.
//!
//! A `webcam` source with audio settings records its device's paired audio input (a
//! webcam's microphone, a capture card's HDMI audio), which the thread looks
//! up on the backends' video devices when it opens the input
//! ([`jstream_sources::webcam_device`]). A device the platform pairs with no input, or
//! that isn't connected, leaves the source unavailable, tried again on every tick. A
//! webcam made before webcams had audio has no audio settings and records nothing.
//! The microphone opens only while the source has at least one send (#716), whatever
//! its visibility or follow mode: removing its last send closes it, so a webcam no bus
//! hears never records, and its channel meter then reads silence.
//!
//! The program records only what the collection's sources name. The system's default
//! microphone and desktop audio are sources like any other, which a new collection
//! starts with and an older one without audio sources gains as it loads,
//! so the Mixer shows and controls everything the program hears, and deleting them
//! silences them.
//!
//! Each source's open input (an audio source's, a page's or a media file's) is also
//! listed in [`Routed`], where the engine's audio routing (`crate::audio`) finds it to
//! set its fader, mute and sends. A source's input opens muted, so it is heard only once
//! the routing has set it up.
//!
//! A live source with sound of its own that plays on the program's clock (a media file)
//! is one more input, opened and routed like an audio source's: the engine records it
//! here once the source is built ([`AudioSources::sync_live`]), and the thread opens its
//! stream on a mixer input as it opens a device, unless the source's audio is off. A
//! rebuilt source is a new input. Like a page's audio, its sound counts as no audio
//! source for the rule above: a video doesn't stop the microphone being recorded.
//!
//! # Audio sources
//!
//! **Audio sources.** `audio_sources::AudioSources` holds, under the collection lock, the
//! `jstream_sources::AudioTarget` of every audio-only source, and each running source's own
//! audio, or none while the source's audio is off (: off, the engine doesn't open its
//! stream); `sync` runs beside the live sources' and wakes the program stage's thread when
//! that set changes. When the program stage starts, its `AudioInputs` opens one mixer input
//! per audio source that is on through `MixerControl` (D1's live API). A source's input
//! opens muted and is listed in `audio_sources::Routed`, where the audio routing finds it
//! (see *Audio routing*) and sets it up as the collection says. Each source's input runs
//! the source's audio filter chain: `sync` also records each source's enabled filters of a
//! built-in or `clap/` kind, in order (`filters::chain_of`; a disabled filter or a pack
//! kind is left out, so bypassed), and on every pass the thread brings the input's filters
//! in line (`filters::Chain::apply`). The filters run before the fader and sends the
//! routing sets, which leave them alone. When only settings changed, each changed filter is
//! updated in place (`FilterControl::set`), so a gate's envelope or a delay line carries
//! on; a new kind, a reorder, or a limiter's look-ahead (its latency) rebuilds the chain. A
//! filter the mixer refuses to add is bypassed, and new settings it refuses (a full command
//! queue) leave the filter on its old ones until the next pass tries again; each refusal is
//! logged at `warn`, never an edit failure, and a reopened input gets its chain again.
//!
//! A CLAP filter gets a `ClapFilter` from the `ClapCatalog` the scan gave
//! (`AudioSources::add_clap_plugins`): a `HostSupervisor` whose host runs on a block at the
//! mixer's rate and block size (`InputControl::mixer_rate`, `mixer_block_frames`) and
//! `DEFAULT_DEPTH`. Every pass ticks it. It is bypassed until its host is `Ready`, then the
//! chain is rebuilt with the mixer's CLAP filter on the host's block
//! (`insert_host_filter`). When the host crashes the mixer filter stays on the dead block
//! and passes the dry signal itself, delayed by the same latency, so the input's latency
//! doesn't change during the restart backoff; the restarted host's new block rebuilds the
//! chain onto it, and a disabled filter is removed (bypassed, its latency gone). A chain
//! rebuilt around it (a filter added, removed or moved) puts a new mixer filter on the same
//! block, so the host keeps running; no new filter goes on a block until its old one's
//! removal is queued. Its settings go to the plugin as parameter changes on the block's
//! ring, never through a rebuild: each setting whose ID is a CLAP parameter id with a
//! finite number, when it differs from what the host was sent, all of them when a new host
//! is ready. A CLAP filter with no plugin for its kind (no scan yet, or the plugin is gone)
//! is logged once and bypassed; one removed from the chain, or on a closed input, stops its
//! host. The same thread runs the hosts of the master stage's and the running output taps'
//! CLAP filters (`filters::ClapHosts`), the master stage's once more for each bus other
//! than the master that a running tap reads, which the routing names with
//! `Wanted::set_routed_chains`: started, ticked, sent their settings and stopped as a
//! source's are, at the mixer's rate and block size, and each ready host's block listed in
//! `Routed` (`Wanted::routed_blocks`) for the routing (see *Audio routing*). A change to
//! that list marks the routing stale, as a new input does, so the next `meters.tick` syncs
//! it. They stop when the program stage closes. Host crashes, a disabled filter, host
//! errors (as `plugin_text`) and a degraded or recovered host are logged at `warn` like
//! refusals. Each input is opened by asking the platform for the format the device delivers
//! (`AudioIo::input_format`), adding the mixer input in that format, and opening the stream
//! with the input's producer as its handler; a stream that opens in another format is
//! closed and tried again. An `audio_input` with no device records the default input
//! (`AudioInputTarget::DefaultInput`), which the platform follows when the default changes,
//! and one with a device records that device (`AudioInputTarget::Input`); `desktop_audio`
//! with no device records the default output's loopback (`DefaultOutputLoopback`), followed
//! the same way, and one with a device records that output device's loopback
//! (`OutputLoopback`); `app_audio` records process loopback of the running process whose
//! executable has the source's `exe` name, ignoring case (of several, one whose parent is
//! not one of them, lowest ID first).
//!
//! The program stage's `jstream-audio-sources` thread follows the collection: when it
//! changes, and every 500 ms, it closes the inputs no longer wanted or wanted differently,
//! reopens one whose stream failed (`InputStats::failed`: a device unplugged, or a followed
//! default replaced by one in another format) or whose application's process has exited (so
//! a restarted application is found again under its new ID), and opens every input that
//! isn't recording. A source that can't be recorded (a missing device, an application that
//! isn't running, a refused format) is unavailable: logged at `warn` once per reason,
//! retried on every pass, and the program runs without it; it never fails `output.start`.
//! Closing an input stops its stream first, then removes the input (`InputControl::remove`;
//! the mixer frees the ring on its collector thread, and a removal its full command queue
//! refuses is retried on the next pass). Each recording input registers an
//! `AudioInputDrops` source while it records, so its drops are latched when it closes.
//! Opening a device never runs under the collection lock; the thread takes only its own
//! lock, the wanted set's and the drop ledger's. When the program stage stops it joins the
//! thread and closes every input after the mixer thread has stopped.
//!
//! **Bus monitors.** The same thread plays each bus's monitor. Each routing sync hands it
//! the monitors to play (`Wanted::set_monitors`): each bus with a monitor that the mixer
//! holds, with its mixer bus, and none once the routing's mixer goes, since the next
//! program's mixer has buses of its own. On each pass it closes the monitors no longer
//! wanted or wanted differently (another device, tap or mixer bus), reopens one whose
//! stream failed (`MonitorStats::failed`), and opens every one that isn't playing. Opening
//! one starts the device's stream (`AudioIo::open_output`; an empty `device` is the default
//! output) on a `jstream_audio::MonitorSocket`, which plays silence, builds the monitor for
//! the format the stream reports (`MixerControl::add_monitor`), plugs its player into the
//! socket, and sends its feed to the mixer thread as a `MonitorRoute` over a channel that
//! holds one per bus. A monitor that can't play (a device that isn't there, a format the
//! player refuses) is unavailable, as an input is: logged at `warn` once per reason,
//! retried on every pass, and never a failure of `output.start`. Closing one sets the
//! route's `closed` flag and stops its stream. After each block the mixer thread hands the
//! routes whose flag is set to the collector, takes the new ones while it has room (it
//! keeps room for two per bus, so taking one never allocates), and pushes
//! `Mixer::monitor_block` of each route's mixer bus and tap into its feed, at the block's
//! engine frame. When it stops it hands every route to the collector.
//!
//! A running source with audio of its own (a `browser` page's, from `LiveSources::audio`)
//! is wanted too, as `Recorded::Own`: `sync` takes those beside the graph, and also runs
//! whenever a build installs, so a page's audio is recorded once its source is built. Its
//! input is added in the format the source reports and fed by `SourceAudio::open`, and is
//! replaced when the source is built again (compared by identity) and closed when it is
//! deleted or its audio is turned off. Like an audio source's, it opens muted and is listed
//! for the routing. A failed stream is reopened like a device's. Such audio doesn't count
//! as an audio source for the defaults below.
//!
//! A `webcam` source with audio settings is wanted as `Recorded::Paired`, naming its
//! `device` (`jstream_sources::webcam_device`; empty is the first device listed). The
//! thread resolves it when it opens the input, not under the collection lock: it lists the
//! backends' `VideoDevices` once per pass, and only while such an input isn't recording or
//! its stream failed, finds the device, and records its paired input
//! (`VideoDeviceInfo::audio`) as `AudioInputTarget::Input`, opened, routed and reopened as
//! an `audio_input`'s. A device that isn't connected, or that the platform pairs with no
//! input (a capture card without audio, a camera built into the computer), is unavailable
//! with that reason and tried again on the next pass. A webcam source with no audio
//! settings records nothing. Like a page's audio, a webcam's doesn't count as an audio
//! source for the defaults below.
//!
//! A webcam's paired input opens only while the source has at least one send, whatever its
//! visibility or `follow`. A webcam can have its audio on and no send, for example once its
//! last send is removed; without the rule its microphone would record whenever the program
//! stage runs, heard by no bus. (A webcam saved before webcams had audio loads with its
//! audio off; see `jstream-graph`'s persistence.) A new webcam gets its master send and
//! records at once; removing its last send closes the input, and a send opens it again. The
//! trade-off: a webcam with no send records nothing, so its channel meter reads silence.
//!
//! The program records only what the collection's sources name: a new collection starts
//! with a **Microphone** (`audio_input`) and a **Desktop audio** (`desktop_audio`) source,
//! each following its default device, and a collection file from before version 25 with no
//! audio-only source gains the two as it loads, so it sounds as it did. Deleting them
//! silences them. Whether a source is recording or unavailable is not reported to clients
//! yet: that needs a protocol field (D5's lane).
//!
//! A live source's sound is one more input of the same set, keyed by its source ID and,
//! like an audio source's, opened muted and listed in `Routed`, so the routing gives it its
//! fader and sends (a `media` source gets its master send at creation, as every source with
//! a channel does) and its activity gain. Whatever that gain, the feeder hands sound on
//! only while the program's own plan reaches the source (`end_plan`): a `when_shown` file
//! inside a nested scene that follows `always` gets a gain of 1 off program, but is fed
//! nothing there, so it is silent. It isn't opened while the source's audio is off (`sync`
//! also notes which sources' audio is off). The thread opens it by adding a mixer input in
//! the sound's format and opening the source's own stream on its producer
//! (`MediaAudio::open`, stamped on the program stage's media clock from the source's time
//! zero), and closes it like any other. A rebuilt source, or one whose time zero moved, is
//! a new input. It doesn't count as an audio source for the defaults: a collection whose
//! only sound is a video still records the microphone and desktop audio.
//!
//! `snapshot::plan_program` (the engine's plan of the program mix) asks what each source an
//! item it reaches places shows: the stored frame if `set_source_frame` gave one, else, for
//! a live `display` or `window` source, what the pipeline captures for it
//! (`Source::capture`), else the live source's frame at the current time, counted from its
//! time zero: when it was built, or the time zero its build kept (*Live sources*). A live
//! frame is shared with the source (an `Arc` of its `VideoFrame`, not a copy) and gets a
//! new version only when the source hands out a different one, so a still image is uploaded
//! once. The plan also returns the earliest time one of its frames changes
//! (`Source::next_change`), and the thread re-plans then, so a source that changes with
//! time and has no painter advances on the clock and a still one is never re-planned. That
//! time is rounded to the frame grid at the collection's base rate
//! (`LiveSources::wake_at`): the thread re-plans a quarter period before the first program
//! tick at least that long after the change, so every change due before a tick shares one
//! plan, finished by the tick, and animations out of phase with each other plan once a
//! frame at most, not once each. A change due in that last quarter is shown a tick later. A
//! source with a `jstream_sources::Painter` (the `waveform` and `spectrum` kinds, which
//! draw a whole frame and, for the spectrum, an FFT each 1/30 s, `chat_message`, which
//! redraws when another message is featured, and `timer`, which redraws when the value it
//! shows changes, and, drawing nothing, an animated `image`, a `media` file with video and
//! a `browser` page that paints on the CPU, which hand out the frame due or painted last)
//! is painted by that thread, holding no engine lock, so under the collection lock the plan
//! only takes the frame painted last; `install`, `sync` and a clock swap hand the thread
//! the running painters and their time zeros. A painter's frames go through a

use std::collections::{BTreeMap, BTreeSet};
use std::fmt;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use jstream_audio::{InputControl, InputId, MixerControl, Monitor, MonitorControl, monitor_socket};
use jstream_platform::HostBlock;
use jstream_platform::{
    AudioInputTarget, AudioIo, AudioOutputTarget, AudioProcess, AudioStream, DeviceId, MediaClock,
    PlatformError, PluginHosts, VideoDeviceInfo, VideoDevices,
};
use jstream_protocol::{BusId, BusMonitor, FilterId, MonitorTap, OutputId, SourceId, SourceKind};
use std::sync::mpsc::SyncSender;

use crate::audio::MonitorRoute;
use jstream_sources::{AudioTarget, SourceAudio, webcam_device};

use crate::drops::{AudioInputDrops, DropLedger, DropSourceId, lock_ledger};
use crate::filters::{Chain, Chained, Clap, ClapHosts, chain_of, resolve_keys};
use crate::live::LiveAudio;
use crate::lock;
use crate::plugins::filter::ClapCatalog;
use crate::plugins::supervisor::SupervisorPolicy;

/// How often the thread retries unavailable sources, reopens failed streams and checks
/// that recorded applications still run.
const TICK: Duration = Duration::from_millis(500);

/// The audio sources the collection holds, for the program stage to record. Lives in
/// the engine state, under the collection lock.
#[derive(Default)]
pub(crate) struct AudioSources {
    wanted: Arc<Wanted>,
}

/// What the collection wants recorded, shared with the program stage's thread.
#[derive(Default)]
pub(crate) struct Wanted {
    state: Mutex<WantedState>,
    /// Wakes the thread when the collection changes, or when the program stops.
    changed: Condvar,
    /// The audio sources' open inputs, for the routing.
    routed: Routed,
    /// The JTunnel receiver `network_audio` sources record from, while the host has it
    /// on.
    jtunnel: Mutex<Option<Arc<crate::jtunnel::Receiver>>>,
}

/// A bus monitor the program stage plays: the collection's monitor, and the mixer bus
/// that feeds it, which the engine's audio routing (`crate::audio`) names.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct WantedMonitor {
    pub(crate) bus: jstream_audio::BusId,
    pub(crate) monitor: BusMonitor,
}

impl Wanted {
    /// Sets the JTunnel receiver, or with `None` turns it off, and wakes the thread so
    /// a `network_audio` source opens or closes now.
    pub(crate) fn set_jtunnel(&self, receiver: Option<Arc<crate::jtunnel::Receiver>>) {
        *lock(&self.jtunnel) = receiver;
        // Under the state lock, so the thread can't miss the wake between its check
        // and its wait.
        let _guard = lock(&self.state);
        self.changed.notify_all();
    }

    /// The JTunnel receiver, while it is on.
    pub(crate) fn jtunnel_receiver(&self) -> Option<Arc<crate::jtunnel::Receiver>> {
        lock(&self.jtunnel).clone()
    }

    /// Brings the monitors to play in line with `monitors`, and wakes the program
    /// stage's thread when they changed. The routing calls it under the collection lock
    /// on every sync, and with none when its mixer goes.
    pub(crate) fn set_monitors(&self, monitors: BTreeMap<BusId, WantedMonitor>) {
        let mut guard = lock(&self.state);
        let wanted = &mut *guard;
        if wanted.monitors != monitors {
            wanted.monitors = monitors;
            let monitors = &wanted.monitors;
            wanted
                .monitor_status
                .retain(|id, _| monitors.contains_key(id));
            self.changed.notify_all();
        }
    }

    /// Has the program stage's thread run the CLAP filters' hosts of `chains`, the
    /// master chain and the output taps' chains, and wakes it when they changed. The
    /// routing calls it under the collection lock whenever it applies them, and with
    /// none when its mixer goes.
    pub(crate) fn set_routed_chains(&self, chains: RoutedChains) {
        let mut wanted = lock(&self.state);
        if wanted.routed_chains != chains {
            wanted.routed_chains = chains;
            self.changed.notify_all();
        }
    }

    /// The block of each routed chain's CLAP filter whose host is ready, as the thread
    /// last listed them.
    pub(crate) fn routed_blocks(&self) -> RoutedBlocks {
        lock(&self.routed.blocks).clone()
    }
}

/// The audio chains the routing runs that may hold CLAP filters: the master chain and
/// each output tap's, by output, and the buses other than the master that feed an output,
/// each of which runs the master chain's CLAP filters on hosts of its own.
#[derive(Clone, Debug, Default, PartialEq)]
pub(crate) struct RoutedChains {
    pub(crate) master: Vec<Chained>,
    pub(crate) outputs: BTreeMap<OutputId, Vec<Chained>>,
    pub(crate) buses: BTreeSet<BusId>,
}

/// The ready block of each CLAP filter in [`RoutedChains`], by filter ID: the master
/// bus's copies of the master chain's, each output tap's, and each other bus's copies
/// of the master chain's, by bus.
#[derive(Clone, Default)]
pub(crate) struct RoutedBlocks {
    pub(crate) master: BTreeMap<FilterId, HostBlock>,
    pub(crate) outputs: BTreeMap<OutputId, BTreeMap<FilterId, HostBlock>>,
    pub(crate) buses: BTreeMap<BusId, BTreeMap<FilterId, HostBlock>>,
}

/// Blocks compare by identity: a restarted host has a new one.
impl PartialEq for RoutedBlocks {
    fn eq(&self, other: &Self) -> bool {
        fn same(a: &BTreeMap<FilterId, HostBlock>, b: &BTreeMap<FilterId, HostBlock>) -> bool {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((ia, ba), (ib, bb))| ia == ib && Arc::ptr_eq(ba, bb))
        }
        fn all_same<K: PartialEq>(
            a: &BTreeMap<K, BTreeMap<FilterId, HostBlock>>,
            b: &BTreeMap<K, BTreeMap<FilterId, HostBlock>>,
        ) -> bool {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .all(|((ka, a), (kb, b))| ka == kb && same(a, b))
        }
        same(&self.master, &other.master)
            && all_same(&self.outputs, &other.outputs)
            && all_same(&self.buses, &other.buses)
    }
}

/// The mixer input of each audio source that records, kept by the program stage's
/// thread for the engine's audio routing. Its lock is taken last: nothing else is
/// locked while it is held but what was locked before it.
#[derive(Default)]
pub(crate) struct Routed {
    inputs: Mutex<BTreeMap<SourceId, InputControl>>,
    /// The routed chains' ready CLAP blocks.
    blocks: Mutex<RoutedBlocks>,
    /// Set when an input opened or closed, or a routed chain's CLAP block changed,
    /// until the routing has caught up.
    changed: AtomicBool,
}

impl Routed {
    fn insert(&self, id: SourceId, control: InputControl) {
        lock(&self.inputs).insert(id, control);
        self.changed.store(true, Ordering::Release);
    }

    fn remove(&self, id: &SourceId) {
        lock(&self.inputs).remove(id);
        self.changed.store(true, Ordering::Release);
    }

    /// Lists `blocks` for the routing, which catches up on its next pass when they
    /// changed.
    fn set_blocks(&self, blocks: RoutedBlocks) {
        let mut listed = lock(&self.blocks);
        if *listed != blocks {
            *listed = blocks;
            self.changed.store(true, Ordering::Release);
        }
    }
}

/// Each source the program records for: an audio-only source of the collection, or a
/// running source with audio of its own.
type Targets = BTreeMap<SourceId, Target>;

/// What the program records for one source, and whether its audio is on (off,
/// the engine doesn't open its stream).
#[derive(Clone, Debug, PartialEq, Eq)]
struct Target {
    recorded: Recorded,
    on: bool,
}

#[derive(Default)]
struct WantedState {
    targets: Targets,
    /// The live sources' own sound.
    live: BTreeMap<SourceId, LiveAudio>,
    /// The sources whose audio is off, of any kind: a live source's sound isn't opened
    /// while it is.
    off: BTreeSet<SourceId>,
    /// Each source's mixer input's packets, as the last pass saw them, for tests.
    #[cfg(test)]
    packets: BTreeMap<SourceId, u64>,
    /// Each source's mixer input and its chain's filters, as the last pass saw them,
    /// for tests.
    #[cfg(test)]
    keyed: BTreeMap<SourceId, Keyed>,
    /// The same, as the first pass that recorded each source saw it, for tests.
    #[cfg(test)]
    first_keyed: BTreeMap<SourceId, Keyed>,
    /// Each source's audio filter chain, as the mixer runs it. Sources without filters
    /// have no entry.
    chains: BTreeMap<SourceId, Vec<Chained>>,
    /// What runs the CLAP filters, once a scan has found plugins.
    clap: Option<Arc<ClapCatalog>>,
    /// The chains the routing runs whose CLAP filters' hosts the thread runs.
    routed_chains: RoutedChains,
    /// How each source fares while the program stage runs.
    status: BTreeMap<SourceId, AudioStatus>,
    /// The bus monitors to play, keyed by bus.
    monitors: BTreeMap<BusId, WantedMonitor>,
    /// How each monitor fares while the program stage runs: `Recording` while its
    /// device plays.
    monitor_status: BTreeMap<BusId, AudioStatus>,
}

/// Whether the program stage records an audio source or mixes a source's sound.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum AudioStatus {
    /// It has a mixer input, fed by its device or application.
    Recording,
    /// It can't be recorded now, for this reason; the program runs without it.
    Unavailable(String),
}

/// What the program records for one source.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Recorded {
    /// An audio-only source's device or application.
    Device(AudioTarget),
    /// A running source's own audio.
    Own(OwnAudio),
    /// A `webcam` source's paired audio: of the video device with this ID, or of the
    /// first one listed.
    Paired(Option<String>),
}

/// A running source's own audio, compared by identity: a source built again has new
/// audio, and its input is opened again.
#[derive(Clone)]
struct OwnAudio(Arc<dyn SourceAudio>);

impl PartialEq for OwnAudio {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

impl Eq for OwnAudio {}

impl fmt::Debug for OwnAudio {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_tuple("OwnAudio").field(&self.0.format()).finish()
    }
}

impl AudioSources {
    /// Brings the wanted set in line with the collection's audio-only sources and the
    /// running sources' own audio (`own`, from `LiveSources::audio`), and wakes the
    /// program stage's thread when it changed.
    pub(crate) fn sync(
        &mut self,
        state: &jstream_graph::State,
        own: BTreeMap<SourceId, Arc<dyn SourceAudio>>,
    ) {
        let mut targets: Targets = state
            .sources()
            .filter_map(|source| {
                let SourceKind::Builtin { kind } = source.kind() else {
                    return None;
                };
                let on = source.audio().is_none_or(|audio| audio.enabled);
                let recorded = match AudioTarget::of(kind, source.settings()) {
                    Some(target) => Recorded::Device(target),
                    // A webcam made before webcams had audio has no audio settings. Its
                    // microphone opens only while the source has a send (#716): a
                    // webcam can have its audio on and no send (its last send
                    // removed), and one that no bus hears must not record.
                    None if source.audio().is_some() => {
                        let device = webcam_device(kind, source.settings())?;
                        if !state.sends().any(|(id, _, _)| id == source.id()) {
                            return None;
                        }
                        Recorded::Paired(device)
                    }
                    None => return None,
                };
                Some((source.id().clone(), Target { recorded, on }))
            })
            .collect();
        for (id, audio) in own {
            if let Some(source) = state.source(&id) {
                let on = source.audio().is_none_or(|audio| audio.enabled);
                let recorded = Recorded::Own(OwnAudio(audio));
                targets.entry(id).or_insert(Target { recorded, on });
            }
        }
        let off: BTreeSet<SourceId> = state
            .sources()
            .filter(|source| source.audio().is_some_and(|audio| !audio.enabled))
            .map(|source| source.id().clone())
            .collect();
        let chains: BTreeMap<SourceId, Vec<Chained>> = state
            .sources()
            .map(|source| (source.id().clone(), chain_of(source.filters())))
            .filter(|(_, chain)| !chain.is_empty())
            .collect();
        let mut wanted = lock(&self.wanted.state);
        if wanted.chains != chains {
            wanted.chains = chains;
            self.wanted.changed.notify_all();
        }
        if wanted.targets != targets || wanted.off != off {
            wanted.targets = targets;
            wanted.off = off;
            changed(&mut wanted, &self.wanted.changed);
        }
    }

    /// Brings the live sources' sound in line with `live`, and wakes the program
    /// stage's thread when it changed.
    pub(crate) fn sync_live(&mut self, live: BTreeMap<SourceId, LiveAudio>) {
        let mut wanted = lock(&self.wanted.state);
        if wanted.live != live {
            wanted.live = live;
            changed(&mut wanted, &self.wanted.changed);
        }
    }

    /// Has the program stage's thread run CLAP filters with `hosts`, adding
    /// `plugins` (each kind's plugin file and CLAP id) to those earlier scans found,
    /// and wakes it, so a CLAP filter waiting for its kind starts.
    pub(crate) fn add_clap_plugins(
        &mut self,
        hosts: Arc<dyn PluginHosts>,
        plugins: impl IntoIterator<Item = (String, (PathBuf, String))>,
    ) {
        let mut wanted = lock(&self.wanted.state);
        let mut all = wanted
            .clap
            .as_ref()
            .map(|catalog| catalog.plugins.clone())
            .unwrap_or_default();
        all.extend(plugins);
        wanted.clap = Some(Arc::new(ClapCatalog {
            hosts,
            plugins: all,
            policy: SupervisorPolicy::default(),
        }));
        self.wanted.changed.notify_all();
    }

    /// The wanted set, for the program stage.
    pub(crate) fn wanted(&self) -> Arc<Wanted> {
        Arc::clone(&self.wanted)
    }

    /// The audio sources' open mixer inputs.
    pub(crate) fn inputs(&self) -> MutexGuard<'_, BTreeMap<SourceId, InputControl>> {
        lock(&self.wanted.routed.inputs)
    }

    /// Whether an input opened or closed since the last call.
    pub(crate) fn take_inputs_changed(&self) -> bool {
        self.wanted.routed.changed.swap(false, Ordering::AcqRel)
    }

    /// Lists `input` as `source_id`'s, as the program stage does when it opens one.
    #[cfg(test)]
    pub(crate) fn insert_input(&self, source_id: SourceId, input: InputControl) {
        self.wanted.routed.insert(source_id, input);
    }

    /// The packets `source_id`'s mixer input has received, as the program stage's last
    /// pass saw them.
    #[cfg(test)]
    pub(crate) fn packets(&self, source_id: &SourceId) -> Option<u64> {
        lock(&self.wanted.state).packets.get(source_id).copied()
    }

    /// `source_id`'s mixer input and its chain's filters, as the program stage's last
    /// pass saw them.
    #[cfg(test)]
    pub(crate) fn keyed(&self, source_id: &SourceId) -> Option<Keyed> {
        lock(&self.wanted.state).keyed.get(source_id).cloned()
    }

    /// The same, as the first pass that recorded `source_id` saw it.
    #[cfg(test)]
    pub(crate) fn first_keyed(&self, source_id: &SourceId) -> Option<Keyed> {
        lock(&self.wanted.state).first_keyed.get(source_id).cloned()
    }

    /// How the program stage fares with `source_id`, while it runs.
    #[cfg(test)]
    pub(crate) fn status(&self, source_id: &SourceId) -> Option<AudioStatus> {
        lock(&self.wanted.state).status.get(source_id).cloned()
    }

    /// How the program stage fares with `bus_id`'s monitor, while it runs.
    #[cfg(test)]
    pub(crate) fn monitor_status(&self, bus_id: &BusId) -> Option<AudioStatus> {
        lock(&self.wanted.state).monitor_status.get(bus_id).cloned()
    }
}

/// After a change to the wanted set: a deleted source, or one whose audio is off, has no
/// status from now on, even before the thread closes its input; and the thread wakes.
fn changed(wanted: &mut WantedState, wake: &Condvar) {
    let wants = Wants::of(wanted);
    wanted.status.retain(|id, _| wants.names(id));
    wake.notify_all();
}

/// One input the program records: the source whose input it is.
type Key = SourceId;

/// What one input records, resolved as far as it can be without the OS.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Want {
    Target(AudioInputTarget),
    /// The running process with this executable name.
    App(String),
    /// A live source's own sound.
    Live(LiveAudio),
    /// A running source's own audio.
    Own(OwnAudio),
    /// The audio input paired with the video device with this ID, or with the first one
    /// listed.
    Paired(Option<DeviceId>),
    /// A network sender's stream, by name, held this long.
    Network {
        sender: String,
        latency_ms: u32,
    },
}

impl Want {
    fn of(recorded: &Recorded) -> Self {
        let target = match recorded {
            Recorded::Device(target) => target,
            Recorded::Own(audio) => return Self::Own(audio.clone()),
            Recorded::Paired(device) => return Self::Paired(device.clone().map(DeviceId::new)),
        };
        match target {
            AudioTarget::Input { device: None } => Self::Target(AudioInputTarget::DefaultInput),
            AudioTarget::Input {
                device: Some(device),
            } => Self::Target(AudioInputTarget::Input(DeviceId::new(device.clone()))),
            AudioTarget::Desktop { device: None } => {
                Self::Target(AudioInputTarget::DefaultOutputLoopback)
            }
            AudioTarget::Desktop {
                device: Some(device),
            } => Self::Target(AudioInputTarget::OutputLoopback(DeviceId::new(
                device.clone(),
            ))),
            AudioTarget::App { exe } => Self::App(exe.clone()),
            AudioTarget::Network {
                transport: jstream_sources::Transport::Jtunnel,
                sender,
                latency_ms,
            } => Self::Network {
                sender: sender.clone(),
                latency_ms: *latency_ms,
            },
        }
    }
}

/// What the program stage's thread works from: a copy of the wanted set.
#[derive(Clone)]
struct Wants {
    targets: Targets,
    /// The live sources' sound, but for the sources whose audio is off.
    live: BTreeMap<SourceId, LiveAudio>,
    /// Each source's audio filter chain.
    chains: BTreeMap<SourceId, Vec<Chained>>,
    clap: Option<Arc<ClapCatalog>>,
    /// The bus monitors to play.
    monitors: BTreeMap<BusId, WantedMonitor>,
    /// The routed chains whose CLAP hosts run here.
    routed: RoutedChains,
}

impl Wants {
    fn of(state: &WantedState) -> Self {
        Self {
            monitors: state.monitors.clone(),
            targets: state.targets.clone(),
            live: state
                .live
                .iter()
                .filter(|(id, _)| !state.off.contains(*id))
                .map(|(id, live)| (id.clone(), live.clone()))
                .collect(),
            chains: state.chains.clone(),
            clap: state.clap.clone(),
            routed: state.routed_chains.clone(),
        }
    }

    /// Whether `id` is a source this opens an input for.
    fn names(&self, id: &SourceId) -> bool {
        self.targets.get(id).is_some_and(|target| target.on) || self.live.contains_key(id)
    }
}

/// The inputs to record: one per audio source, per running source's own audio and per
/// live source's sound whose audio is on.
fn wanted_inputs(wants: &Wants) -> BTreeMap<Key, Want> {
    wants
        .targets
        .iter()
        .filter(|(_, target)| target.on)
        .map(|(id, target)| (id.clone(), Want::of(&target.recorded)))
        .chain(
            wants
                .live
                .iter()
                .map(|(id, live)| (id.clone(), Want::Live(live.clone()))),
        )
        .collect()
}

/// The program stage's audio inputs and the thread that keeps them in line with the
/// collection. Dropping it stops the thread and closes every input: each stream stops
/// before its input control goes, so no ring is freed on a real-time thread
/// (docs/RULES.md#R-RT-003).
pub(crate) struct AudioInputs {
    open: Arc<Mutex<Open>>,
    wanted: Arc<Wanted>,
    stop: Arc<AtomicBool>,
    thread: Option<JoinHandle<()>>,
}

/// The open inputs. Only the program stage's thread and its owner take this lock.
struct Open {
    mixer: MixerControl,
    /// Where each audio source's input is listed for the routing.
    wanted: Arc<Wanted>,
    audio: Arc<dyn AudioIo>,
    /// Where a webcam's paired audio input is looked up.
    video_devices: Arc<dyn VideoDevices>,
    /// The media clock a live source's sound is stamped on.
    clock: Arc<dyn MediaClock>,
    ledger: Arc<Mutex<DropLedger>>,
    inputs: BTreeMap<Key, Input>,
    /// Inputs whose removal the mixer's command queue could not take yet.
    removing: Vec<InputControl>,
    /// Where each opened monitor's feed goes: the mixer thread.
    monitor_routes: SyncSender<MonitorRoute>,
    /// Each wanted bus monitor, and its device stream while it plays.
    monitors: BTreeMap<BusId, MonitorSlot>,
    /// The hosts of the master chain's CLAP filters.
    master_hosts: ClapHosts,
    /// The hosts of each output tap's CLAP filters, by output.
    output_hosts: BTreeMap<OutputId, ClapHosts>,
    /// The hosts of the master chain's CLAP filters on each other bus that feeds an
    /// output, by bus.
    bus_hosts: BTreeMap<BusId, ClapHosts>,
}

/// One wanted bus monitor, and its stream while it plays.
struct MonitorSlot {
    want: WantedMonitor,
    live: Option<LiveMonitor>,
    /// Why it isn't playing, once that has been reported.
    unavailable: Option<String>,
}

/// A playing monitor.
struct LiveMonitor {
    /// Declared first, so the stream (and the player it calls) stops before the rest
    /// goes.
    stream: Box<dyn AudioStream>,
    control: MonitorControl,
    /// Set when the monitor closes: the mixer thread then lets go of its feed.
    closed: Arc<AtomicBool>,
}

/// One wanted input, and its stream while it records.
struct Input {
    want: Want,
    live: Option<Live>,
    /// Why it isn't recording, once that has been reported.
    unavailable: Option<String>,
}

/// A recording input.
struct Live {
    /// Declared first, so the stream (and the producer it calls) stops before the
    /// control below lets go of the ring.
    stream: Box<dyn AudioStream>,
    control: InputControl,
    drops: DropSourceId,
    /// The process an application input records.
    pid: Option<u32>,
    /// The source's filters on this input.
    chain: Chain,
}

impl AudioInputs {
    /// Opens the inputs the collection wants on `mixer`, then starts the thread that
    /// follows the collection. An input that can't be opened is unavailable, not an
    /// error.
    ///
    /// # Errors
    /// The thread could not be started.
    pub(crate) fn start(
        mixer: MixerControl,
        audio: Arc<dyn AudioIo>,
        video_devices: Arc<dyn VideoDevices>,
        clock: Arc<dyn MediaClock>,
        wanted: Arc<Wanted>,
        ledger: Arc<Mutex<DropLedger>>,
        monitor_routes: SyncSender<MonitorRoute>,
    ) -> Result<Self, String> {
        let open = Arc::new(Mutex::new(Open {
            mixer,
            wanted: Arc::clone(&wanted),
            audio,
            video_devices,
            clock,
            ledger,
            inputs: BTreeMap::new(),
            removing: Vec::new(),
            monitor_routes,
            monitors: BTreeMap::new(),
            master_hosts: ClapHosts::default(),
            output_hosts: BTreeMap::new(),
            bus_hosts: BTreeMap::new(),
        }));
        let stop = Arc::new(AtomicBool::new(false));
        let mut inputs = Self {
            open,
            wanted,
            stop,
            thread: None,
        };
        let wants = Wants::of(&lock(&inputs.wanted.state));
        let pass = lock(&inputs.open).reconcile(&wants);
        pass.finish(&inputs.wanted, &wants);
        let thread = thread::Builder::new()
            .name("jstream-audio-sources".into())
            .spawn({
                let open = Arc::clone(&inputs.open);
                let wanted = Arc::clone(&inputs.wanted);
                let stop = Arc::clone(&inputs.stop);
                move || run(&open, &wanted, &stop)
            })
            .map_err(|err| format!("starting the jstream-audio-sources thread: {err}"))?;
        inputs.thread = Some(thread);
        Ok(inputs)
    }

    /// Stops the thread and closes every input, latching their drop counters.
    pub(crate) fn close(&mut self) {
        self.stop.store(true, Ordering::Release);
        {
            // Under the wanted lock, so the thread is either waiting (and is woken) or
            // will see the flag before it waits again.
            let _wanted = lock(&self.wanted.state);
            self.wanted.changed.notify_all();
        }
        if let Some(thread) = self.thread.take()
            && let Err(err) = thread.join()
        {
            tracing::error!(panic = ?err, "the jstream-audio-sources thread panicked");
        }
        // Cleared first, so no status says recording once a stream has stopped.
        {
            let mut state = lock(&self.wanted.state);
            state.status.clear();
            state.monitor_status.clear();
        }
        let mut open = lock(&self.open);
        for (key, input) in std::mem::take(&mut open.inputs) {
            if let Some(live) = input.live {
                open.close(&key, live);
            }
        }
        open.removing.clear();
        // Their hosts stop; the routing's filters on their blocks pass dry until the
        // mixer goes too.
        open.master_hosts = ClapHosts::default();
        open.output_hosts.clear();
        open.bus_hosts.clear();
        open.wanted.routed.set_blocks(RoutedBlocks::default());
        for slot in std::mem::take(&mut open.monitors).into_values() {
            if let Some(live) = slot.live {
                close_monitor(live);
            }
        }
    }
}

impl Drop for AudioInputs {
    fn drop(&mut self) {
        self.close();
    }
}

/// The thread: reconciles whenever the collection changes, and on every tick.
fn run(open: &Mutex<Open>, wanted: &Wanted, stop: &AtomicBool) {
    loop {
        let wants = {
            let state = lock(&wanted.state);
            if stop.load(Ordering::Acquire) {
                return;
            }
            let state = wanted
                .changed
                .wait_timeout(state, TICK)
                .unwrap_or_else(std::sync::PoisonError::into_inner)
                .0;
            if stop.load(Ordering::Acquire) {
                return;
            }
            Wants::of(&state)
        };
        let pass = lock(open).reconcile(&wants);
        pass.finish(wanted, &wants);
    }
}

/// What one reconcile pass did: each source's and monitor's status, and what to log
/// once the inputs' lock is released (nothing is logged under a lock).
struct Pass {
    status: BTreeMap<SourceId, AudioStatus>,
    monitor_status: BTreeMap<BusId, AudioStatus>,
    notes: Vec<Note>,
    /// Each source's mixer input's packets so far, for tests.
    #[cfg(test)]
    packets: BTreeMap<SourceId, u64>,
    /// Each source's mixer input and its chain's filters, for tests.
    #[cfg(test)]
    keyed: BTreeMap<SourceId, Keyed>,
}

/// A recording source's mixer input, and each of its chain's filters' resolved key and
/// mixer id ([`Chain::keys`]), for tests.
#[cfg(test)]
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct Keyed {
    pub(crate) input: InputId,
    pub(crate) filters: Vec<(Option<InputId>, Option<jstream_audio::FilterId>)>,
}

/// A change in one input worth a log line.
enum Note {
    Reopening(Key, &'static str),
    Available(Key),
    Unavailable(Key, String),
    /// A filter, or a filter's new settings, the mixer refused.
    Refused(Key, String),
    MonitorReopening(BusId),
    MonitorAvailable(BusId),
    MonitorUnavailable(BusId, String),
    /// A CLAP filter's host on the master chain, or on this output's tap.
    Routed(Option<OutputId>, String),
    /// A master CLAP filter's host on this bus, which feeds an output.
    RoutedBus(BusId, String),
}

impl Pass {
    /// Logs the pass's notes and records the statuses. Called with no lock held.
    fn finish(self, wanted: &Wanted, wants: &Wants) {
        for note in &self.notes {
            match note {
                Note::Reopening(key, reason) => {
                    tracing::info!(input = ?key, reason, "audio input stopped; reopening it");
                }
                Note::Available(key) => {
                    tracing::info!(input = ?key, "audio input is available again");
                }
                Note::Unavailable(key, reason) => {
                    tracing::warn!(input = ?key, reason, "audio input is unavailable");
                }
                Note::Refused(key, reason) => {
                    tracing::warn!(input = ?key, reason, "audio filter not applied");
                }
                Note::MonitorReopening(bus_id) => {
                    tracing::info!(bus_id = %bus_id, "monitor stream failed; reopening it");
                }
                Note::MonitorAvailable(bus_id) => {
                    tracing::info!(bus_id = %bus_id, "monitor is playing again");
                }
                Note::MonitorUnavailable(bus_id, reason) => {
                    tracing::warn!(bus_id = %bus_id, reason, "monitor is unavailable");
                }
                Note::Routed(None, reason) => {
                    tracing::warn!(reason, "master filter");
                }
                Note::Routed(Some(output_id), reason) => {
                    tracing::warn!(output_id = %output_id, reason, "output filter");
                }
                Note::RoutedBus(bus_id, reason) => {
                    tracing::warn!(bus_id = %bus_id, reason, "master filter on a bus");
                }
            }
        }
        let mut state = lock(&wanted.state);
        #[cfg(test)]
        {
            state.packets = self.packets;
            for (id, keyed) in &self.keyed {
                state
                    .first_keyed
                    .entry(id.clone())
                    .or_insert_with(|| keyed.clone());
            }
            state.keyed = self.keyed;
        }
        let now = Wants::of(&state);
        state.status = self
            .status
            .into_iter()
            .filter(|(id, _)| wants.names(id) && now.names(id))
            .collect();
        state.monitor_status = self
            .monitor_status
            .into_iter()
            .filter(|(id, _)| wants.monitors.contains_key(id) && now.monitors.contains_key(id))
            .collect();
    }
}

impl Open {
    /// Brings the inputs in line with `targets` and returns each source's status and
    /// what to log:
    /// closes the inputs no longer wanted or wanted differently, reopens failed ones and
    /// those whose application exited, opens every input that isn't recording, and
    /// brings each source input's filters in line with its chain.
    fn reconcile(&mut self, wants: &Wants) -> Pass {
        let now = Instant::now();
        let mut notes = Vec::new();
        self.removing.retain(|control| !control.remove());
        let wanted = wanted_inputs(wants);
        let stale: Vec<Key> = self
            .inputs
            .iter()
            .filter(|(key, input)| wanted.get(key) != Some(&input.want))
            .map(|(key, _)| key.clone())
            .collect();
        for key in stale {
            if let Some(Input {
                live: Some(live), ..
            }) = self.inputs.remove(&key)
            {
                self.close(&key, live);
            }
        }
        // Listed once per pass, and only when an application is wanted.
        let processes = wanted
            .values()
            .any(|want| matches!(want, Want::App(_)))
            .then(|| self.audio.processes());
        // Likewise the video devices, only when a webcam's paired audio has to be opened:
        // it isn't recording, or its stream failed.
        let devices = wanted
            .iter()
            .any(|(key, want)| {
                matches!(want, Want::Paired(_))
                    && self.inputs.get(key).is_none_or(|input| {
                        input
                            .live
                            .as_ref()
                            .is_none_or(|live| live.control.stats().failed)
                    })
            })
            .then(|| self.video_devices.devices());
        for (key, want) in wanted {
            let mut input = self.inputs.remove(&key).unwrap_or(Input {
                want,
                live: None,
                unavailable: None,
            });
            if let Some(live) = input.live.take() {
                if let Some(reason) = ended(&live, &input.want, processes.as_ref()) {
                    notes.push(Note::Reopening(key.clone(), reason));
                    self.close(&key, live);
                } else {
                    input.live = Some(live);
                }
            }
            if input.live.is_none() {
                match self.open(&key, &input.want, processes.as_ref(), devices.as_ref()) {
                    Ok(live) => {
                        if input.unavailable.take().is_some() {
                            notes.push(Note::Available(key.clone()));
                        }
                        input.live = Some(live);
                    }
                    Err(reason) => {
                        if input.unavailable.as_ref() != Some(&reason) {
                            notes.push(Note::Unavailable(key.clone(), reason.clone()));
                        }
                        input.unavailable = Some(reason);
                    }
                }
            }
            self.inputs.insert(key, input);
        }
        // Chains run once every input is open, so a compressor's key finds
        // the input of a source that sorts after its own.
        let playing: BTreeMap<SourceId, InputId> = self
            .inputs
            .iter()
            .filter_map(|(key, input)| match (key, &input.live) {
                (id, Some(live)) => Some((id.clone(), live.control.id())),
                _ => None,
            })
            .collect();
        for (key, input) in &mut self.inputs {
            if let (id, Some(live)) = (key, input.live.as_mut()) {
                let chain = wants.chains.get(id).map_or(&[][..], Vec::as_slice);
                let chain = resolve_keys(chain, |source| playing.get(source).copied());
                let clap = Clap::Run(wants.clap.as_deref());
                for reason in live.chain.apply(&live.control, &chain, clap, now) {
                    notes.push(Note::Refused(key.clone(), reason));
                }
            }
        }
        let status = self
            .inputs
            .iter()
            .map(|(id, input)| {
                let status = match (&input.live, &input.unavailable) {
                    (Some(_), _) => AudioStatus::Recording,
                    (None, reason) => AudioStatus::Unavailable(reason.clone().unwrap_or_default()),
                };
                (id.clone(), status)
            })
            .collect();
        let monitor_status = self.reconcile_monitors(wants, &mut notes);
        self.reconcile_routed(wants, now, &mut notes);
        #[cfg(test)]
        let packets = self
            .inputs
            .iter()
            .filter_map(|(key, input)| {
                let (id, Some(live)) = (key, &input.live) else {
                    return None;
                };
                Some((id.clone(), live.control.stats().packets))
            })
            .collect();
        #[cfg(test)]
        let keyed = self
            .inputs
            .iter()
            .filter_map(|(key, input)| {
                let (id, Some(live)) = (key, &input.live) else {
                    return None;
                };
                let keyed = Keyed {
                    input: live.control.id(),
                    filters: live.chain.keys(),
                };
                Some((id.clone(), keyed))
            })
            .collect();
        Pass {
            status,
            monitor_status,
            notes,
            #[cfg(test)]
            packets,
            #[cfg(test)]
            keyed,
        }
    }

    /// Runs the hosts of the routed chains' CLAP filters: starts those
    /// wanted, stops the rest, ticks them and sends them their settings, then lists
    /// each ready host's block for the routing.
    fn reconcile_routed(&mut self, wants: &Wants, now: Instant, notes: &mut Vec<Note>) {
        let master = self.mixer.master();
        let format = (master.mixer_rate(), master.mixer_block_frames());
        let clap = wants.clap.as_deref();
        let routed = &wants.routed;
        for reason in self.master_hosts.sync(&routed.master, clap, format, now) {
            notes.push(Note::Routed(None, reason));
        }
        self.master_hosts.send(&routed.master);
        // A bus that no longer feeds an output stops its hosts.
        self.bus_hosts.retain(|id, _| routed.buses.contains(id));
        for bus_id in &routed.buses {
            let hosts = self.bus_hosts.entry(bus_id.clone()).or_default();
            for reason in hosts.sync(&routed.master, clap, format, now) {
                notes.push(Note::RoutedBus(bus_id.clone(), reason));
            }
            hosts.send(&routed.master);
        }
        // An output no longer tapped stops its hosts.
        self.output_hosts
            .retain(|id, _| routed.outputs.contains_key(id));
        for (output_id, chain) in &routed.outputs {
            let hosts = self.output_hosts.entry(output_id.clone()).or_default();
            for reason in hosts.sync(chain, clap, format, now) {
                notes.push(Note::Routed(Some(output_id.clone()), reason));
            }
            hosts.send(chain);
        }
        self.wanted.routed.set_blocks(RoutedBlocks {
            master: self.master_hosts.blocks(),
            outputs: self
                .output_hosts
                .iter()
                .map(|(id, hosts)| (id.clone(), hosts.blocks()))
                .filter(|(_, blocks)| !blocks.is_empty())
                .collect(),
            buses: self
                .bus_hosts
                .iter()
                .map(|(id, hosts)| (id.clone(), hosts.blocks()))
                .filter(|(_, blocks)| !blocks.is_empty())
                .collect(),
        });
    }

    /// Brings the monitors in line with `wants`: closes those no longer wanted or
    /// wanted differently, reopens failed ones, and opens every one that isn't
    /// playing. Returns each monitor's status.
    fn reconcile_monitors(
        &mut self,
        wants: &Wants,
        notes: &mut Vec<Note>,
    ) -> BTreeMap<BusId, AudioStatus> {
        let stale: Vec<BusId> = self
            .monitors
            .iter()
            .filter(|(id, slot)| wants.monitors.get(*id) != Some(&slot.want))
            .map(|(id, _)| id.clone())
            .collect();
        for id in stale {
            if let Some(MonitorSlot {
                live: Some(live), ..
            }) = self.monitors.remove(&id)
            {
                close_monitor(live);
            }
        }
        let mut status = BTreeMap::new();
        for (id, want) in &wants.monitors {
            let mut slot = self.monitors.remove(id).unwrap_or(MonitorSlot {
                want: want.clone(),
                live: None,
                unavailable: None,
            });
            if let Some(live) = slot.live.take() {
                if live.control.stats().failed {
                    notes.push(Note::MonitorReopening(id.clone()));
                    close_monitor(live);
                } else {
                    slot.live = Some(live);
                }
            }
            if slot.live.is_none() {
                match self.open_monitor(&slot.want) {
                    Ok(live) => {
                        if slot.unavailable.take().is_some() {
                            notes.push(Note::MonitorAvailable(id.clone()));
                        }
                        slot.live = Some(live);
                    }
                    Err(reason) => {
                        if slot.unavailable.as_ref() != Some(&reason) {
                            notes.push(Note::MonitorUnavailable(id.clone(), reason.clone()));
                        }
                        slot.unavailable = Some(reason);
                    }
                }
            }
            status.insert(
                id.clone(),
                match (&slot.live, &slot.unavailable) {
                    (Some(_), _) => AudioStatus::Recording,
                    (None, reason) => AudioStatus::Unavailable(reason.clone().unwrap_or_default()),
                },
            );
            self.monitors.insert(id.clone(), slot);
        }
        status
    }

    /// Opens one monitor: starts its device's stream on a socket, builds the monitor
    /// for the format the stream reports and plugs its player in, then hands its feed
    /// to the mixer thread.
    fn open_monitor(&mut self, want: &WantedMonitor) -> Result<LiveMonitor, String> {
        let tap = match want.monitor.tap {
            MonitorTap::PreFilters => jstream_audio::MonitorTap::PreFilters,
            MonitorTap::PostFilters => jstream_audio::MonitorTap::PostFilters,
            _ => return Err("the monitor's tap point is not one this engine knows".into()),
        };
        let target = if want.monitor.device.is_empty() {
            AudioOutputTarget::DefaultOutput
        } else {
            AudioOutputTarget::Output(DeviceId::new(want.monitor.device.clone()))
        };
        let (socket, plug) = monitor_socket();
        let stream = self
            .audio
            .open_output(&target, Box::new(socket))
            .map_err(|err| err.to_string())?;
        let Monitor {
            feed,
            player,
            control,
        } = self
            .mixer
            .add_monitor(stream.format())
            .map_err(|err| err.to_string())?;
        if !plug.plug(player) {
            return Err("the device's stream stopped while it opened".into());
        }
        let closed = Arc::new(AtomicBool::new(false));
        self.monitor_routes
            .try_send(MonitorRoute {
                bus: want.bus,
                tap,
                feed,
                closed: Arc::clone(&closed),
            })
            .map_err(|_| "the mixer thread is not taking monitors".to_owned())?;
        Ok(LiveMonitor {
            stream,
            control,
            closed,
        })
    }

    /// Opens one input: resolves its target, adds a mixer input in the format the
    /// device delivers (sent to master at unity, as every new input is), and starts the
    /// stream that feeds it. An audio source's input opens muted and is listed for the
    /// routing, which sets it up as the collection says; the default microphone and
    /// desktop inputs stay as they open.
    fn open(
        &mut self,
        key: &Key,
        want: &Want,
        processes: Option<&Result<Vec<AudioProcess>, jstream_platform::PlatformError>>,
        devices: Option<&Result<Vec<VideoDeviceInfo>, PlatformError>>,
    ) -> Result<Live, String> {
        let (target, pid) = match want {
            Want::Paired(device) => {
                let devices = match devices {
                    Some(Ok(devices)) => devices,
                    Some(Err(err)) => return Err(format!("listing video devices: {err}")),
                    None => return Err("video devices were not listed".into()),
                };
                (paired_input(devices, device.as_ref())?, None)
            }
            Want::Live(live) => {
                return self.open_live(key, live);
            }
            Want::Own(audio) => return self.open_own(key, audio),
            Want::Network { sender, latency_ms } => {
                return self.open_network(key, sender, *latency_ms);
            }
            Want::Target(target) => (target.clone(), None),
            Want::App(exe) => {
                let processes = match processes {
                    Some(Ok(processes)) => processes,
                    Some(Err(err)) => return Err(format!("listing processes: {err}")),
                    None => return Err("processes were not listed".into()),
                };
                let pid = find_app(processes, exe)?;
                (AudioInputTarget::ProcessLoopback { pid }, Some(pid))
            }
        };
        let format = self
            .audio
            .input_format(&target)
            .map_err(|err| err.to_string())?;
        let (producer, control) = self
            .mixer
            .add_input(format)
            .map_err(|err| format!("mixer input: {err}"))?;
        control.set_muted(true);
        let stream = match self.audio.open_input(&target, Box::new(producer)) {
            Ok(stream) if stream.format() == format => stream,
            Ok(stream) => {
                let opened = stream.format();
                drop(stream);
                self.remove(control);
                return Err(format!(
                    "the device changed its format while opening ({opened:?}, not {format:?})"
                ));
            }
            Err(err) => {
                self.remove(control);
                return Err(err.to_string());
            }
        };
        let drops = lock_ledger(&self.ledger).add(AudioInputDrops::new(control.clone()));
        self.wanted.routed.insert(key.clone(), control.clone());
        Ok(Live {
            stream,
            control,
            drops,
            pid,
            chain: Chain::default(),
        })
    }

    /// Opens a network sender's stream: a mixer input in the format its
    /// stream arrives in, fed by the JTunnel receiver's thread, opened muted and listed
    /// for the routing as a device's is. Unavailable while the receiver is off, the
    /// sender isn't accepted, or nothing has arrived from it yet.
    fn open_network(&mut self, key: &Key, sender: &str, latency_ms: u32) -> Result<Live, String> {
        let Some(receiver) = self.wanted.jtunnel_receiver() else {
            return Err("receiving from JTunnel senders is off on this machine".into());
        };
        let format = receiver.input_format(sender)?;
        let (producer, control) = self
            .mixer
            .add_input(format)
            .map_err(|err| format!("mixer input: {err}"))?;
        control.set_muted(true);
        let stream = match receiver.open(sender, latency_ms, Box::new(producer)) {
            Ok(stream) if stream.format() == format => stream,
            Ok(_) => {
                self.remove(control);
                return Err(format!(
                    "the JTunnel sender `{sender}` changed its rate while opening"
                ));
            }
            Err(err) => {
                self.remove(control);
                return Err(err);
            }
        };
        let drops = lock_ledger(&self.ledger).add(AudioInputDrops::new(control.clone()));
        self.wanted.routed.insert(key.clone(), control.clone());
        Ok(Live {
            stream,
            control,
            drops,
            pid: None,
            chain: Chain::default(),
        })
    }

    /// Opens a running source's own audio: a mixer input in the format it makes, fed by
    /// the source, opened muted and listed for the routing as an audio source's is.
    fn open_own(&mut self, key: &Key, audio: &OwnAudio) -> Result<Live, String> {
        let format = audio.0.format();
        let (producer, control) = self
            .mixer
            .add_input(format)
            .map_err(|err| format!("mixer input: {err}"))?;
        control.set_muted(true);
        let stream = audio.0.open(Box::new(producer));
        let drops = lock_ledger(&self.ledger).add(AudioInputDrops::new(control.clone()));
        self.wanted.routed.insert(key.clone(), control.clone());
        Ok(Live {
            stream,
            control,
            drops,
            pid: None,
            chain: Chain::default(),
        })
    }

    /// Opens a live source's sound: a mixer input in its format, fed by the source's
    /// own stream, opened muted and listed for the routing as an audio source's is.
    fn open_live(&mut self, id: &SourceId, live: &LiveAudio) -> Result<Live, String> {
        let (producer, control) = self
            .mixer
            .add_input(live.audio.format())
            .map_err(|err| format!("mixer input: {err}"))?;
        control.set_muted(true);
        let stream = match live
            .audio
            .open(Box::new(producer), Arc::clone(&self.clock), live.start)
        {
            Ok(stream) => stream,
            Err(err) => {
                self.remove(control);
                return Err(err);
            }
        };
        let drops = lock_ledger(&self.ledger).add(AudioInputDrops::new(control.clone()));
        self.wanted.routed.insert(id.clone(), control.clone());
        Ok(Live {
            stream,
            control,
            drops,
            pid: None,
            chain: Chain::default(),
        })
    }

    /// Stops a recording input and removes it from the mixer and the routing, latching
    /// its drops.
    fn close(&mut self, key: &Key, live: Live) {
        self.wanted.routed.remove(key);
        let Live {
            stream,
            control,
            drops,
            ..
        } = live;
        drop(stream);
        lock_ledger(&self.ledger).remove(drops);
        self.remove(control);
    }

    /// Removes an input from the mixer, or retries on a later pass when its command
    /// queue is full.
    fn remove(&mut self, control: InputControl) {
        if !control.remove() {
            self.removing.push(control);
        }
    }
}

/// Stops a monitor's stream, and tells the mixer thread to let go of its feed.
fn close_monitor(live: LiveMonitor) {
    let LiveMonitor { stream, closed, .. } = live;
    closed.store(true, Ordering::Release);
    drop(stream);
}

/// Why a recording input has to be reopened, if it does: its stream failed, or the
/// application it records exited.
fn ended(
    live: &Live,
    want: &Want,
    processes: Option<&Result<Vec<AudioProcess>, jstream_platform::PlatformError>>,
) -> Option<&'static str> {
    if live.control.stats().failed {
        return Some("the stream failed");
    }
    if let (Want::App(exe), Some(pid), Some(Ok(processes))) = (want, live.pid, processes)
        && !processes
            .iter()
            .any(|p| p.pid == pid && p.exe.eq_ignore_ascii_case(exe))
    {
        return Some("the application exited");
    }
    None
}

/// The audio input paired with the video device `device`, or with the first one listed
/// when `None`.
fn paired_input(
    devices: &[VideoDeviceInfo],
    device: Option<&DeviceId>,
) -> Result<AudioInputTarget, String> {
    let found = match device {
        Some(id) => devices
            .iter()
            .find(|info| &info.id == id)
            .ok_or_else(|| format!("the video device {} is not connected", id.as_str()))?,
        None => devices
            .first()
            .ok_or_else(|| String::from("no video device is connected"))?,
    };
    found
        .audio
        .clone()
        .map(AudioInputTarget::Input)
        .ok_or_else(|| format!("{} has no paired audio input", found.name))
}

/// The process that records application `exe`: of the processes with that executable
/// name, one whose parent is not one of them (so a browser's root, not a tab), lowest
/// ID first.
fn find_app(processes: &[AudioProcess], exe: &str) -> Result<u32, String> {
    if exe.is_empty() {
        return Err("no application is named".into());
    }
    let matching: Vec<&AudioProcess> = processes
        .iter()
        .filter(|p| p.exe.eq_ignore_ascii_case(exe))
        .collect();
    let root = matching
        .iter()
        .filter(|p| {
            p.parent_pid
                .is_none_or(|parent| !matching.iter().any(|m| m.pid == parent))
        })
        .map(|p| p.pid)
        .min();
    root.or_else(|| matching.iter().map(|p| p.pid).min())
        .ok_or_else(|| format!("{exe} is not running"))
}

#[cfg(test)]
mod tests {
    use super::{AudioProcess, find_app};

    fn process(pid: u32, parent_pid: Option<u32>, exe: &str) -> AudioProcess {
        AudioProcess {
            pid,
            parent_pid,
            exe: exe.into(),
        }
    }

    #[test]
    fn an_application_is_its_root_process() {
        let processes = [
            process(4, None, "System"),
            process(30, Some(20), "chrome.exe"),
            process(20, Some(10), "chrome.exe"),
            process(10, Some(4), "explorer.exe"),
            process(25, Some(20), "chrome.exe"),
        ];
        assert_eq!(find_app(&processes, "Chrome.EXE"), Ok(20));
        assert_eq!(find_app(&processes, "explorer.exe"), Ok(10));
        assert_eq!(
            find_app(&processes, "game.exe"),
            Err("game.exe is not running".into())
        );
        assert_eq!(
            find_app(&processes, ""),
            Err("no application is named".into())
        );
    }

    #[test]
    fn a_tree_without_a_root_falls_back_to_the_lowest_id() {
        // Each names the other as parent: no root, so the lowest ID.
        let processes = [
            process(7, Some(5), "game.exe"),
            process(5, Some(7), "game.exe"),
        ];
        assert_eq!(find_app(&processes, "game.exe"), Ok(5));
    }
}
