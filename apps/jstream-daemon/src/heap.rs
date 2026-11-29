//! Heap counters for perf runs, built only with the `heap-stats` feature (never in a
//! release the app ships): the daemon's global allocator counts every allocation,
//! deallocation and reallocation and their bytes (`stats_alloc`'s wrapper around the
//! system allocator, a few relaxed atomic adds a call), and, while `JSTREAM_HEAP_STATS`
//! names a file, a thread rewrites that file five times a second with the totals as one
//! JSON object. `cargo xtask perf3d` reads it before and after each window, so a
//! regression in what a frame allocates, or memory a switch turned off doesn't give
//! back, shows as a number.
//!
//! Docs: apps/jstream-daemon/README.md#design, xtask/perf/README.md#models

use std::path::PathBuf;
use std::time::Duration;

use stats_alloc::{INSTRUMENTED_SYSTEM, StatsAlloc};

#[global_allocator]
static GLOBAL: &StatsAlloc<std::alloc::System> = &INSTRUMENTED_SYSTEM;

/// The environment variable naming the file the totals are written to.
pub const ENV: &str = "JSTREAM_HEAP_STATS";

/// How often the file is rewritten.
const EVERY: Duration = Duration::from_millis(200);

/// The totals since the process started, as the JSON object the file holds.
fn totals() -> String {
    let s = GLOBAL.stats();
    // What is still allocated. A reallocation adds its growth to `bytes_allocated` and
    // its shrinking to `bytes_deallocated` already; `bytes_reallocated` is only their
    // net, so adding it would count growth twice.
    let live = (s.bytes_allocated as i128) - (s.bytes_deallocated as i128);
    format!(
        "{{\"allocations\":{},\"deallocations\":{},\"reallocations\":{},\
         \"bytes_allocated\":{},\"bytes_deallocated\":{},\"bytes_reallocated\":{},\
         \"live_bytes\":{live}}}\n",
        s.allocations,
        s.deallocations,
        s.reallocations,
        s.bytes_allocated,
        s.bytes_deallocated,
        s.bytes_reallocated,
    )
}

/// Starts the writer thread when `JSTREAM_HEAP_STATS` names a file; otherwise the
/// counters only count. Each write goes to a file beside it and is renamed over it, so
/// a reader never sees half of one.
pub fn start() {
    let Some(path) = std::env::var_os(ENV).filter(|p| !p.is_empty()) else {
        return;
    };
    let path = PathBuf::from(path);
    let mut partial = path.clone().into_os_string();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let spawned = std::thread::Builder::new()
        .name("jstream-heap-stats".into())
        .spawn(move || {
            loop {
                #[cfg(windows)]
                if std::env::var_os("JSTREAM_DIAG_BLOCKS").is_some() {
                    tracing::info!(vmem = %jstream_platform_windows::diag_vmem::line(), "DIAG vmem");
                }
                if std::fs::write(&partial, totals()).is_ok() {
                    let _ = std::fs::rename(&partial, &path);
                }
                std::thread::sleep(EVERY);
            }
        });
    match spawned {
        Ok(_) => tracing::info!(file = %ENV, "heap stats on"),
        Err(e) => tracing::warn!(error = %e, "heap stats: no writer thread"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn totals_count_this_process() {
        let before: serde_json::Value = serde_json::from_str(&totals()).expect("JSON");
        let kept = vec![0u8; 1 << 20];
        let after: serde_json::Value = serde_json::from_str(&totals()).expect("JSON");
        let n = |v: &serde_json::Value, k: &str| v[k].as_f64().expect(k);
        assert!(n(&after, "allocations") > n(&before, "allocations"));
        assert!(n(&after, "bytes_allocated") - n(&before, "bytes_allocated") >= f64::from(1 << 20));
        assert!(n(&after, "live_bytes") >= f64::from(1 << 20));
        drop(kept);
    }
}
