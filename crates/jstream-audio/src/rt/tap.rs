//! Output taps: an output's view of one bus after the master chain, through the output's
//! own audio chain.
//!
//! **The master chain** runs once per block on each bus that feeds an output: the master
//! bus, and each bus an output tap reads. Each such bus has its own copy, so a limiter on
//! the master never mixes two buses' state. The control plane builds one copy of a new
//! master filter per bus and sends them in one command, so every copy starts on the same
//! block; an edit or a removal reaches every copy the same way. It keeps each master
//! filter's spec with its edits applied, so a bus added later is built with the chain as
//! it stands. A bus that stops feeding outputs skips its copy, which restarts from silence
//! when the bus feeds one again.
//!
//! **A CLAP filter on the master chain** runs one plugin host per bus that feeds an output,
//! since a host takes one chain's blocks. The master bus's copy runs on the host the
//! filter was added with. Every other bus's copy starts as a stand-in that delays its dry
//! signal by the filter's latency, so the master chain's latency stays the same on every
//! bus, until `FilterControl::set_bus_host` gives it a host of its own; with no host it
//! goes back to the stand-in. The engine gives a bus its hosts while an output taps it.
//!
//! **A tap** (at most [`MAX_OUTPUT_TAPS`], reserved in `Mixer::new`) is built on the control
//! thread with its block buffer and its own chain, and reads silence once its bus is
//! removed. Its chain's latency is subtracted only from its own blocks' `pts`, since each
//! tap feeds its own encode. Removed taps and master copies go to the collector.

use super::chain::Chain;

/// Output taps the mixer can hold without growing its list on the mixer thread.
pub(crate) const MAX_OUTPUT_TAPS: usize = 16;

/// One output tap. Built on the control thread, block buffer included; owned by the
/// mixer thread once installed. Small: it moves by value, and its heap parts go to the
/// collector with it.
#[derive(Debug)]
pub(crate) struct Tap {
    pub(crate) id: u64,
    /// The bus slot it reads, and the bus it was added for: a tap whose bus is gone
    /// reads silence.
    pub(crate) slot: usize,
    pub(crate) bus: u64,
    pub(crate) chain: Box<Chain>,
    /// The last block, after the tap's chain: `block_frames` frames.
    pub(crate) block: Box<[[f32; 2]]>,
    /// The last block's presentation time, engine frames; `None` until the tap has
    /// run once.
    pub(crate) pts: Option<i64>,
}

impl Tap {
    pub(crate) fn new(
        id: u64,
        slot: usize,
        bus: u64,
        chain: Box<Chain>,
        block_frames: usize,
    ) -> Self {
        Self {
            id,
            slot,
            bus,
            chain,
            block: vec![[0.0; 2]; block_frames].into_boxed_slice(),
            pts: None,
        }
    }
}
