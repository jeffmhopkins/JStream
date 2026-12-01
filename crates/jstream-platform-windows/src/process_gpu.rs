//! How busy the process keeps the GPU on Windows, for `stats.tick`'s load (protocol
//! 0.216).
//!
//! # Behaviour
//!
//! **`WindowsProcessGpu`** (`ProcessGpu`): the `GPU Engine` performance counters through
//! PDH, the same counters Task Manager's GPU column reads. Windows' graphics kernel
//! keeps them for every adapter whatever its vendor (AMD, NVIDIA, Intel), so no vendor
//! library is needed. Each counter instance is one process's use of one engine of one
//! adapter (`pid_1234_luid_0x00000000_0x0000D1B4_phys_0_eng_0_engtype_3D`); the reader
//! adds its own process's `Utilization Percentage` per engine over the interval since
//! its previous reading, and reports the busiest engine, as Task Manager does. The
//! counter is added by its English name (`PdhAddEnglishCounterW`), so it is found on a
//! Windows in any language. Where the counters are missing or disabled the reader can't
//! be made, and the host hands the engine none.

use std::collections::HashMap;

/// The busiest engine's share among `samples`, each a `GPU Engine` instance name and its
/// `Utilization Percentage`, counting only process `pid`'s instances: in thousandths,
/// from 0 to 1000. A process's instances of one engine are added together, and a value
/// that isn't a finite number (a counter that failed) counts as 0.
#[cfg(any(windows, test))]
pub(crate) fn busiest_engine_permille<'a>(
    pid: u32,
    samples: impl IntoIterator<Item = (&'a str, f64)>,
) -> u32 {
    let mut engines: HashMap<&str, f64> = HashMap::new();
    for (name, percent) in samples {
        let Some(engine) = own_engine(pid, name) else {
            continue;
        };
        let percent = if percent.is_finite() {
            percent.max(0.0)
        } else {
            0.0
        };
        *engines.entry(engine).or_default() += percent;
    }
    let busiest = engines.values().copied().fold(0.0_f64, f64::max).min(100.0);
    // A share from 0 to 100 percent, so the thousandths round to 0..=1000 and the
    // cast is exact.
    (busiest * 10.0).round() as u32
}

/// The engine part of a `GPU Engine` instance name (`luid_…_phys_0_eng_0_engtype_3D`)
/// when the instance is process `pid`'s, or `None`.
#[cfg(any(windows, test))]
fn own_engine(pid: u32, name: &str) -> Option<&str> {
    let rest = name.strip_prefix("pid_")?;
    let (id, engine) = rest.split_once('_')?;
    (id.parse::<u32>().ok()? == pid).then_some(engine)
}

#[cfg(windows)]
pub use os::WindowsProcessGpu;

#[cfg(windows)]
mod os {
    use std::sync::Mutex;

    use jstream_platform::ProcessGpu;
    use windows::Win32::System::Performance::{
        PDH_CSTATUS_NEW_DATA, PDH_CSTATUS_VALID_DATA, PDH_FMT_COUNTERVALUE_ITEM_W, PDH_FMT_DOUBLE,
        PDH_HCOUNTER, PDH_HQUERY, PDH_MORE_DATA, PdhAddEnglishCounterW, PdhCloseQuery,
        PdhCollectQueryData, PdhGetFormattedCounterArrayW, PdhOpenQueryW,
    };
    use windows::Win32::System::Threading::GetCurrentProcessId;
    use windows::core::{PCWSTR, w};

    use super::busiest_engine_permille;

    /// The `GPU Engine` counters' utilization, as Task Manager reads it.
    const COUNTER: PCWSTR = w!(r"\GPU Engine(*)\Utilization Percentage");

    /// An open PDH query with its one counter, closed on drop.
    struct Query {
        query: PDH_HQUERY,
        counter: PDH_HCOUNTER,
    }

    // SAFETY: a PDH query handle isn't tied to the thread that opened it, and the reader
    // only uses it behind its mutex, one call at a time.
    unsafe impl Send for Query {}

    impl Drop for Query {
        fn drop(&mut self) {
            // SAFETY: the query was opened by `WindowsProcessGpu::new` and is closed once,
            // which also frees its counter.
            let _ = unsafe { PdhCloseQuery(self.query) };
        }
    }

    /// How busy the engine's process keeps the GPU, from the `GPU Engine` performance
    /// counters: its busiest engine's share since the previous reading.
    pub struct WindowsProcessGpu {
        query: Mutex<Query>,
        pid: u32,
    }

