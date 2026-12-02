# NVIDIA RTX Wave32 and Hardware Guide

Xbox Series X|S titles target AMD RDNA2 GPUs, which support native 64-lane wavefronts (Wave64) and large shader-visible descriptor heaps. NVIDIA GeForce RTX GPUs (Turing, Ampere, Ada Lovelace, and Blackwell) execute 32-lane warps (Wave32), tile 2D compute threadgroups differently in hardware, and cap D3D12 shader-visible CBV/SRV/UAV descriptor heaps at 1,000,000 entries.

NVIctory addresses each of these architectural mismatches directly in the shader compiler and D3D12 runtime rather than disabling rendering passes or approximating lighting.

> [!NOTE]
> All NVIDIA shader fixes in NVIctory are backed by automated D3D12 hardware unit tests in `crates/victory-shader/src/emit/wave64_tests.rs` and verified on live RTX hardware via `victory selftest`.

## Supported NVIDIA Architectures

| Architecture | Series | Wave Size | Shader Model | Support Status |
|---|---|---|---|---|
| Blackwell | GeForce RTX 50 Series | Wave32 | SM 6.8 | Primary test hardware (RTX 5060 Ti 16 GB) |
| Ada Lovelace | GeForce RTX 40 Series | Wave32 | SM 6.7+ | Supported |
| Ampere | GeForce RTX 30 Series | Wave32 | SM 6.6+ | Supported |
| Turing | GeForce RTX 20 Series | Wave32 | SM 6.6+ | Supported |

Requirements: Windows 11 x64 (or Windows 10 x64 with D3D12 Agility SDK for SM 6.6+), a current GeForce Game Ready driver, and at least 12–16 GB VRAM recommended for native 4K Series X rendering (8 GB VRAM requires reduced texture budgets or 1080p output).

## Core Wave32 Shader Lowering Fixes

### 1. Eliminating Horizontal Black Shadow Bars (`VICTORY_THREAD_TICKET`)

**Root cause:** Console Wave64 compute shaders with 2D threadgroups (such as 32x2 = 64 threads) assume that each 32-lane sub-wave covers a contiguous linear range of flat thread IDs (`0..31` and `32..63`). On NVIDIA RTX GPUs, the hardware schedules 2D compute threadgroups in 16x2 tiles. As a result, a naive lowering that rounds `WaveReadLaneFirst(flat_id)` down to a multiple of 32 produces the same base (`0`) for both Wave32 warps in a 32x2 group. Half of the tile overwrites the first half while the remaining 32 lanes never execute their target coordinates, producing distinct horizontal black bands across shadows and volumetric tiles at 1440p and 4K.

**NVIctory fix:** In `crates/victory-shader/src/emit/lower.rs`, multi-wave 2D compute groups allocate their console thread IDs dynamically through a group-shared LDS ticket counter (`VICTORY_THREAD_TICKET`) combined with `wavePrefixOp` lane rank. Every host lane receives a unique console thread ID across `[0, group_threads)` regardless of hardware warp tiling order.

**Verification:** `the_console_threads_of_a_two_dimensional_group_are_each_given_once` in `wave64_tests.rs` and `victory selftest` dispatch a live 32x2 compute shader on the installed RTX GPU:
- Legacy rounding: writes `32/64` unique dwords (reproduces the shadow-bar bug).
- NVIctory `VICTORY_THREAD_TICKET`: writes `64/64` unique dwords (`0` missing threads, `0` horizontal shadow bars in live 4K rendering).

### 2. Zero Refused Compute PSOs (`lds_meetings`, `split_lds`, `widen_acyclic`)

When lowering a 64-lane compute shader to run on 32-lane hardware, cross-lane data exchanges and shared-memory barriers must remain valid under DXIL rules and NVIDIA's PTX/SASS compiler:

| Mechanism | Location | What It Solves |
|---|---|---|
| `lds_meetings` | `emit/lower.rs` | Inserts entry/exit LDS synchronization barriers where Wave64 cross-half exchanges occur, preventing invisible character geometry and torn shared-memory reads |
| `split_lds` elision | `emit/lower.rs` | Removes redundant group barriers inside straight-line IR basic blocks where no inter-wave LDS hazard exists, recovering compute throughput |
| `widen_acyclic` & group branch reduction | `emit/lower.rs` | Safely lowers acyclic single-wave and multi-wave widened compute shaders with group-wide branch reduction, bringing refused compute PSOs down to `0` |
| Unconditional UAV fence on `s_barrier` | `emit/lower.rs` | Preserves UAV memory visibility across `s_barrier` instructions so downstream passes observe completed shader writes |

### 3. Pixel Helper Lanes, First-Lane Uniformity, and Cubemap LOD

- **Helper-lane `quad_pick` preservation (`helper_lane_tests.rs`):** Ensures pixel shader derivative and quad-shuffle operations retain helper lanes instead of discarding inactive pixels prematurely.
- **Divergent `v_readfirstlane_b32` (`divergent_firstlane`):** Handles non-uniform scalar reads cleanly on Wave32 without driver compilation refusals.
- **Explicit-gradient cubemap LOD (`cube_lod_tests.rs`):** Corrects derivative dword packing for cubemap `image_sample_d_cl` operations so reflections and environment maps sample accurate mip levels.

## Descriptor Heap and VRAM Management on NVIDIA

### 1,000,000 View Heap Cap

NVIDIA D3D12 drivers report a maximum shader-visible CBV/SRV/UAV descriptor heap size of `1,000,000` descriptors (Tier 3), whereas console titles routinely request larger ranges. NVIctory enforces `view_heap_limit` in `crates/victory-gpu/src/descriptor/host.rs`:

- Out-of-bounds descriptor indices are clamped to a safe null slot rather than causing GPU page faults or device removal (TDR).
- Dynamic descriptor slots are recycled immediately upon flight completion so heavy 4,500–5,000 draw scenes sustain `refused_tables == 0`.
- Buffer views that fall off their underlying host copy's element alignment are automatically backed by owned views (`VICTORY_VIEW_OWN_COPY=1`) instead of reading zeros.

### Resizable BAR and VRAM Budget

- NVIctory leverages Resizable BAR when available (`VICTORY_WINDOW_UPLOAD=1`) for staging and read-only uploads.
- Tiled textures use levels-on-demand (`VICTORY_LEVELS_ON_DEMAND=1`), avoiding gigabytes of unused mip allocations while keeping active streaming textures resident.
- On 16 GB cards (such as RTX 5060 Ti), typical active 4K gameplay uses approximately 9–12 GB VRAM with comfortable headroom. On 8 GB cards, use `scripts/doctor.ps1` or `-AutoTune` to automatically scale `VICTORY_CARD_BUFFERS_MB` and `VICTORY_CARD_WINDOWS_MB`.

## Running the Hardware Self-Test

Before playing or filing a bug report on any NVIDIA GPU, verify your hardware and driver stack in 3 seconds:

```powershell
.\target\release\victory.exe selftest
```

A healthy RTX system reports:
- CPU AVX2 support enabled
- D3D12 Shader Model 6.6+ and Tier 3 resource binding
- `WaveLaneCount == 32`
- Live 32x2 2D compute warp oracle: `PASS (64/64 unique console lanes written)`
