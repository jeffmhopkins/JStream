Temporary diagnostics for #1905; not for merging. `gpu-allocator` 0.28.0 with a trace of each
heap (block) it makes and destroys, with the time each took, written to the file `GPUA_TRACE`
names. `XX_BLOCKS=a-b` sets `memory_hints()` to `Manual` blocks of a to b MiB. `run.ps1` runs
perf3d at 1080p twice per variant, interleaved.
