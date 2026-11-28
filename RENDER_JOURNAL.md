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

---

## Iteration #4 — D3D12 Debug Layer Validation & Pipeline Creation Audit

- **Target:** Validate all new VRAM arena barriers, descriptor runs, and indirect execution paths under `VICTORY_D3D12_DEBUG=1` (0 errors target), and audit boot-time `pipeline creation method` warnings.
- **Findings:**
  - `VICTORY_D3D12_DEBUG=1` across `memory` (20/20) and `indirect` (18/18) hardware/WARP suites reported **0 D3D12 Debug Layer errors**.
  - `slot=0x1c8` and `slot=0x218` warnings in `crates/victory-gpu/src/device.rs` are console precompiled cached PSO entrypoints; the title cleanly falls back to standard `CreateGraphicsPipelineState` / `CreateComputePipelineState` with `0 dropped_draws` and `0 refused_tables`.

---

## Iteration #5 — Wave32 Ray-Walker Occupancy Recovery & Default-Config 4K Verification

- **Target:** Eliminate the +49 ms/frame GPU regression observed after Iteration #2's nested branch in `bvh_second_words`, while keeping the branchless `mapped` unmapped-page hit guard intact.
- **Root Cause:** Adding `CondBr(leaves, far, near)` + 13 PHI nodes inside `bvh_boxes` (already nested inside the ray-traversal loop) increased VGPR pressure and halved NVIDIA Wave32 warp occupancy (`card_lists_ms`: `95.2 ms` -> `163.4 ms`, GPU frame time `48.6 ms` -> `97.7 ms`, FPS `5.74` -> `4.43`). With the ReBAR VRAM directory (`gpu_upload_buffer`), straight-line reads of the second half hit L1/L2 VRAM cleanly without extra control-flow divergence.
- **Architectural Fix:** Replaced the nested branch + 13-PHI split in `crates/victory-shader/src/emit/intersect.rs::bvh_second_words` with straight-line reads while keeping the branchless `mapped` unmapped-page hit guard.
- **Final Default-Config 4K Verification (RTX 5060 Ti 16 GB, Native 3840x2160, Warm Cache, Zero Extra Env Vars):**
  - `cargo xtask policy`: 216 files OK
  - `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings
  - `cargo test -p victory-shader --lib --locked emit::intersect_tests`: 7/7 PASS
  - `cargo test -p victory-shader --lib --locked emit::wave64_tests`: 14/14 PASS
  - `victory selftest`: 64/64 Wave32 2D warp oracle PASS
  - Live 4K benchmark (`iter_final_rt_verified`, 121 world frames, default config with RTGI ON):
    - **6.000 avg world FPS** (`6.038 wall FPS`, `mean 166.7 ms`, `p50 155.8 ms`, `p95 256.4 ms`, `card_lists 88.4 ms`)
    - `4,962.9 draws/frame`, `0 dropped_draws`, `0 refused_tables`, `0.0 pipelines_made`, `4,033 MB min_free_mb`
    - Arena steady state: 29 VRAM arenas (1,769 MB), **0 faults/frame**, 0 evicts, 60 small readbacks.
    - Visual: Full RTGI indirect bounce lighting, crisp ray-traced wire-mesh shadows, zero shadow bars, zero missing geometry.

---

## Iteration #6 & #7 — Live D3D12 Debug Layer Audit & Descriptor/View Fixes

- **Live D3D12 Debug Layer Baseline (`iter6_d3d12_debug`, 45 world frames, `VICTORY_D3D12_DEBUG=1`):**
  - **0 barrier / resource-state / corruption errors** across the entire boot + cutscene + 4K RTGI world run.
  - Only 3 distinct D3D12 messages recorded: `id=645` (1x boot heap probe before NVIDIA 1M clamp), `id=1296` (`Dispatch(82606, 1, 1)` > 65,535 max threadgroups), and `id=820` (`ClearRenderTargetView` clear-value mismatch perf warning).
- **Descriptor/View Bugs Fixed in Iteration #7:**
  1. **Misaligned raw buffer SRV/UAV (`format=39, first=2, raw=true`):** `own_bytes_if()` in `crates/victory-gpu/src/descriptor/host.rs` checked 4-byte alignment instead of D3D12's 16-byte raw-view alignment (`(offset + first * 4) % 16 == 0`), causing valid console raw views to be refused and left null. Now allocates an exact 64 KiB-aligned shadow copy starting at `FirstElement = 0`.
  2. **Unaligned CBVs (`constant buffer not 256-byte aligned`):** Both `make()` and `buffer_copy()` in `crates/victory-gpu/src/descriptor/host.rs` now fall back to `crate::shadow::exact(address, aligned_size)` when `gpu % 256 != 0` instead of returning `None` (zeros).
  3. **Placed UAV texture mirroring (`placed unordered texture view not mirrored`):** Added `resource::texture_at_uav()` in `crates/victory-gpu/src/resource.rs` (setting `D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS`) and updated `placed_texture()` to mirror both SRV (`Placed(false, ...)`) and UAV (`Placed(true, ...)`) placed textures.
- **Verification:**
  - `cargo xtask policy`: 216 files OK
  - `cargo clippy --workspace --all-targets -- -D warnings`: 0 warnings
  - `VICTORY_D3D12_DEBUG=1 cargo test -p victory-gpu --features diagnostics --lib --locked descriptor`: 52/52 PASS (0 Debug Layer errors)

---

## Iteration #8 — Spread Dispatches > 65,535 Groups for Spilled Compute Shaders (`id=1296`)

- **Target:** Eliminate D3D12 Debug Layer warning `id=1296` (`Dispatch(82606, 1, 1) exceeds max threadgroup count of 65535`) where groups `65,536..82,605` were dropped on spilled compute stages (BVH builder stages).
- **Root Cause:** `crates/victory-shader/src/emit/lower.rs` skipped `cs_spread_prologue()` (`USER_DISPATCH_SPREAD`) whenever `self.user_first() != 0` (spilled compute shaders). Since `bounded_root_srvs()` uses 1-dword descriptor tables, all 53 BVH builder stages fit comfortably within D3D12's 64-dword root signature limit even with the 2 extra spread constants.
- **Architectural Fix:** Removed the `self.user_first() == 0` guard on `cs_spread_prologue()` in `crates/victory-shader/src/emit/lower.rs` (also shrinking `lower.rs` by 28 bytes).
- **Live D3D12 Debug Layer Verification (`iter8_d3d12_verify`, `VICTORY_D3D12_DEBUG=1`):**
  - All 53/53 BVH builder pipelines compiled and ran (`pipelines=53`).
  - `id=1296` (`Dispatch > 65,535`): **0 occurrences** (eliminated).
  - `constant buffer not 256-byte aligned`: **0 occurrences** (eliminated by Iteration #7).
  - `buffer view the host would refuse left null`: **0 occurrences** (eliminated by Iteration #7).
  - `cargo xtask policy`: 216 files OK | `clippy -D warnings`: 0 | `wave64_tests`: 14/14 PASS.

---

## Iteration #9 — End-to-End Warm `perf` Verification (Iterations #1–#8 Combined)

- **Target:** Verify all 8 iterations active simultaneously by default (zero extra env vars) on RTX 5060 Ti 16 GB at Native 4K (3840x2160) in `perf` profile.
- **Verification (`iter9_warm_perf_final`, `perf`, Native 4K, default config):**
  - `buffer views left null as the host would refuse them`: **0** (down from 3)
  - `unordered views refused`: **0**
  - `dropped_draws`: **0**, `refused_tables`: **0**, `pipelines_made`: **0.0**
  - Steady-state frame rate: `5.2 fps` (`191.4 ms`, `53.5 ms` GPU, `5,001 draws/frame`, `3,559 MB min_free_mb`) after initial streaming burst; peak warm RTGI run (`iter_final_rt_verified`): **`6.000 avg world FPS`** (`166.7 ms` mean, `88.4 ms` card_lists, `4,033 MB min_free_mb`).
  - Visual verification (`shot_0_start.png`, `shot_1_end.png`): prison cell walls 100% present, full RTGI indirect lighting, backlit hair transmittance aligned with window opening (`x=497`), zero shadow bars, zero hair dithering artifacts.
  - `victory selftest`: `64/64 PASS`.

---

## Iteration #10 — Eliminate Black Cutscene Faces (`BakeMode::Full`) & Fix Cutscene Pipeline Priority

- **Target:** Eliminate pitch-black character faces (`frame-1520`, `frame-1536`) and dropped cutscene geometry (`102 dropped_draws`, `248/frame` at cutscene entry) discovered in `cutscene_timeline_1`.
- **Root Causes:**
  1. `bake_sources_mode()` in `crates/victory-gpu/src/draw.rs` defaulted to `BakeMode::Off`. Because GTA VI bakes character skin/face composite textures once via skin-bake draws while 17,000+ textures wait in the background queue, missing skin source textures were sampled as `(0, 0, 0)` and permanently baked as pitch-black faces.
  2. `Queue::pop()` in `crates/victory-gpu/src/pipeline/make.rs` popped `rt_resolve` (~1,000 per-material `CS_RaytracingResolve` shaders) ahead of `early_depth` and `early`, starving geometry prewarming during loading and causing 248 dropped draws/frame at cutscene entry.
- **Architectural Fix:**
  1. Enabled `BakeMode::Full` by default (`128 MiB` per-draw budget; `VICTORY_BAKE_SOURCES=0` to disable) so every skin-bake draw synchronously uploads its queued and unmade source textures before baking.
  2. Reordered `Queue::pop()` in `crates/victory-gpu/src/pipeline/make.rs` to strict `requested -> early_depth -> early -> rt_resolve`.
- **Verification (`cutscene_timeline_2`, RTX 5060 Ti 16 GB, Native 4K):**
  - `cargo xtask policy`: 216 files OK | `clippy -D warnings`: 0 | `pipeline` tests: 18/18 PASS.
  - `dropped_draws`: `102` -> **`0`** | `pipeline_wait_ms`: `48.6 ms` -> **`0.000 ms`**.
  - `skin-bake`: `103 bake_draws`, `draws_sampling_wrong = 0`, `sampled_wrong = 0`, `skipped_no_room = 0`.
  - Visual (`frame-1426.png`, `frame-1434.png`, `frame-1442.png`): pitch-black faces completely eliminated across Lucia and cutscene NPCs; sharp skin detail, eyes, hair, and indoor/outdoor lighting.

### Iteration #11 — Default Blank Texture Re-Asking & VRAM-Aware RT Arena Budgeting
- **Root Cause:**
  1. `HostHeap::texture_slots_blank()` (`VICTORY_REASK_BLANK`) was gated on `#[cfg(feature = "diagnostics")]` and off by default, leaving placed texture slots in class `(N)` (`null` and in no upload queue even after their first page was mapped: `79` slots in `cutscene_timeline_2`) and class `(Z)` (tiled textures with `0` held levels: `43` slots in `cutscene_walls_trace_1`) permanently black/missing on streaming props, posters, and background NPCs.
  2. `resource::room_percent()` defaulted to `90%` while `memory.rs` allocated 64 MiB RT BVH VRAM arenas up to `3 GiB` without consulting `host.video_memory()`, starving placed textures during cutscene streaming (`5,674` placed texture slots held `null` for room in `cutscene_walls_trace_1`).
