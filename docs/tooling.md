# Diagnostic and Developer Tooling

NVIctory includes a suite of built-in hardware checks, real-time telemetry indicators, prewarming scripts, and shader-auditing utilities for NVIDIA RTX systems.

## Live Window-Title Bottleneck Indicator

During execution, NVIctory appends a real-time bottleneck classification tag to the window caption (`crates/victory-gpu/src/host.rs`):

| Tag | Meaning | Typical Action |
|---|---|---|
| `[PSO-WARM]` | Pipelines are still compiling in the background (`being made > 0`) | Wait for compilation to finish or run `scripts/prewarm.ps1` |
| `[GPU]` | Frame time is limited by the graphics card | Lower output resolution (`-Output 1920x1080`) |
| `[CPU-PREP]` | Command-list preparation and buffer refreshes dominate the frame | Expected on mid-range CPUs at full native 4K Series X render |
| `[CPU-COPY]` | Host-to-GPU memory copies dominate | Verify `VICTORY_COPY_PLAIN=1` and `VICTORY_QUEUE2=3` |
| `[CPU-BACK]` | GPU-to-CPU readback and relay landing dominate | Verify `VICTORY_BACK_OWN_VIEW=1` and `VICTORY_QUEUE2=3` |
| `[CPU-TEX]` | Texture refresh and detiling dominate | Verify `VICTORY_TEXTURE_NO_WAIT=1` and `VICTORY_HEAP_WORKER=1` |
| `[OK]` | Frame pacing is balanced within target thresholds | No bottleneck alert |

## Hardware RTX Self-Test (`victory selftest`)

Runs a 3-second standalone verification of the host CPU, Direct3D 12 runtime, and NVIDIA GPU (`apps/victory/src/selftest.rs`):

```powershell
.\target\release\victory.exe selftest
```

Checks performed:
- Host CPU AVX2 availability
- Active Direct3D 12 hardware adapter and dedicated VRAM size
- Shader Model 6.6+ and Resource Binding Tier 3 support
- Native `WaveLaneCount == 32` verification
- Live 32x2 2D compute shader dispatch on the installed GPU verifying `VICTORY_THREAD_TICKET` (`64/64` unique console threads written vs `32/64` legacy rounding)

## Hardware Diagnostics and Auto-Tuner (`scripts/doctor.ps1`)

Inspects CPU core count, AVX2 support, system RAM, GPU model, VRAM capacity, driver version, and Resizable BAR status, then computes balanced `VICTORY_*` pool and thread settings:

```powershell
powershell -ExecutionPolicy Bypass -File .\scripts\doctor.ps1
```

Pass `-AutoTune` to `scripts/run.ps1` to apply these settings automatically at launch.

## Active-Shader Prewarmer (`victory preload` / `scripts/prewarm.ps1`)

Translates and compiles active shaders and deterministic static-sampler `host-pipelines.bin` entries into `cache_dir` before launching the title, eliminating cold shader-compilation stalls during the opening scenes (the Win32 launcher runs `warm --library-only` automatically and allows skipping after 5 seconds):

```powershell
.\target\release\victory.exe preload
# or:
powershell -ExecutionPolicy Bypass -File .\scripts\prewarm.ps1
```

## Automated A/B Comparator with HTML Image Slider (`scripts/ab_compare.ps1`)

Runs two configurations back-to-back on the same save and warm cache, computes metric deltas (`avg_world_fps`, `p50_ms`, `p95_ms`, `prepare_ms`, `copy_ms`, `copy_back_ms`, `draws`), and generates a standalone HTML report with an interactive before/after screenshot slider:

```powershell
powershell -ExecutionPolicy Bypass -Command "& '.\scripts\ab_compare.ps1' -LabelA 4k -EnvA @{} -LabelB 1080p -EnvB @{VICTORY_OUTPUT='1920x1080'}"
```

## Wave32 Compute Shader Risk Auditor (`scripts/shader_audit.py`)

Multi-threaded Python auditor that scans compute shaders referenced in event logs and flags Wave64-to-Wave32 risk patterns (multi-wave 2D threadgroups, LDS barriers inside branches, and divergent `v_readfirstlane_b32` usage):

```powershell
python .\scripts\shader_audit.py --events <events.txt> --shaders <shaders.rpf>
```

## Visual Verification and Gate Runner (`scripts/verify_render.py`, `scripts/gate_all.ps1`)

- `scripts/verify_render.py` checks captured frames for NaN/magenta corruption, black-frame ratio, and structural similarity (SSIM) against reference captures.
- `scripts/gate_all.ps1` executes the full policy, clippy, unit test, and verification sequence.
