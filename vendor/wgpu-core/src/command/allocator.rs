use alloc::{boxed::Box, vec::Vec};

use crate::lock::{rank, Mutex};

// JStream patch (#1916, see `vendor/README.md`): the pool lets go of encoders. A raw
// encoder (a D3D12 command allocator, a Vulkan command pool) keeps the memory of the
// most commands it ever recorded, and the pool never shrank, so a busy stretch (many
// submits a frame, large command lists) stayed resident for the device's life. Here an
// encoder is destroyed instead of pooled once it is `MAX_AGE` old, and one left unused
// in the pool for `MAX_IDLE` is destroyed too. Without `std` (no clock) the pool keeps
// everything, as upstream does.
#[cfg(feature = "std")]
mod trim {
    use std::time::{Duration, Instant};

    /// How long an encoder is reused before it is destroyed on its next release.
    pub(super) const MAX_AGE: Duration = Duration::from_secs(5);
    /// How long an encoder may sit unused in the pool before it is destroyed.
    pub(super) const MAX_IDLE: Duration = Duration::from_secs(2);

    /// Where an encoder's box points, which names it while it lives.
    pub(super) fn key(encoder: &dyn hal::DynCommandEncoder) -> usize {
        core::ptr::from_ref(encoder).cast::<()>() as usize
    }

    /// When each encoder out of the pool was made.
    pub(super) type Born = crate::FastHashMap<usize, Instant>;

    pub(super) fn now() -> Instant {
        Instant::now()
    }
}

/// A pool of free [`wgpu_hal::CommandEncoder`]s, owned by a `Device`.
///
/// Each encoder in this list is in the "closed" state.
///
/// Since a raw [`CommandEncoder`][ce] is itself a pool for allocating
/// raw [`CommandBuffer`][cb]s, this is a pool of pools.
///
/// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
/// [ce]: hal::CommandEncoder
/// [cb]: hal::Api::CommandBuffer
pub(crate) struct CommandAllocator {
    free_encoders: Mutex<Pool>,
}

#[derive(Default)]
struct Pool {
    /// The free encoders, the most recently freed last.
    #[cfg(not(feature = "std"))]
    free: Vec<Box<dyn hal::DynCommandEncoder>>,
    /// The free encoders, the most recently freed last, each with when it was made and
    /// when it was freed.
    #[cfg(feature = "std")]
    free: Vec<(
        Box<dyn hal::DynCommandEncoder>,
        std::time::Instant,
        std::time::Instant,
    )>,
    #[cfg(feature = "std")]
    born: trim::Born,
}

impl CommandAllocator {
    pub(crate) fn new() -> Self {
        Self {
            free_encoders: Mutex::new(rank::COMMAND_ALLOCATOR_FREE_ENCODERS, Pool::default()),
        }
    }

    /// Return a fresh [`wgpu_hal::CommandEncoder`] in the "closed" state.
    ///
    /// If we have free encoders in the pool, take one of those. Otherwise,
    /// create a new one on `device`.
    ///
    /// [`wgpu_hal::CommandEncoder`]: hal::CommandEncoder
    pub(crate) fn acquire_encoder(
        &self,
        device: &dyn hal::DynDevice,
        queue: &dyn hal::DynQueue,
    ) -> Result<Box<dyn hal::DynCommandEncoder>, hal::DeviceError> {
        let mut pool = self.free_encoders.lock();
        #[cfg(feature = "std")]
        let (encoder, born) = match pool.free.pop() {
            Some((encoder, born, _)) => (encoder, born),
            None => (Self::create(device, queue)?, trim::now()),
        };
        #[cfg(not(feature = "std"))]
        let encoder = match pool.free.pop() {
            Some(encoder) => encoder,
            None => Self::create(device, queue)?,
        };
        #[cfg(feature = "std")]
        pool.born.insert(trim::key(encoder.as_ref()), born);
        Ok(encoder)
    }

    fn create(
        device: &dyn hal::DynDevice,
        queue: &dyn hal::DynQueue,
    ) -> Result<Box<dyn hal::DynCommandEncoder>, hal::DeviceError> {
        let hal_desc = hal::CommandEncoderDescriptor { label: None, queue };
        unsafe { device.create_command_encoder(&hal_desc) }
    }

    /// Add `encoder` back to the free pool, or, once it is old, destroy it; and destroy
    /// any left unused in the pool too long (see `trim`).
    pub(crate) fn release_encoder(&self, encoder: Box<dyn hal::DynCommandEncoder>) {
        let mut pool = self.free_encoders.lock();
        #[cfg(feature = "std")]
        {
            let now = trim::now();
            // An encoder taken before the pool knew it (none should be) counts as new.
            let born = pool
                .born
                .remove(&trim::key(encoder.as_ref()))
                .unwrap_or(now);
            // The least recently freed are first: those idle too long go.
            let idle = pool
                .free
                .iter()
                .take_while(|(_, _, freed)| now.duration_since(*freed) >= trim::MAX_IDLE)
                .count();
            let mut gone: Vec<_> = pool.free.drain(..idle).map(|(e, ..)| e).collect();
            if now.duration_since(born) < trim::MAX_AGE {
                pool.free.push((encoder, born, now));
            } else {
                gone.push(encoder);
            }
            // Destroy them outside the lock.
            drop(pool);
            drop(gone);
        }
        #[cfg(not(feature = "std"))]
        pool.free.push(encoder);
    }
}