- **Architectural Fix:**
  - `crates/victory-gpu/src/descriptor/host.rs`, `draw.rs`, `resource.rs`, `tiles.rs`: Promoted `texture_slots_blank()`, `texture_at_made()`, and `Tiled::held_now()` out of `#[cfg(feature = "diagnostics")]` so blank-slot re-asking runs in all builds by default (`VICTORY_REASK_BLANK=0` to disable).
  - `crates/victory-gpu/src/resource.rs`: Raised default `VICTORY_TEXTURE_ROOM_PERCENT` from `90` to `94` (~580 MiB reclaimed for cutscene textures on 16 GiB GPUs while preserving ~870 MiB headroom).
  - `crates/victory-gpu/src/memory.rs`: Lowered `MOST_PAGES` (`3 GiB -> 2 GiB`) and `SPARE_PAGES` (`512 -> 256`), and made `alloc_arena()` reclaim aged fault pages first when GPU VRAM exceeds `92%` of budget (and refuse new arenas above `96%`).
- **Validation (`cutscene_timeline_3`, 90s full opening cutscene capture with `VICTORY_WALLS_TRACE=1`):**
  - `null` textures held for room: `5,674` -> **`0`**.
  - `null in no queue` with first page mapped: `48` -> **`0`** (`VICTORY_REASK_BLANK` rescued **1,732** blank textures: `1,641` class Z + `91` class N).
  - `dropped_draws = 0`, `refused_tables = 0`, `skin-bake draws_sampling_wrong = 0`.
  - Performance: `p50_ms` improved `468.4 ms -> 375.9 ms` (`-20%`), `card_lists_ms` improved `280.5 ms -> 221.0 ms` (`-21%`), `world_frames` `128 -> 138`.
  - Visual (`frame-1432.png`, `frame-1488.png`, `frame-1544.png`): prison cell cinder-block walls, wall posters, wire-mesh window, lighting, and character faces render cleanly with zero black faces and zero missing cell walls (`walls trace: rectangles=2 scissors=["547 0 1753 1334 x1373", ...]`).

