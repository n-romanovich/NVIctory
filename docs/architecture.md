# NVIctory Architecture

NVIctory is a native Windows x64 and Direct3D 12 compatibility layer designed to run Xbox Series X|S titles directly on PC hardware with an emphasis on NVIDIA GeForce RTX GPUs. Because Xbox Series consoles use standard x86-64 CPUs, title code executes natively on the host processor without CPU instruction emulation. NVIctory supplies the console operating system ABI, memory model, audio/input subsystems, D3D12.X graphics translation, and RDNA2-to-DXIL shader compilation.

## High-Level Execution Pipeline

```text
Title PE32+ Image
       |
       v
[victory-pe & victory-loader]  Image mapping, import binding, thunks, Port 2 store hooks, resolution patch
       |
       +---> [victory-hle]     Xbox/GDK ABI, 2 MiB xmem sections, sharded remap locks, file cache, GameInput
       |
       +---> [victory-gpu]     D3D12.X command lists, 1M NVIDIA view heap, AVX2 shadow sync, copy queues
                   |
                   v
           [victory-shader]    RDNA2/GFX10 -> structured IR -> Wave64-to-Wave32 lowering -> DXIL 1.6+
                   |
                   v
          [victory-pipeline]   Disk-backed shader cache and generation-tracked D3D12 PSO library
```

## Workspace Crates

| Crate | Core Responsibility | Key Implementation Details |
|---|---|---|
| `victory-core` | Configuration and policy | Resolves `victory.toml` relative to the executable or `VICTORY_CONFIG`, validates external storage boundaries |
| `victory-pe` | PE32+ parsing | Reads headers, sections, import tables, TLS directories, and build identifiers without executing the binary |
| `victory-loader` | Native loading and patching | Maps sections into host address space, binds console imports to HLE thunks, scans descriptor write sites (`descriptor_sites.rs`), patches display modes (`resolution.rs`) |
| `victory-hle` | Console OS and memory HLE | Implements Win32/Xbox kernel APIs, `xmem` 2 MiB virtual memory sections, 256-shard 16 MiB remap locks, DirectStorage/synchronous file caching, and XInput/GameInput |
| `victory-gpu` | Direct3D 12 translation | Translates D3D12.X queues, command lists, indirect dispatches, placed resources, and descriptors to host D3D12; runs async submission, copy queues, and AVX2 memory synchronization |
| `victory-shader` | Shader translator | Decodes GFX10/RDNA2 ISA, reconstructs structured control flow, optimizes SSA IR, lowers Wave64 programs to NVIDIA Wave32, and emits validated DXIL bitcode |
| `victory-pipeline` | Caching layer | Persists translated DXIL and deterministic static-sampler host pipeline libraries (`host-pipelines.bin`) on disk with generation-safe atomic saves |
| `victory-formats` | Format and layout tables | Maps console pixel formats, tiled/swizzled texture layouts, and shader container structures |
| `victory-game` | Profile metadata | Console profile definitions (`series-x` 3840x2160 and `series-s` 1280x720) |
| `apps/victory` | User-facing binary | CLI commands, hardware RTX self-test (`selftest.rs`), and classic native Win32 launcher (`launcher.rs`) |

## Memory Model and Synchronization

The fundamental architectural difference between Xbox Series consoles and Windows PCs is unified memory versus discrete CPU RAM and GPU VRAM. Consoles allow the CPU and GPU to read and write the same physical pages directly through aliased virtual mappings. On PC, NVIctory bridges this gap through a multi-layered synchronization architecture:

### Virtual Memory and Remapping (`victory-hle/src/modules/xmem.rs`)

- **2 MiB Section Allocation:** Title physical allocations are backed by 2 MiB host sections tracked in a `BTreeMap` with explicit cleanup on close, reducing kernel page-table overhead during streaming.
- **256-Shard Remap Locks:** Address-space remapping is partitioned across 256 independent 16 MiB lock shards paired with a monotonic `REMAP_EPOCH` counter and per-page epoch stamps, eliminating global stalls when background threads remap streaming assets.
- **32-Bit Heap Arrangement:** Supports compact 32-bit address arrangement for Renderer Port 1 constant buffers.

### Host Shadow Synchronization (`victory-gpu/src/shadow.rs`, `plaincopy.rs`, `watch.rs`)

