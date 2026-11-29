//! DIAGNOSTIC ONLY (#1916): the process's video memory per adapter as the OS counts it,
//! and its working set and private bytes.

use windows::Win32::Graphics::Dxgi::{
    CreateDXGIFactory1, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL,
    DXGI_QUERY_VIDEO_MEMORY_INFO, IDXGIAdapter3, IDXGIFactory1,
};
use windows::Win32::System::ProcessStatus::{
    GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS, PROCESS_MEMORY_COUNTERS_EX,
};
use windows::Win32::System::Threading::GetCurrentProcess;
use windows::core::Interface;

/// One line: each adapter's local and non-local usage (MiB), then the working set and
/// private bytes (MiB).
pub fn line() -> String {
    let mib = |b: u64| b >> 20;
    let mut out = String::new();
    if let Ok(factory) = unsafe { CreateDXGIFactory1::<IDXGIFactory1>() } {
        let mut i = 0;
        while let Ok(adapter) = unsafe { factory.EnumAdapters1(i) } {
            i += 1;
            let Ok(a3) = adapter.cast::<IDXGIAdapter3>() else {
                continue;
            };
            let mut local = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            let mut nonlocal = DXGI_QUERY_VIDEO_MEMORY_INFO::default();
            let _ = unsafe { a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_LOCAL, &mut local) };
            let _ = unsafe {
                a3.QueryVideoMemoryInfo(0, DXGI_MEMORY_SEGMENT_GROUP_NON_LOCAL, &mut nonlocal)
            };
            out.push_str(&format!(
                "a{}_local={} a{}_local_budget={} a{}_nonlocal={} ",
                i - 1,
                mib(local.CurrentUsage),
                i - 1,
                mib(local.Budget),
                i - 1,
                mib(nonlocal.CurrentUsage)
            ));
        }
    }
    let mut pmc = PROCESS_MEMORY_COUNTERS_EX::default();
    let ok = unsafe {
        GetProcessMemoryInfo(
            GetCurrentProcess(),
            (&raw mut pmc).cast::<PROCESS_MEMORY_COUNTERS>(),
            size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32,
        )
    };
    if ok.is_ok() {
        out.push_str(&format!(
            "ws={} private={}",
            mib(pmc.WorkingSetSize as u64),
            mib(pmc.PrivateUsage as u64)
        ));
    }
    out
}