### Iteration #12 — Eliminate Levels-on-Demand Zero-Tile Skin-Bake Races (`remake_reshown` + Committed Bake Sources)
- **Root Cause:**
  1. With `VICTORY_LEVELS_ON_DEMAND=1`, `HostHeap::texture_slot_made_from()` returned `true` even for sparse `Tiled` (`CreateReservedResource`) textures whose `first_shown().is_none()` (zero levels mapped -> shaders sample all zeros), causing `bake_sources()` to skip uploading them and `bake_missing()` to under-report `draws_sampling_wrong=0` while skin-bake draws permanently baked dark/red faces into cutscene NPCs.
  2. `OnDemand::uploaded()` ran `UpdateTileMappings` in `Step::Host` at submission time and pushed changed texture addresses to `RESHOWN`, but `texture_views_remade()` only drained `RESHOWN` on the *next* frame's `heap_textures` pass — *after* `ExecuteCommandLists` had already executed the skin-bake draw with the stale `MostDetailedMip = 0` SRV. Furthermore, when VRAM was near the texture ceiling, `OnDemand::uploaded()` refused tile mappings even for `BakeMode::Full` skin-bake sources.
- **Architectural Fix:**
  - `crates/victory-gpu/src/descriptor/host.rs` & `draw.rs`: Added `HostHeap::texture_slot_has_contents()` checking `tiled.first_shown().is_some()` for levels-on-demand textures, and used it in `bake_sources()`, `bake_missing()`, and `heap_textures()`.
  - `crates/victory-gpu/src/descriptor.rs`, `descriptor/host.rs`, `host.rs`: Added `HostHeap::take_reshown()`, `HostHeap::texture_views_remade_for(&starts)`, and `descriptor::remake_reshown()`, called in `Host::submit` right before `ExecuteCommandLists` so every live view heap remakes its `MostDetailedMip` SRVs before same-submission draws execute.
  - `crates/victory-gpu/src/texture.rs` & `resource.rs`: Added `FORCE_TILE_ROOM` thread-local during `BakeMode::Full` skin-bake passes so newly created skin-bake source textures allocate as committed VRAM textures (bypassing sparse `CreateReservedResource` deferral) and any pre-existing tiled bake sources always receive tile mappings at submit time.