- **Write-Watch and Light Refresh:** Tracks dirty title pages via Windows write-watch and per-block guard bits (`VICTORY_LIGHT_REFRESH=1`), avoiding redundant copies of unchanged buffers.
- **AVX2 Merging and In-Place Copies:** `merge_piece_avx2` uses branch-skipping AVX2 vector scans to merge modified byte runs, while `plaincopy.rs` performs in-place copies with page-fault fallback for unmapped boundaries.
- **Parallel Deferred Execution:** Command list preparation executes deferred fills (`Step::Fill`) in parallel across worker threads, deduplicates `fill_ahead` upload ranges, and pools `shadow::exact` lookups under `RwLock` with 6-core `shadow::wide` batching.
- **Dedicated Copy Queues (`VICTORY_QUEUE2=3`):** Offloads shader write readbacks and host-to-GPU uploads onto asynchronous D3D12 copy queues alongside the direct graphics queue.
- **Pipeline Throttling & Small UAV Fast Path (`pipeline.rs`, `small_uav.rs`):** Throttles background PSO compilation during active 3D gameplay (`WORLD_ACTIVE`) so driver compiles never stall frame pacing, and routes small UAVs through a dedicated fast path.

## Descriptor Heap and Renderer Ports

Console titles frequently allocate descriptor heaps exceeding 1,000,000 entries and write raw descriptor bytes directly from CPU memory via `memcpy` or inline stores.

| Mechanism | Module | Purpose |
|---|---|---|
| NVIDIA 1M Heap Fit | `victory-gpu/src/descriptor/host.rs` | Respects NVIDIA's hardware 1,000,000 CBV/SRV/UAV view heap limit, clamping out-of-range indices safely and recycling dynamic slots immediately after flight completion |
| Beside-Prepare Sync | `victory-gpu/src/descriptor.rs` | Mirrors title descriptor heap pages on a background worker (`VICTORY_SYNC_BESIDE=1`) concurrently with command-list preparation |
| Renderer Port 1 | `victory-gpu/src/port.rs` | Routes table constant views directly through a dedicated 32-bit heap arrangement |
| Renderer Port 2 | `victory-gpu/src/port_descriptors.rs` & `victory-loader/src/descriptor_sites.rs` | Patches title descriptor store sites so CPU descriptor writes notify the host mirror directly without full-page rescans |

## Shader Compilation Pipeline (`victory-shader`)

Every console shader container passes through five stages before reaching Direct3D 12:

1. **Decoding:** Parses GFX10/RDNA2 machine code, user-data SGPR layouts, resource bindings, and static samplers.
2. **Control-Flow Structuring (`structure.rs`):** Recovers structured loops, branches, and convergence points required by DXIL.
3. **IR Construction and Optimization (`ir.rs`):** Builds SSA intermediate representation and runs dead-code elimination, constant folding, and signature interpolation reconciliation (`shader.rs`).
4. **Wave64-to-Wave32 Lowering (`lower.rs`):** Adapts 64-lane console wavefront assumptions to 32-lane NVIDIA warps while preserving exact LDS, ballot, first-lane, and 2D compute thread-group semantics.
5. **DXIL Bitcode Emission and Caching:** Emits signed Shader Model 6.6+ DXIL bitcode and stores the result in `victory-pipeline` so subsequent launches skip translation.

For deep technical details on the NVIDIA-specific shader fixes, see [docs/nvidia-rtx-guide.md](nvidia-rtx-guide.md).

## Telemetry and Diagnostics

- **Live Bottleneck Window Tag (`victory-gpu/src/host.rs`):** Continuously classifies the dominant per-frame cost (`[PSO-WARM]`, `[GPU]`, `[CPU-COPY]`, `[CPU-BACK]`, `[CPU-TEX]`, `[CPU-PREP]`, `[OK]`) directly in the window title bar.
- **Structured Frame Logging (`victory-gpu/src/framelog.rs`):** Emits periodic per-frame breakdowns and machine-readable `BENCH_SUMMARY` JSON records for automated benchmarking and A/B regression analysis.
- **Diagnostics Feature Flag:** Compiling with `--profile diag --features diagnostics` enables D3D12 Debug Layer hooks, DRED breadcrumbs, frame target captures, and extended timeline profiling without adding overhead to the `release` build (Fat LTO + `mimalloc`).
