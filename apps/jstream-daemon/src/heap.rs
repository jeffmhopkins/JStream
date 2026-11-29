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

static GLOBAL: &StatsAlloc<std::alloc::System> = &INSTRUMENTED_SYSTEM;

// DIAGNOSTIC ONLY
use std::alloc::{GlobalAlloc, Layout};
use std::cell::Cell;
use std::collections::HashMap;
use std::sync::Mutex;
struct Sites;
thread_local! { static IN: Cell<bool> = const { Cell::new(false) }; }
static MAP: Mutex<Option<HashMap<String, (u64, u64, u64)>>> = Mutex::new(None);
const BIG: usize = 32 * 1024;
thread_local! { static RNG: Cell<u64> = const { Cell::new(0x9e3779b97f4a7c15) }; }
static ON: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
fn note(size: usize) {
    if !ON.load(std::sync::atomic::Ordering::Relaxed) { return; }
    let real = size as u64;
    let w = if size >= BIG { size as u64 } else {
        let r = RNG.try_with(|r| { let mut x = r.get(); x ^= x << 13; x ^= x >> 7; x ^= x << 17; r.set(x); x }).unwrap_or(1);
        if (r % BIG as u64) >= size as u64 { return; }
        BIG as u64
    };
    let size = w as usize;
    let _ = IN.try_with(|f| {
        if f.get() { return; }
        f.set(true);
        let bt = std::backtrace::Backtrace::force_capture().to_string();
        let key: String = bt.lines().filter(|l| (l.contains("jstream") || l.contains("wgpu")) && !l.contains("heap.rs") && !l.contains("try_with")).take(10).collect::<Vec<_>>().join("\n");
        if let Ok(mut m) = MAP.lock() {
            let e = m.get_or_insert_with(HashMap::new).entry(key).or_insert((0, 0, 0));
            e.0 += 1; e.1 += size as u64; e.2 = e.2.max(real);
        }
        f.set(false);
    });
}
unsafe impl GlobalAlloc for Sites {
    unsafe fn alloc(&self, l: Layout) -> *mut u8 { note(l.size()); unsafe { GLOBAL.alloc(l) } }
    unsafe fn dealloc(&self, p: *mut u8, l: Layout) { unsafe { GLOBAL.dealloc(p, l) } }
    unsafe fn alloc_zeroed(&self, l: Layout) -> *mut u8 { note(l.size()); unsafe { GLOBAL.alloc_zeroed(l) } }
    unsafe fn realloc(&self, p: *mut u8, l: Layout, n: usize) -> *mut u8 { if n > l.size() { note(n); } unsafe { GLOBAL.realloc(p, l, n) } }
}
#[global_allocator]
static SITES: Sites = Sites;
fn dump_sites(path: &std::path::Path) {
    let was = IN.with(|f| f.replace(true));
    let mut out = String::new();
    if let Ok(m) = MAP.lock() {
        if let Some(m) = m.as_ref() {
            let mut v: Vec<_> = m.iter().collect();
            v.sort_by(|a, b| b.1.1.cmp(&a.1.1));
            for (k, (n, b, mx)) in v.iter().take(60) { out.push_str(&format!("=== {n} {b} {mx}\n{k}\n")); }
        }
    }
    let _ = std::fs::write(path, out);
    IN.with(|f| f.set(was));
}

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
    if std::env::var_os("JSTREAM_DIAG_SITES").is_some() { ON.store(true, std::sync::atomic::Ordering::Relaxed); }
    let mut partial = path.clone().into_os_string();
    partial.push(".partial");
    let partial = PathBuf::from(partial);
    let spawned = std::thread::Builder::new()
        .name("jstream-heap-stats".into())
        .spawn(move || {
            loop {
                let mut sp = path.clone().into_os_string(); sp.push(".sites"); dump_sites(std::path::Path::new(&sp));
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