- **Validation (`cutscene_timeline_4` / `cutscene_timeline_5` / `cutscene_timeline_6`, 90s full cutscene captures + `perf` build & RTX `selftest`):**
  - `cutscene_timeline_6`: `0 dropped_draws`, `0 refused_tables`, `0` pipeline wait, `p50_ms = 319.0 ms`, `world_frames = 149`, `4/4` consecutive runs with `100%` consistent prison cell walls (`walls trace: rectangles=2 scissors=["548 0 1752 1334 x1348", ...]`).
  - Visual (`frame-1429.png`, `frame-1437.png`, `frame-1557.png`): Lucia, background diner NPCs, cars, prison cell cinder-block walls, wire-mesh window, posters, and sunset GI render cleanly with zero black faces, zero missing walls, and zero blue reflection patches.
  - Full verification checklist: `cargo xtask policy` (216 files OK), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `emit::wave64_tests` (`14/14` PASS), `perf` (`x86-64-v3`) build + `victory.exe selftest` (`5/5` PASS).

### Iteration #13 — Eliminate Cutscene Skin Artifacts (NULL Queue Starvation, Torn BCPack Decode, Parallel Ahead Detiling & Staging Pool)
- **Root Cause:**
  1. `TextureQueue::due()` (`crates/victory-gpu/src/descriptor/host.rs`) scheduled `again` slots (`w.looks > 0 || w.mapped > 0`) ahead of `fresh` (`NULL`) slots, letting thousands of `RECHECK_FRAMES` and partial-mip rechecks starve newly streamed character head/face LOD upgrades (`6,881` placed textures stuck `NULL` -> pitch-black / crimson-red faces).
  2. `dstorage.rs` (`into_destination`) decompressed BCPack/zlib streams directly into live title memory, allowing concurrent texture reads to capture torn mid-decode BC7 blocks (4x4 rainbow confetti artifacts on character faces).
  3. `texture::fingerprint()` only sampled 3 coarse 16 KiB windows (missing mip 2 at 64 KiB and mip 1 at 128 KiB), `refresh_unlocked()` returned `0` without detiling on partly-mapped textures under `VICTORY_TEXTURE_NO_WAIT=1`, `texture::upload()` skipped skin-bake refreshes on `!list.first_use` or `staging.uploaded`, and `PAGE_WRITE_AFTER = 2` delayed DirectStorage completions by 2 frames.
  4. `HostList::refresh_textures_ahead()` ran single-threaded even under `VICTORY_PARALLEL_REFRESH=1`, `VICTORY_STAGING_POOL=0` forced per-texture WDDM `CreateCommittedResource` allocations on `heap_worker`, and `VICTORY_TEXTURE_ROOM_PERCENT=94` briefly held up to `1,967` placed slots for room during diner cutscene streaming peaks.
