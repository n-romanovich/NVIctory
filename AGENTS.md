# Engineering and Agent Guidelines

This document defines the technical invariants, repository boundaries, and verification rules for automated coding agents and engineers working on NVIctory.

> [!CAUTION]
> Never read, copy, commit, or embed files from any user game directory into this repository. Keep all caches, saves, logs, and temporary benchmark outputs strictly outside the repository root.

## Repository Layout

NVIctory is organized as a Cargo workspace with ten crates under `crates/`, the main binary under `apps/victory`, policy tooling under `xtask`, and PowerShell/Python automation under `scripts/`.

| Path | Responsibility |
|---|---|
| `apps/victory` | CLI entrypoints (`run`, `selftest`, `launcher`, `translate`, `inspect`, `census`, `config`), classic Win32 GUI launcher, and hardware RTX self-test |
| `crates/victory-core` | Configuration resolution (`victory.toml`), path policy checks, and shared primitives |
| `crates/victory-pe` | PE32+ image parser, headers, sections, imports, TLS, and build metadata |
| `crates/victory-loader` | Image mapping, import binding, thunk generation, descriptor write-site scanning, and display resolution patching |
| `crates/victory-hle` | Xbox/GDK runtime emulation, `xmem` 2 MiB section allocator, sharded remapping locks, synchronous file cache, and GameInput |
| `crates/victory-gpu` | D3D12.X-to-D3D12 command translation, 1M NVIDIA descriptor heap management, shadow buffer AVX2 merging, async copy queues, and frame telemetry |
| `crates/victory-shader` | RDNA2/GFX10 decoder, control-flow structurer, IR optimizer, Wave64-to-Wave32 lowering, and DXIL bitcode emitter |
| `crates/victory-pipeline` | Disk-backed shader and PSO cache with atomic generation tracking |
| `crates/victory-formats` | Texture format mappings, swizzle layouts, and container parsers |
| `crates/victory-game` | Title metadata and console profile definitions |
| `xtask` | Automated repository asset policy verification (`cargo xtask policy`) |

## Non-Negotiable Technical Invariants

### 1. Wave32 Correctness on NVIDIA RTX

NVIDIA GPUs execute 32-lane warps (Wave32) and map 2D compute threadgroups in hardware-specific tile orders (such as 16x2). Any shader lowering change must uphold:

- **Thread ticket allocation (`VICTORY_THREAD_TICKET`):** Multi-wave 2D compute groups must derive console thread indices via the LDS group counter plus `wavePrefixOp` rank rather than rounding `WaveReadLaneFirst(flat_id)` to a multiple of 32.
- **LDS synchronization (`lds_meetings`, `split_lds`):** Barrier elision is only valid within straight-line basic blocks where no inter-wave LDS hazard crosses the removed barrier. Unconditional UAV fences on `s_barrier` must remain intact.
- **Zero refused compute PSOs:** Translated shaders must pass DXIL validation and D3D12 PSO creation on NVIDIA drivers without falling back to dropped draws.

### 2. Memory Safety and Remapping

- All `xmem` section allocations and remapping paths must respect the 256-shard 16 MiB lock hierarchy and `REMAP_EPOCH` invalidation to prevent torn reads or stale host views.
- AVX2 paths in `shadow.rs` and `plaincopy.rs` must guard alignment, page residency, and CPU feature availability (`is_x86_feature_detected!("avx2")`).
- Dynamic descriptor slots in `crates/victory-gpu/src/descriptor/host.rs` must stay within NVIDIA's 1,000,000 view heap limit (`view_heap_limit`) and recycle safely after GPU fence completion.

### 3. Asset Policy and File Size Limits

- `xtask/src/policy.rs` enforces a 512 KiB size cap on tracked source files. Keep `crates/victory-shader/src/emit/lower.rs` and `crates/victory-gpu/src/host.rs` strictly below 524,288 bytes.
- Never hardcode drive letters, user profile directories, or game dump paths in source files, scripts, or markdown documentation.
- Do not commit `__pycache__/`, `*.pyc`, `victory.toml`, `target/`, or temporary benchmark captures.

### 4. Windows PowerShell Compatibility

All `.ps1` scripts under `scripts/` must remain compatible with Windows PowerShell 5.1 as well as PowerShell 7+. Avoid `&&`, `||`, ternary operators (`?:`), and PowerShell 7-only cmdlet parameters such as `Get-ChildItem -MaxDepth`.

## Benchmark Integrity Rules

When measuring performance changes:

1. Always warm the shader and PSO cache first so `pipelines_made == 0.0` during the measurement window. Cold shader compilation invalidates FPS comparisons.
2. Verify that the measured window captures active 3D world gameplay (`draws >= 1500`), never the 30 FPS main menu or loading screens.
3. Report exact hardware specs, resolution, render mode (full Series X render vs reduced presets), mean/p50/p95 frame times, and visual verification results. Never extrapolate or scale FPS numbers across different hardware.

## Verification Checklist Before Finishing Any Task

Run all checks in sequence after the final edit:

```powershell
cargo xtask policy
cargo clippy --workspace --all-targets -- -D warnings
cargo test -p victory-shader --lib --locked emit::wave64_tests
git status --short
```

If `apps/victory` or `crates/victory-gpu` was modified, also verify a clean `release` build and live hardware self-test:

```powershell
$env:RUSTFLAGS = "-C target-cpu=x86-64-v3"
cargo build --release --locked -p victory
.\target\release\victory.exe selftest
```
