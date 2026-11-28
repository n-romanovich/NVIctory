# NVIctory Render Engineering Journal

Continuous autonomous rendering engineering log for NVIctory on NVIDIA GeForce RTX (Wave32, ReBAR, Native 4K Console Render).

---

## Iteration #1 — Real-Time RTGI via Async BVH Builder, VRAM Arenas, and Bounded Writeback

- **Target:** Eliminate dark/crushed indoor lighting and shadow-side face/wall blackness caused by disabled ray-tracing acceleration structure building.
- **Root Causes:**
  1. `builder_runs()` in `crates/victory-gpu/src/pipeline.rs` called synchronous `make::now(p)` on the recording thread, blocking 20.3s to compile 53 BVH builder PSOs, followed by `CS_RaytracingResolve` per-material shaders saturating the 500 ms frame wait budget and triggering the 30s GPU watchdog trap (`0xc0000005`).
  2. `crates/victory-gpu/src/memory.rs` mapped raw 40-bit addresses to 4 MiB title-RAM windows in `shadow.rs` and called `shadow.gpu_writes()` on every numbered copy; `crates/victory-gpu/src/draw.rs` likewise called `root_uav(..., writes=true)` and `STORES.set(t.stores)` for BVH builder dispatches. This spawned 1,000+ 2 MiB `VICTORY_BACK_OWN_VIEW` sections (96% RAM exhaustion) and copied GPU BVH scratch/structures back over live title RAM objects.
- **Architectural Fix:**
  1. Pre-queue all 53 BVH builder PSOs asynchronously at creation time (`make::queue_builder`) and make `builder_runs()` strictly non-blocking (`make::status` + `make::promote`).
  2. Add a dedicated non-blocking `rt_resolve` background queue (`no_wait = true`) for `CS_RaytracingResolve` shaders in `crates/victory-gpu/src/pipeline/make.rs`.
  3. Rewrite `crates/victory-gpu/src/memory.rs` with 64 MiB device-local (`D3D12_HEAP_TYPE_DEFAULT`) VRAM arenas, 64 KiB page slots, batched `CopyBufferRegion` + `HostList::defer_fill` uploads, ReBAR VRAM directory (`gpu_upload_buffer`) with CPU mirror, 512 MiB FIFO fault eviction (`FAULT_YOUNG = 128`), and 128 faults/frame cap.
  4. Bound BVH builder GPU-to-CPU writeback in both `memory.rs` and `draw.rs` strictly to small (`<= 256 KiB`) title buffers (compacted-size query results), keeping BVH structures and scratch memory resident on the GPU.
  5. Enable the BVH structure builder by default (`VICTORY_BVH_BUILDER=0` opt-out).
- **Verification (RTX 5060 Ti 16 GB, Native 4K, Warm Cache):**
  - `cargo xtask policy`: PASS
  - `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings
  - `victory selftest`: 64/64 Wave32 2D warp oracle PASS
  - Live 4K benchmark (`iter1_rt_arena2`, 117 world frames): **5.744 avg FPS** (`5.823 wall FPS`, `mean 174.1 ms`, `p50 171.5 ms`, `p95 211.4 ms`, `4,973.6 draws/frame`, `0 dropped_draws`, `0 refused_tables`, `0.0 pipelines_made`, `2,963 MB min_free_mb`).
  - Arena steady state: 30 VRAM arenas (1,873 MB), **0 faults/frame**, 0 evicts, 59 small readbacks.
  - Visual: Full indirect sunset bounce lighting restored on concrete walls, shadows, and indoor character surfaces (previously pitch black).