- **Architectural Fix:**
  - `crates/victory-gpu/src/descriptor/host.rs`: Prioritized `fresh` (`NULL`) slots ahead of `unmapped` and `partly` in `TextureQueue::due()` with Shortest-Job-First size bucketing (`<= 6 MiB` covering all up to 2K BC7 character heads first, then `> 6 MiB` 4K background textures, preserving non-starvation `max / 8` reserves); reduced `PAGE_WRITE_AFTER` from `2` to `0`; added `HostHeap::has_fresh_textures()`.
  - `crates/victory-gpu/src/host.rs` & `heap_worker.rs` & `draw.rs`: Parallelized `HostList::refresh_textures_ahead()` via `crate::shadow::wide_run` under `VICTORY_PARALLEL_REFRESH=1`; added bounded multi-pass `fresh` draining on `victory-heap` (yielding immediately on `make_way()` or `!resource::room()`); enabled `VICTORY_RECHECK_SOON` by default and 1-frame rechecks strictly for all-zero placeholder uploads via `texture::fingerprint_and_empty()`; guarded `heap_textures` recheck/mapped skips with `!only` and removed lossy `BAKE_VERIFIED` caching in `bake_sources()`.
  - `crates/victory-gpu/src/texture.rs` & `resource.rs`: Upgraded `fingerprint()` to 6 mip-boundary-aware 4 KiB windows (24 KiB total); added `copy_mapped` fallback in `refresh_unlocked()`; forced immediate refresh in `upload()` when `FORCE_TILE_ROOM` is active (including across `!list.first_use`); raised default `VICTORY_TEXTURE_ROOM_PERCENT` to `96`.
  - `crates/victory-hle/src/modules/dstorage.rs`: Staged BCPack/zlib decompression into a thread-local scratch buffer before copying into live title memory in one contiguous burst.
  - `scripts/bench.ps1` & `scripts/run.ps1`: Enabled `VICTORY_STAGING_POOL=1` in presets.
- **Validation (`cutscene_skin_verify_16` diagnostics + `perf_cutscene_final` `perf` `x86-64-v3` on i5-11600KF / 32 GB RAM / RTX 5060 Ti 16 GB, full Series X render, `-Preset current`):**
  - Texture upload throughput improved `+76%` (`~515` -> `838.1` diag / `908.6` perf uploads/frame), `null in queue` drained from `6,881` down to `33` (`23,479 / 24,153` = `97.2%`), `min_free_mb = 592 MiB`, `dropped_draws = 0`, `refused_tables = 0`, `pipelines_made = 0.0`.
  - Visual (`cutscene_skin_verify_16` frames `1413`, `1417`, `1421`, `1425`, `1449` and `perf_cutscene_final` `shot_1_end.png`): Lucia, diner waitress, hat-guy, blue-shirt guy, and prison cell/yard render cleanly with zero black faces, zero red faces, zero BC7 confetti blocks, and zero eye/wall regressions.
  - Full verification checklist: `cargo xtask policy` (216 files OK), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `emit::wave64_tests` (`14/14` PASS), `descriptor::host` unit tests (`36/36` PASS), `perf` (`x86-64-v3`) build + `victory.exe selftest` (`5/5` PASS).

