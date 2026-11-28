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

---

## Iteration #2 — Ray-Walker 128-Byte Box Lookup Caching & Unmapped-Page Hit Guard

- **Target:** Eliminate redundant per-node directory lookups on every 128-byte BVH box node step and prevent spurious ray hits on unmapped 64 KiB pages that read back all zeros.
- **Root Causes:**
  1. `bvh_node_words()` in `crates/victory-shader/src/emit/intersect.rs` performed a second full directory load, fault-buffer check, and non-uniform descriptor heap index for bytes `64..127` of every 128-byte 32-bit float box node (`kind == 5`), even though 1,023 of 1,024 64-byte-aligned nodes remain inside the exact same 64 KiB page (`(low & 0xFFFF) <= 0xFF80`).
  2. When a 64 KiB page had no host copy yet (`copy == 0`), `rawBufferLoad` on the null view returned zeros (`[0, 0, 0, 0]`), which is a valid non-NaN AABB around the origin with child `0`, causing spurious traversal hits on unmapped pages.
- **Architectural Fix:**
  1. Return the `mapped` (`copy != 0`) predicate from `Lower::memory()` in `crates/victory-shader/src/emit/lower.rs` (keeping `lower.rs` well under the 512 KiB file size cap).
  2. Add `bvh_second_words()` in `crates/victory-shader/src/emit/intersect.rs`: fast-path `(low & 0xFFFF) <= 0xFF80` reuses the first half's `(handle, byte + 64, mapped)` with zero extra directory/fault/descriptor work; slow-path handles the 1-in-1,024 page-straddling node and merges via PHI nodes.
  3. Mask box hit predicates by `mapped` for both halves of a 128-byte box node so unmapped pages cleanly miss without changing sorted hit-order semantics.
- **Verification:**
  - `cargo xtask policy`: 215 files OK
  - `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings
  - `cargo test -p victory-shader --lib --locked emit::intersect_tests`: 7/7 hardware RTX tests PASS (bit-for-bit match against reference)
  - `cargo test -p victory-shader --lib --locked emit::wave64_tests`: 14/14 PASS

---

## Iteration #3 — Wave32 Per-Lane Water Transmission Tile Allocation

- **Target:** Eliminate 16x16 dark lighting blocks on water surfaces caused by cross-half-wave slot collisions in `CS_TransmissionVolumetrics_GenerateTiles` on 32-lane NVIDIA warps.
- **Root Cause:** The console shader allocates water tile list slots once per 64-lane wave via lane 0's `buffer_atomic_add` + per-lane ballot rank. On Wave32 hosts, the two 32-lane halves compute overlapping list indices without exact cross-half-wave ballot exchange, causing the second half to overwrite the first half's water tiles.
- **Architectural Fix:**
  - Added standalone module `crates/victory-shader/src/emit/water_tile_slots.rs` (zero size growth to `lower.rs`), verifying exact container digest, ISA byte length (`2112`), and FNV-1a code hash before rewriting both tile-list appends (`FRONT` and `BACK`) to per-lane `buffer_atomic_add` of `1` while preserving branch targets, waits, list-size loads, and downstream reversal logic.
  - Wired `emit::host_form()` in `crates/victory-shader/src/emit/mod.rs` to apply the rewrite automatically on Wave32 hosts (`VICTORY_WATER_TILE_SLOTS=0` opt-out).
- **Verification:**
  - `cargo xtask policy`: 216 files OK
  - `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings
  - `cargo test -p victory-shader --lib --locked emit::water_tile_slots`: 2/2 PASS
  - `cargo test -p victory-shader --lib --locked emit::wave64_tests`: 14/14 PASS