    impl std::fmt::Debug for WindowsProcessGpu {
        fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
            f.debug_struct("WindowsProcessGpu")
                .field("pid", &self.pid)
                .finish_non_exhaustive()
        }
    }

    impl WindowsProcessGpu {
        /// Opens the counters and takes the first reading, which the first
        /// [`busy_permille`](ProcessGpu::busy_permille) is measured from. `None` when
        /// this Windows has no `GPU Engine` counters (they arrived with Windows 10 1709
        /// and WDDM 2.x drivers) or they are disabled.
        pub fn new() -> Option<Self> {
            let mut handle = PDH_HQUERY(std::ptr::null_mut());
            // SAFETY: a null data source reads the live counters, and `handle` outlives
            // the call.
            if unsafe { PdhOpenQueryW(PCWSTR::null(), 0, &mut handle) } != 0 {
                return None;
            }
            let mut query = Query {
                query: handle,
                counter: PDH_HCOUNTER(std::ptr::null_mut()),
            };
            // SAFETY: the query is open, the path is a static wide string and the
            // counter handle outlives the call.
            if unsafe { PdhAddEnglishCounterW(query.query, COUNTER, 0, &mut query.counter) } != 0 {
                return None;
            }
            // SAFETY: the query is open.
            if unsafe { PdhCollectQueryData(query.query) } != 0 {
                return None;
            }
            // SAFETY: plain call with no arguments.
            let pid = unsafe { GetCurrentProcessId() };
            Some(Self {
                query: Mutex::new(query),
                pid,
            })
        }
    }

    impl ProcessGpu for WindowsProcessGpu {
        fn busy_permille(&self) -> Option<u32> {
            let query = self
                .query
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            // SAFETY: the query is open while `self` lives.
            if unsafe { PdhCollectQueryData(query.query) } != 0 {
                return None;
            }
            let mut bytes = 0u32;
            let mut count = 0u32;
            // SAFETY: with no buffer the call only writes the size it needs and the
            // count into the two locals.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    query.counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    None,
                )
            };
            if status != PDH_MORE_DATA {
                // No instance at all (no process uses the GPU) reads as idle.
                return (status == 0).then_some(0);
            }
            // Items first, then the names they point at; `u64`s keep the items'
            // alignment.
            let mut buffer = vec![0u64; usize::try_from(bytes).ok()?.div_ceil(8)];
            let items = buffer.as_mut_ptr().cast::<PDH_FMT_COUNTERVALUE_ITEM_W>();
            // SAFETY: the buffer holds at least `bytes` bytes, aligned for the items, and
            // lives until the slice below is dropped.
            let status = unsafe {
                PdhGetFormattedCounterArrayW(
                    query.counter,
                    PDH_FMT_DOUBLE,
                    &mut bytes,
                    &mut count,
                    Some(items),
                )
            };
            if status != 0 {
                return None;
            }
            // SAFETY: PDH wrote `count` initialized items at the buffer's start, within
            // the `bytes` it asked for.
            let items = unsafe { std::slice::from_raw_parts(items, usize::try_from(count).ok()?) };
            let samples: Vec<(String, f64)> = items
                .iter()
                .filter(|item| {
                    matches!(
                        item.FmtValue.CStatus,
                        PDH_CSTATUS_VALID_DATA | PDH_CSTATUS_NEW_DATA
                    )
                })
                .filter_map(|item| {
                    // SAFETY: each name is a NUL-terminated wide string inside the
                    // buffer, and the value was asked for as a double.
                    let name = unsafe { item.szName.to_string() }.ok()?;
                    // SAFETY: as above: `PDH_FMT_DOUBLE` fills the union's double.
                    let percent = unsafe { item.FmtValue.Anonymous.doubleValue };
                    Some((name, percent))
                })
                .collect();
            Some(busiest_engine_permille(
                self.pid,
                samples
                    .iter()
                    .map(|(name, percent)| (name.as_str(), *percent)),
            ))
        }
    }

    #[cfg(test)]
    mod tests {
        use super::WindowsProcessGpu;
        use jstream_platform::ProcessGpu;

        /// The counters open on a Windows with a display driver (every CI runner has at
        /// least the basic one), and each reading is a share from 0 to 1000.
        #[test]
        fn the_reader_gives_a_share_of_one_engine() {
            let Some(gpu) = WindowsProcessGpu::new() else {
                // A Server Core runner without the graphics counters: nothing to read.
                return;
            };
            for _ in 0..3 {
                let permille = gpu.busy_permille().expect("reads");
                assert!(permille <= 1000, "{permille}");
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::{busiest_engine_permille, own_engine};

    const ENGINE_3D: &str = "luid_0x00000000_0x0000D1B4_phys_0_eng_0_engtype_3D";

    #[test]
    fn an_instance_is_the_processs_by_its_pid() {
        assert_eq!(
            own_engine(1234, &format!("pid_1234_{ENGINE_3D}")),
            Some(ENGINE_3D)
        );
        assert_eq!(own_engine(123, &format!("pid_1234_{ENGINE_3D}")), None);
        assert_eq!(own_engine(1234, "pid_x_luid"), None);
        assert_eq!(own_engine(1234, "_Total"), None);
    }

    /// The busiest engine counts, its instances added; other processes' don't, and the
    /// share is capped at the whole engine.
    #[test]
    fn the_busiest_own_engine_is_the_share() {
        let decode = "luid_0x00000000_0x0000D1B4_phys_0_eng_3_engtype_VideoDecode";
        let samples = [
            (format!("pid_7_{ENGINE_3D}"), 30.0),
            (format!("pid_7_{ENGINE_3D}"), 11.54),
            (format!("pid_7_{decode}"), 20.0),
            (format!("pid_8_{ENGINE_3D}"), 90.0),
        ];
        let share =
            |pid| busiest_engine_permille(pid, samples.iter().map(|(n, v)| (n.as_str(), *v)));
        assert_eq!(share(7), 415, "41.54% on 3D");
        assert_eq!(share(8), 900);
        assert_eq!(share(9), 0, "a process with no instances is idle");
        let over = [
            (format!("pid_7_{ENGINE_3D}"), 70.0),
            (format!("pid_7_{ENGINE_3D}"), 60.0),
        ];
        assert_eq!(
            busiest_engine_permille(7, over.iter().map(|(n, v)| (n.as_str(), *v))),
            1000
        );
        let broken = [
            (format!("pid_7_{ENGINE_3D}"), f64::NAN),
            (format!("pid_7_{decode}"), -5.0),
        ];
        assert_eq!(
            busiest_engine_permille(7, broken.iter().map(|(n, v)| (n.as_str(), *v))),
            0
        );
    }
}