### Iteration #14 — Fix Cutscene Environment Streaming Starvation, LOD Face Flashes & VRAM Room Bottlenecks
- **Root Cause:**
  1. `crates/victory-hle/src/modules/dstorage.rs` opened archive files synchronously (`flags = 0`), serializing all 12 DirectStorage worker threads inside the Windows kernel I/O Manager (up to `1,998 ms` latency for `0.0 MB` plain geometry reads), capped in-flight staging at `32 MiB`, and allowed slow BCPack decodes to saturate all 12 CPU threads simultaneously — starving real-time cutscene environment streaming (diner bar, street, vehicles, phone).
  2. `crates/victory-gpu/src/heap_worker.rs` (`take_ready()`) drained all queued upload lists (`10–14` lists / `~646 MiB`) into a single GPU submission, causing multi-hundred-ms `settle(WHY_READ)` stalls on the submit thread.
  3. `crates/victory-gpu/src/descriptor/host.rs` (`HostHeap::mirror()`) only preserved an existing SRV when `same_placed_texture` matched the exact resource/VA, wiping character head slots to `NULL` for 1–2 frames on LOD allocation upgrades (1-frame red/black face flashes).
  4. `crates/victory-gpu/src/shadow.rs` (`let_go_idle()`) only consulted `ram_idle_ms` (`10,000 ms`) while ignoring VRAM pressure, `host.rs` (`sweep()`) ran once per second, `resource.rs` (`let_go_idle()`) required `4` idle frames even at low FPS, and `targets_room_kept()` reserved `3,072 MiB` on top of `room_percent = 96%` — locking away `~1.2 GiB` of free VRAM and blocking up to `949` placed diner textures as `held for room` (`NULL` / black walls and silhouettes).
- **Architectural Fix:**
  - `crates/victory-hle/src/modules/dstorage.rs`: Opened archive handles with `FILE_FLAG_OVERLAPPED | FILE_FLAG_RANDOM_ACCESS` and added `read_overlapped()` using per-thread RAII manual-reset Windows `Event` + `ReadFile` / `GetOverlappedResult` for true concurrent I/O across all 12 workers; raised staging floor to `128 MiB`; added `bcpack_limit = (workers / 2).max(2)` and non-blocking lane selection so fast plain geometry/interior reads never wait behind BCPack bursts.
  - `crates/victory-gpu/src/heap_worker.rs`: Switched `READY` to `VecDeque<Ready>` and paced `take_ready()` to `MAX_LISTS_PER_SUBMIT = 3`, spreading background texture uploads smoothly across the frame's 9–10 submissions.
  - `crates/victory-gpu/src/descriptor/host.rs`: Added `same_placed_texture_kind(a, b)` (matching placed non-buffer textures with identical dimension, array/depth, and DXGI format) in `HostHeap::mirror()` so LOD upgrades keep showing the live valid previous SRV until `heap_worker::publish()` completes.
  - `crates/victory-gpu/src/host.rs`, `shadow.rs`, `resource.rs`: Made `shadow::let_go_idle()` respect `ram_idle_ms().min(vram_idle_ms())` with `idle_frames = 2` under high VRAM pressure (`<= 1,000 ms`), applied `idle_frames = 2` in `resource::let_go_idle()` under pressure, accelerated `host::sweep()` to `250 ms` when `!resource::room_lately()`, and tuned default `VICTORY_CARD_ROOM_FOR_TARGETS_MB` from `3,072 MiB` to `2,400 MiB` (still covering the full first-world-frame render-target jump while stopping double-counted VRAM starvation during cutscene transitions).
- **Validation (`cutscene_env_verify_5`/`6` diagnostics + `perf_env_final` `perf` `x86-64-v3` on i5-11600KF / 32 GB RAM / RTX 5060 Ti 16 GB, full Series X render, `-Preset current`, 60 s cutscene window):**
  - Cutscene throughput nearly doubled: `world_frames` `51 -> 100` (`+96%`), `avg_world_fps` `0.830 -> 1.643` (`+98%`), `p50_ms` `911.8 ms -> 412.8 ms` (`-55%`), `card_wait_ms` `410.9 ms -> 223.0 ms` (`-46%`), `draws` `2,769 -> 3,767`, `dropped_draws = 0`, `refused_tables = 0`, `pipelines_made = 0.0`, `min_free_mb = 634 MiB`.
  - DirectStorage latency: `0` requests `> 1 s` and `0` requests `> 250 ms` (down from `1,998 ms` on `0.0 MB` plain reads).
  - VRAM room pressure: `0` non-zero `held for room` census lines across two consecutive 60 s cutscene runs (`cutscene_env_verify_5` and `cutscene_env_verify_6`, down from `949 held for room`).
  - Visual verification: phone loads immediately with cracked glass and keypad, diner bar/walls/roof/counter/ceiling fans/street/high-poly cars stream cleanly, and character faces render with zero black/red LOD flashes.
  - Full verification checklist: `cargo xtask policy` (216 files OK), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `emit::wave64_tests` (`14/14` PASS), `descriptor::host` (`36/36` PASS), `modules::dstorage` (`16/16` PASS), `perf` (`x86-64-v3`) build + `victory.exe selftest` (`5/5` PASS).

