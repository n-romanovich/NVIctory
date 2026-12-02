# Configuration and Runtime Reference

NVIctory supports three ways to configure and launch a title: the classic Windows GUI launcher (`victory.exe` on Explorer double-click or `victory.exe launcher`), the PowerShell wrapper (`scripts/run.ps1`), and direct CLI invocation (`victory.exe play`).

## Path Configuration (`victory.toml`)

Copy `victory.example.toml` to `victory.toml` (git-ignored) and set all paths outside the repository directory.

```toml
[paths]
game_dir = 'D:\victory-data\game'
cache_dir = 'D:\victory-data\cache'
data_dir = 'D:\victory-data\data'
test_titles = []
```

| Field | Environment Override | Purpose |
|---|---|---|
| `game_dir` | `VICTORY_GAME_DIR` | Directory containing your legally obtained title executable and packages |
| `cache_dir` | `VICTORY_CACHE_DIR` | Translated DXIL shaders and compiled D3D12 PSO cache (place on an SSD) |
| `data_dir` | `VICTORY_DATA_DIR` | Persistent title saves, profile settings, and crash logs |
| `test_titles` | `VICTORY_TEST_TITLES` | Optional semicolon-separated paths to additional test binaries |

> [!IMPORTANT]
> Environment variables always take precedence over `victory.toml`. You can also point to an alternate configuration file with `VICTORY_CONFIG`.

## CLI Subcommands

| Command | Description |
|---|---|
| `victory.exe` (Explorer double-click) | Opens the classic native Win32 NVIctory Launcher |
| `victory.exe launcher` | Explicitly opens the native Win32 NVIctory Launcher |
| `victory.exe play` | Launches the title with `victory.toml` discovery |
| `victory.exe preload` | Precompiles shader translations and pipelines into cache ahead of time |
| `victory.exe selftest` | Runs the 3-second hardware RTX self-test (CPU/AVX2, D3D12 SM 6.6+, Tier 3, Wave32, live 32x2 warp oracle) |
| `victory.exe run <exe> --execute` | Maps, binds, and executes the title directly (`--console series-x` or `series-s`) |
| `victory.exe translate` | Translates and validates shader containers offline (`--validate --pipelines --jobs <N>`) |
| `victory.exe inspect <exe>` | Summarizes PE32+ headers, sections, imports, TLS, and build ID |
| `victory.exe census` | Audits title imports against NVIctory HLE coverage |
| `victory.exe config` | Prints and validates the resolved configuration paths |

## Built-In Classic Windows Launcher

Double-clicking `target/release/victory.exe` (or running `.\target\release\victory.exe launcher`) opens a standard Windows dialog using native system controls and fonts (`apps/victory/src/launcher.rs`). From the launcher you can:

- Browse for the title executable (auto-discovered from `victory.toml` `game_dir`)
- Select console profile (`Xbox Series X` or `Xbox Series S`) and Series X resolution (`1440p (Default)`, `4K Native (No DLSS)`, or `4K + DLSS Quality`)
- Run two-phase **Shader & Pipeline Precompilation** on launch (skippable after 5 seconds)
- Launch via `nvictory.exe` copy to bypass NVIDIA's `victory.exe` driver profile stall
- Run **RTX Self-Test** directly from the dialog
- Click **Export Bug Report** to generate a sanitized diagnostic archive stripped of local paths and usernames
- Save launcher settings (`%LOCALAPPDATA%\victory\launcher.ini`) or launch immediately

## Key Runtime Environment Variables

Use `victory.exe play --help` or the Win32 launcher to switch presets without editing environment variables directly:

### Display and Telemetry

| Variable | Default / Recommended | Effect |
|---|---|---|
| `VICTORY_NATIVE_1440P` / `VICTORY_RENDER_1080P` | Set via `play --res 1440\|4k\|1080to1440` | Controls Series X output/render resolution |
| `VICTORY_FPS_COUNTER` | `1` (`All`: FPS, CPU, GPU, RAM) | Displays the top-left green HUD (`fps` for rate-only, `0` disables) |
| `VICTORY_FRAME_LOG` | `1` in `bench.ps1` | Prints periodic per-frame timing breakdowns and draw counts to the console/log |
| `VICTORY_CARD_METER` | `1` in `bench.ps1` | Enables GPU queue and copy-back breakdown telemetry |
| `VICTORY_LOG` | `info` | Tracing filter level (`error`, `warn`, `info`, `debug`) |

### Memory, Copy Queues, and Upscaling

| Variable | Default / Controlled Via | Effect |
|---|---|---|
| `VICTORY_DLSS` / `VICTORY_DLSS_MODE` | `play --dlss <mode>` | NVIDIA DLSS Super Resolution (`off`, `dlaa`, `quality`, `balanced`, `performance`, `ultraperformance`) |
| `VICTORY_FRAMEGEN` / `VICTORY_FSR_FRAMEGEN` | `play --framegen <2..6> --fg-type <auto\|dlss\|fsr>` | Enables DLSS or AMD FSR 3 Frame Generation |
| `VICTORY_TEARING` | `1` (`0` in `highfps` FSR3 FG) | Controls DXGI `ALLOW_TEARING` on SwapChain Present |
| `VICTORY_WAVE_FOLDED` | `0` | Keeps folded shader lowering off by default to prevent background/DOF tile corruption |
| `VICTORY_TEXSPK_PASS_MS` / `VICTORY_TEXTURE_CATCHUP` | `4` / `0` | Bounds per-frame texture upload passes to avoid multi-second stalls |
| `VICTORY_WIDE_THREADS` / `VICTORY_WIDE_SPIN` | `4` / `0` | Write-watch compare worker thread count and spin count |
| `VICTORY_LAZY_COMPARE_MB` / `VICTORY_LAZY_NARROW` | `16` / `1` | Lazy compare threshold and narrowed compare ranges |

### Shader and Diagnostics Switches (Development / `diag` Profile)

| Variable | Purpose |
|---|---|
| `VICTORY_THREAD_TICKET` | Enabled by default; set `0` only to reproduce legacy 2D Wave32 shadow-bar behavior for testing |
| `VICTORY_D3D12_DEBUG` | Enables the D3D12 Debug Layer (`1`, requires `diag` build) |
| `VICTORY_D3D12_DRED` | Enables Device Removed Extended Data breadcrumbs for TDR analysis |
| `VICTORY_D3D12_WARP` | Forces software WARP rendering for deterministic debugging without GPU TDR |
| `VICTORY_BENCH_SECS` / `VICTORY_BENCH_WAIT_WORLD_SECS` | Controls automated world-gameplay benchmark windows and `BENCH_SUMMARY` JSON output |
