//! The engine's load for `stats.tick` (protocol 0.48): when the engine started, the
//! process CPU time the host lets it read, the share of the GPU the process keeps busy
//! (protocol 0.216) where the host reads it, and the idle heartbeat.
//!
//! The program frames come from the [`RenderHub`](crate::runtime::RenderHub), which the
//! render thread counts into; this module adds the clock, the CPU time and the GPU use
//! beside them.
//! While an output runs, the program stage's `jstream-stats` thread emits the ticks.
//! While none runs, the heartbeat a host starts ([`Engine::start_stats_heartbeat`])
//! emits one about once a second, so a client sees the engine's CPU use when idle too.
//!
//! [`Engine::start_stats_heartbeat`]: crate::Engine::start_stats_heartbeat
//!
//! # Engine load
//!
//! Each tick also carries the engine's load (`load.rs`): the milliseconds since the engine
//! started, the program frames drawn so far, the process's CPU time and the logical CPUs.
//! The render thread counts each tick it composites into the
//! [`RenderHub`](src/runtime/render.rs) (one relaxed atomic add, R-RT-003), across every
//! run of the program stage, so the total only grows and stops while no output runs. A
//! skipped tick is not a frame. The CPU time comes from the `ProcessCpu` the host hands
//! [`Engine::set_process_cpu`](src/engine.rs); the sampler reads it before it takes the
//! collection lock. Without one, `cpu_ms` is left out. The GPU share comes the same way
//! from the `ProcessGpu` the host hands [`Engine::set_process_gpu`](src/engine.rs), capped
//! at 1000 thousandths; it is no total but the reader's share since its previous reading,
//! so each tick's covers the interval since the last tick. Without one (every host but
//! Windows today), `gpu_permille` is left out.
//!
//! While no output runs there is no sampler, so a host that wants ticks while idle calls
//! [`Engine::start_stats_heartbeat`](src/engine.rs): a `jstream-stats-idle` thread that
//! holds the engine weakly and emits a tick about once a second while no program stage's
//! `jstream-stats` thread runs, ending once the last engine handle is gone. The daemon and
//! the desktop app start it; tests and an embedding host call `emit_stats_tick` as before.

use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use jstream_platform::{ProcessCpu, ProcessGpu};
use jstream_protocol::EngineLoad;

use crate::lock;

/// What a `stats.tick`'s load reads besides the render hub.
pub(crate) struct LoadMeter {
    started: Instant,
    cpu: Mutex<Option<Arc<dyn ProcessCpu>>>,
    gpu: Mutex<Option<Arc<dyn ProcessGpu>>>,
    cpus: u32,
    /// How many program stages' `jstream-stats` threads run: while any does, the
    /// heartbeat leaves the ticks to it.
    tickers: AtomicUsize,
    /// Whether a heartbeat thread was started, so a second start does nothing.
    heartbeat: AtomicBool,
}

impl Default for LoadMeter {
    fn default() -> Self {
        let cpus = std::thread::available_parallelism()
            .ok()
            .and_then(|n| u32::try_from(n.get()).ok())
            .unwrap_or(0);
        Self {
            started: Instant::now(),
            cpu: Mutex::new(None),
            gpu: Mutex::new(None),
            cpus,
            tickers: AtomicUsize::new(0),
            heartbeat: AtomicBool::new(false),
        }
    }
}

impl LoadMeter {
    /// Reads the process CPU time from `cpu` from now on.
    pub(crate) fn set_cpu(&self, cpu: Arc<dyn ProcessCpu>) {
        *lock(&self.cpu) = Some(cpu);
    }

    /// The process CPU time, or `None` with no reader or when the OS refused. Takes
    /// only this meter's own lock, to clone the reader: the call runs outside it.
    pub(crate) fn cpu_time(&self) -> Option<Duration> {
        let cpu = lock(&self.cpu).clone()?;
        cpu.cpu_time()
    }

    /// Reads the process's GPU use from `gpu` from now on.
    pub(crate) fn set_gpu(&self, gpu: Arc<dyn ProcessGpu>) {
        *lock(&self.gpu) = Some(gpu);
    }