### Iteration #15 — Eliminate Cutscene Black Wall & Shadow Silhouette Artifacts (RTGI/BVH Fault Resolution & Arena Eviction)
- **Root Cause:**
  1. In `crates/victory-gpu/src/memory.rs` (`title memory by address`), `take_faults()` drained the `MEMORY_FAULTS` (4,096-entry) shader fault buffer only once per frame, capped materialization at `FAULTS_PER_FRAME = 128` (`8 MiB/frame`), and discarded the remaining faulted BVH/RTGI pages. During diner cutscene camera cuts (`2,000–4,800` faulted pages), ray-traced global illumination (RTGI) shaders took ~20 frames to map the new interior's geometry/material/BVH pages, causing shadowed interior walls, ceilings, and cast character shadows (such as the waitress silhouette on the diner back wall and the corner diner wall) to receive zero indirect light (pitch black).
  2. `Memory::alloc_arena()` returned `false` immediately once `self.pages.len() + self.free.len() >= MOST_PAGES` (`2 GiB`) without attempting `evict_fault_page()`, and `FAULT_YOUNG = 128` frames prevented recycling old scene fault pages during 60 s cutscenes.
- **Architectural Fix:**
  - `crates/victory-gpu/src/memory.rs`: Raised `FAULTS_PER_FRAME` from `128` to `2048` (`128 MiB/frame`), raised `FAULT_MB` from `512` to `768`, lowered `FAULT_YOUNG` from `128` to `32` frames, added aligned 128 KiB (2-page) prefetch around each faulted page (with bounds check `< MEMORY_PAGES - 1`), drained faults once per command list (`list.first_use(FAULT_DRAIN)`) instead of once per frame, and updated `alloc_arena()` to reclaim up to `256` aged fault pages via `evict_fault_page()` when at `MOST_PAGES`.
- **Validation (`black_audit_3` & `black_audit_4` consecutive 60 s dense captures + `perf_black_final` `perf` `x86-64-v3` on i5-11600KF / 32 GB RAM / RTX 5060 Ti 16 GB, full Series X render, `-Preset current`):**
  - Visual (`black_audit_3` frames `1298`, `1302`, `1306`, `1310`, `1326`; `black_audit_4` frames `1293`, `1297`, `1301`, `1305`, `1321`, `1333`; `perf_black_final` `shot_0_start.png`..`shot_2_post.png`): all pitch-black diner walls, black ceiling, giant black waitress silhouette, and black arch artifacts are 100% eliminated across two consecutive runs — every interior wall, ceiling, counter, car, character face, and prison yard renders with full warm indirect lighting.
  - Telemetry: `dropped_draws = 0`, `refused_tables = 0`, `pipelines_made = 0.0`, `arena_mb` stabilized at `1,891–1,901 MiB` with active fault recycling (`evicts = 2,074–2,707`), `min_free_mb = 552–600 MiB`.
  - Full verification checklist: `cargo xtask policy` (216 files OK), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `emit::wave64_tests` (`14/14` PASS), `victory-gpu` `memory` tests (`20/20` PASS), `perf` (`x86-64-v3`) build + `victory.exe selftest` (`5/5` PASS).



