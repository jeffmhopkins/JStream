# #1905 diagnostics: perf3d at 1080p, MemoryUsage blocks against 8-16 MiB blocks,
# interleaved, each with a trace of every allocator heap made and destroyed.
# Run from the repository root: powershell -ExecutionPolicy Bypass -File diag-1905\run.ps1
$ErrorActionPreference = "Stop"
$out = "C:\ai\diag-1905-out"
New-Item -ItemType Directory -Force $out | Out-Null
cargo xtask perf3d --canvas 1920x1080 --out "$out\build-only" 2>&1 | Out-File "$out\build.log"
foreach ($round in 1, 2) {
  foreach ($blocks in "default", "8-16") {
    $name = "r$round-$blocks"
    if ($blocks -eq "default") { Remove-Item Env:XX_BLOCKS -ErrorAction SilentlyContinue } else { $env:XX_BLOCKS = $blocks }
    $env:GPUA_TRACE = "$out\$name-heaps.log"
    Remove-Item $env:GPUA_TRACE -ErrorAction SilentlyContinue
    cargo xtask perf3d --no-build --canvas 1920x1080 --out "$out\$name" 2>&1 | Out-File "$out\$name.log"
  }
}
Remove-Item Env:XX_BLOCKS, Env:GPUA_TRACE -ErrorAction SilentlyContinue
Compress-Archive -Force -Path "$out\*" -DestinationPath "C:\ai\diag-1905.zip"