    /// The share of its busiest GPU engine the process kept busy since the last
    /// reading, in thousandths up to 1000, or `None` with no reader or when the OS
    /// refused. Like [`cpu_time`](Self::cpu_time), the call runs outside this meter's
    /// lock.
    pub(crate) fn gpu_busy(&self) -> Option<u32> {
        let gpu = lock(&self.gpu).clone()?;
        gpu.busy_permille().map(|permille| permille.min(1000))
    }

    /// The load with `program_frames`, the CPU time `cpu` and the GPU share `gpu`,
    /// read now.
    pub(crate) fn load(
        &self,
        program_frames: u64,
        cpu: Option<Duration>,
        gpu: Option<u32>,
    ) -> EngineLoad {
        EngineLoad {
            elapsed_ms: millis(self.started.elapsed()),
            program_frames,
            cpu_ms: cpu.map(millis),
            cpus: self.cpus,
            gpu_permille: gpu,
        }
    }

    /// A program stage's `jstream-stats` thread started.
    pub(crate) fn ticker_started(&self) {
        self.tickers.fetch_add(1, Ordering::AcqRel);
    }

    /// A program stage's `jstream-stats` thread ended.
    pub(crate) fn ticker_ended(&self) {
        let _ = self
            .tickers
            .fetch_update(Ordering::AcqRel, Ordering::Acquire, |n| n.checked_sub(1));
    }

    /// Whether a program stage's `jstream-stats` thread runs.
    pub(crate) fn ticking(&self) -> bool {
        self.tickers.load(Ordering::Acquire) > 0
    }

    /// Claims the one heartbeat: `true` for the first caller only.
    pub(crate) fn claim_heartbeat(&self) -> bool {
        !self.heartbeat.swap(true, Ordering::AcqRel)
    }
}

/// `duration` in whole milliseconds, saturating.
fn millis(duration: Duration) -> u64 {
    u64::try_from(duration.as_millis()).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use super::LoadMeter;
    use jstream_platform::fake::{FakeCpu, FakeGpu};
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn the_load_reads_the_hosts_cpu_time_in_milliseconds() {
        let meter = LoadMeter::default();
        assert_eq!(meter.cpu_time(), None, "no reader yet");
        let cpu = FakeCpu::new();
        meter.set_cpu(Arc::new(cpu.clone()));
        cpu.set(Some(Duration::from_micros(1_500_900)));
        let load = meter.load(42, meter.cpu_time(), None);
        assert_eq!(load.program_frames, 42);
        assert_eq!(load.cpu_ms, Some(1_500));
        assert!(load.cpus >= 1, "this machine has a CPU");
        cpu.set(None);
        assert_eq!(meter.load(42, meter.cpu_time(), None).cpu_ms, None);
    }

    #[test]
    fn the_load_reads_the_hosts_gpu_use_capped_at_all_of_it() {
        let meter = LoadMeter::default();
        assert_eq!(meter.gpu_busy(), None, "no reader yet");
        let gpu = FakeGpu::new();
        meter.set_gpu(Arc::new(gpu.clone()));
        gpu.set(Some(415));
        assert_eq!(meter.gpu_busy(), Some(415));
        assert_eq!(
            meter.load(0, None, meter.gpu_busy()).gpu_permille,
            Some(415)
        );
        // A reader that overshoots reads as all of the engine.
        gpu.set(Some(1_200));
        assert_eq!(meter.gpu_busy(), Some(1_000));
        gpu.set(None);
        assert_eq!(meter.gpu_busy(), None);
    }

    #[test]
    fn the_heartbeat_is_claimed_once_and_tickers_are_counted() {
        let meter = LoadMeter::default();
        assert!(meter.claim_heartbeat());
        assert!(!meter.claim_heartbeat());
        assert!(!meter.ticking());
        meter.ticker_started();
        meter.ticker_started();
        meter.ticker_ended();
        assert!(meter.ticking(), "one stage still ticks");
        meter.ticker_ended();
        meter.ticker_ended();
        assert!(!meter.ticking(), "an extra end does not wrap");
    }
}