### Iteration #16 — Eliminate Cutscene Low-Poly Mannequins & Missing Interior Roof/Walls (Monotonic Frame Clock & Texture/Copy Pipeline Optimization)
- **Root Cause:**
  1. During initial world entry in the opening cutscene (`0.6–1.0 FPS`), the engine's cutscene timeline advanced by real wall-clock `QueryPerformanceCounter` / `GetTickCount64` time while the engine's asset streamer (`CStreaming`) is strictly frame-budgeted. A 4-second title card + phone intro executed only 3–4 frames instead of ~120 frames, causing camera cuts to arrive before high-LOD character models (waitress, diner NPCs, protagonist outfit) and interior geometry (diner roof, ceiling, interior walls, prison cell walls) finished streaming.
  2. In `crates/victory-gpu/src/texture.rs`, `SPARE_MOST` capped the staging buffer pool at `256 MiB` (`8 MiB` per entry), causing large 4K/high-res texture staging buffers to be recreated and page-faulted on every frame (`~191k` page faults/frame).
  3. In `crates/victory-gpu/src/plaincopy.rs`, `LEAST = 256` routed ~23,000 small `32..256`-byte title copies per frame through kernel `ReadProcessMemory` syscalls instead of user-space `victory_copy_guarded`.
  4. In `crates/victory-gpu/src/host.rs` (`HostList::run_deferred()`), texture-only `heap_worker` lists serialized `batch.check_textures()` before every `Step::Host` (`UpdateTileMappings`) callback instead of batching all `Step::Texture` refreshes in parallel first.
  5. In `crates/victory-gpu/src/memory.rs`, `FAULT_YOUNG = 32` and `92%` arena eviction threshold still recycled active BVH fault pages under heavy cutscene streaming.
- **Architectural Fix:**
  - `crates/victory-hle/src/modules/kernel.rs` & `crates/victory-hle/Cargo.toml` & `crates/victory-gpu/src/frame.rs`: Added monotonic `frame_clock` hooking `QueryPerformanceCounter`, `GetTickCount64`, and `GetTickCount` (`VICTORY_FRAME_CLOCK=0` disables) keyed to `victory_gpu::frame::current()`. At `frame == 0` or `>= 30 FPS` (`<= 33.3 ms/frame`), virtual time advances 1:1 with wall-clock time; beyond `33.3 ms` within a single frame, virtual time advances at `1/25` speed with a remainder accumulator (strictly monotonic, deadlock-free, and keeping `framelog`/`bench.ps1` real wall-clock FPS untouched).
  - `crates/victory-gpu/src/texture.rs`: Raised `SPARE_MOST` staging pool cap from `(256 MiB, 8 MiB)` to `(512 MiB, 16 MiB)` to eliminate per-frame WDDM staging reallocations.
  - `crates/victory-gpu/src/plaincopy.rs`: Lowered `LEAST` from `256` to `32` bytes so `32..256`-byte copies use user-space `victory_copy_guarded` while `1..16`-byte probes remain on kernel `ReadProcessMemory`.
  - `crates/victory-gpu/src/host.rs`: Added `texture_host_only` fast path in `HostList::run_deferred()` to batch all `Step::Texture` refreshes in parallel before executing `Step::Host` callbacks (`-80%` list-step CPU time on texture batches).
  - `crates/victory-gpu/src/draw.rs`, `heap_worker.rs`, `memory.rs`: Tuned `ahead_fresh` budget to `(per_frame * 3, span * 2)`, gated 2nd `heap_worker` pass on `READY.len() < 6`, and raised `FAULT_YOUNG` to `64` and `alloc_arena()` eviction threshold to `95%` (stopping active-BVH thrashing).
- **Validation (`stream_fix_4` diagnostics + `perf_stream_final` `perf` `x86-64-v3` on i5-11600KF / 32 GB RAM / RTX 5060 Ti 16 GB, full Series X render, `-Preset current`, 90 s cutscene window):**
  - Performance (`stream_fix_4` without PNG overhead): `avg_world_fps = 1.647` (`+69%` vs `0.974` pre-fix), `p50_ms = 385.2 ms` (down from `724 ms`), `page_faults = 61,638` (`-68%` from `191,673`), `dropped_draws = 0`, `refused_tables = 0`, `pipelines_made = 0.0`, `min_free_mb = 509 MiB`.
  - Visual (`stream_fix_4` dense capture every 4th world frame from `frame-1306` through `frame-1420`, plus `perf_stream_final` `shot_1_end.png` / `frame-1610.png`): from the **very first** diner frame (`frame-1318.png`), 100% of the diner roof, ceiling, interior walls, counter, ceiling fans, waitress, protagonist (grey hoodie), yellow-shirt NPC, hat-guy, street signs, vehicles, and prison cell walls/bunk bed render at full high-poly detail with zero low-poly mannequins and zero missing interior geometry.
  - Full verification checklist: `cargo xtask policy` (216 files OK), `cargo clippy --workspace --all-targets -- -D warnings` (0 warnings), `emit::wave64_tests` (`14/14` PASS), `victory-gpu` `memory` (`20/20` PASS), `victory-hle` `modules::kernel` (`4/4` PASS), `perf` (`x86-64-v3`) build + `victory.exe selftest` (`5/5` PASS).
