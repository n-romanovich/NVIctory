# Troubleshooting Guide

This guide covers common setup, driver, memory, and runtime issues on Windows with NVIDIA GeForce RTX GPUs.

## Quick First Step: Run the Hardware Self-Test

Before debugging runtime issues, run the built-in 3-second hardware check:

```powershell
.\target\release\victory.exe selftest
```

Verify that AVX2, Direct3D 12 Shader Model 6.6+, Tier 3 resource binding, Wave32, and the live 32x2 warp oracle (`64/64`) all report `PASS`.

## Common Issues and Fixes

### Black Screen or Immediate Exit on Windows 10 (Shader Model 6.5)

**Symptom:** The window opens briefly to a black screen and exits within seconds on Windows 10.

**Cause:** Translated console shaders require Direct3D 12 Shader Model 6.6+. Stock Windows 10 ships with D3D12 runtime support capped at Shader Model 6.5.

**Fix:** Run on Windows 11, or place a signed Microsoft D3D12 Agility SDK `D3D12Core.dll` (1.614 or newer) in a `D3D12` folder alongside `victory.exe`.

---

### Low FPS (1–3 FPS) on First Launch or After Driver Update

**Symptom:** Frame rate sits at 1–3 FPS and the window title displays `[PSO-WARM]`.

**Cause:** The NVIDIA driver is compiling translated DXIL shaders into native GPU pipelines (PSOs) for the first time.

**Fix:**
1. Run `.\target\release\victory.exe preload` (or let the Win32 launcher precompile before starting) so `host-pipelines.bin` is populated offline;
2. Otherwise wait briefly while `WORLD_ACTIVE` throttles background pipeline compilation until `[PSO-WARM]` clears (`pipelines_made == 0`).

---

### Error 1455 / Out of Commit Memory During Loading

**Symptom:** The title exits during world loading and `crashes.log` reports Windows error `1455` (`ERROR_COMMITMENT_LIMIT`).

**Cause:** The title reserves large virtual memory address ranges alongside host shadow copies (typically 20–24 GB committed).

**Fix:**
- Close memory-heavy browsers or background applications before launching.
- Configure a Windows paging file (pagefile) of at least 16–24 GB on an SSD.

---

### Sporadic Crash at Frame 0 During Title Initialization

**Symptom:** Process exits within the first 5–30 seconds with exception `0xC0000005` (`-1073741819`) before reaching the main menu.

**Cause:** Known title startup initialization timing race.

**Fix:** Relaunch the title. Once past the initial boot sequence, sessions run stably without crashes.

---

### Black Textures or VRAM Pressure on 8 GB GPUs

**Symptom:** Character skin or terrain textures stay black or frame times spike during streaming on 8 GB VRAM cards.

**Cause:** Default 16 GB buffer pools (`VICTORY_CARD_BUFFERS_MB=1280`, `VICTORY_CARD_WINDOWS_MB=2048`) leave insufficient headroom for streaming textures on 8 GB cards.

**Fix:**
- Always launch with `-AutoTune` (`.\scripts\run.ps1 -AutoTune`), which automatically scales buffer and window budgets for your GPU's VRAM.
- Use `-Output 1920x1080` to reduce render-target memory footprint.

---

### Horizontal Black Bars on Shadows (Verification)

**Symptom:** Horizontal black stripes appear across shadow or volumetric regions at 1440p/4K.

**Cause:** `VICTORY_THREAD_TICKET` was manually disabled (`VICTORY_THREAD_TICKET=0`).

**Fix:** Ensure `VICTORY_THREAD_TICKET` is unset (enabled by default) and confirm `.\target\release\victory.exe selftest` reports `64/64` on the 32x2 warp oracle.

## Exporting a Sanitized Bug Report

If you encounter a reproducible issue, use the built-in bug report exporter in the NVIctory Launcher:

1. Launch `.\target\release\victory.exe` (with no arguments) to open the classic Windows launcher.
2. Click **Export Bug Report**.
3. The exporter collects system hardware specs, `selftest` results, active `VICTORY_*` flags, and recent log tails while stripping local drive letters and usernames.

> [!WARNING]
> Never attach game binaries, raw shader files, or unredacted memory dumps to public GitHub issues.
