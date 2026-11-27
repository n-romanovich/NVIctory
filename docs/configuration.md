# Configuration and Runtime Reference

NVIctory supports three ways to configure and launch a title: the primary PowerShell launcher (`scripts/run.ps1`), direct CLI invocation (`victory.exe run`), and the built-in classic Windows GUI launcher (`victory.exe` with no arguments).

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
| `victory.exe` (no arguments) | Opens the classic native Win32 NVIctory Launcher |
| `victory.exe launcher` | Explicitly opens the native Win32 NVIctory Launcher |
| `victory.exe selftest` | Runs the 3-second hardware RTX self-test (CPU/AVX2, D3D12 SM 6.6+, Tier 3, Wave32, live 32x2 warp oracle) |
| `victory.exe run <exe> --execute` | Maps, binds, and executes the title directly (`--console series-x` or `series-s`) |
| `victory.exe translate` | Translates and validates shader containers offline (`--validate --pipelines --jobs <N>`) |
| `victory.exe inspect <exe>` | Summarizes PE32+ headers, sections, imports, TLS, and build ID |
| `victory.exe census` | Audits title imports against NVIctory HLE coverage |
| `victory.exe config` | Prints and validates the resolved configuration paths |

## Built-In Classic Windows Launcher

Double-clicking `target/perf/victory.exe` (or running it without arguments) opens a standard Windows dialog using native system controls and fonts (`apps/victory/src/launcher.rs`). From the launcher you can:

- Browse for the title executable and configure `cache_dir` / `data_dir`
- Select console profile (`series-x` 4K native or `series-s` 720p) and output resolution (`Native`, `1920x1080`, `2560x1440`)
- Toggle key NVIDIA RTX and telemetry switches (`VICTORY_FPS_COUNTER`, `VICTORY_FRAME_LOG`, `VICTORY_ASYNC_SUBMIT`, `VICTORY_PORT_DESCRIPTORS`)
- Run **RTX Self-Test** directly from the dialog
- Click **Export Bug Report** to generate a sanitized diagnostic archive stripped of local paths and usernames
- Save settings back to `victory.toml` or launch immediately

## Key Runtime Environment Variables

`scripts/run.ps1 -AutoTune` configures the recommended production defaults automatically. Individual switches can be overridden for debugging or hardware tuning:

### Display and Telemetry

| Variable | Default / Recommended | Effect |
|---|---|---|
| `VICTORY_OUTPUT` | Unset (native 3840x2160) | Patches display output resolution (for example, `1920x1080`) |
| `VICTORY_FPS_COUNTER` | `1` in `run.ps1` | Displays the live FPS and frame-time overlay (`0` disables) |
| `VICTORY_FRAME_LOG` | `1` in `bench.ps1` | Prints periodic per-frame timing breakdowns and draw counts to the console/log |
| `VICTORY_CARD_METER` | `1` in `bench.ps1` | Enables GPU queue and copy-back breakdown telemetry |
| `VICTORY_LOG` | `info` | Tracing filter level (`error`, `warn`, `info`, `debug`) |

### Memory, Copy Queues, and Descriptor Sync

| Variable | Recommended | Effect |
|---|---|---|
| `VICTORY_ASYNC_SUBMIT` | `1` | Moves command-list preparation and D3D12 submission onto a dedicated worker thread |
| `VICTORY_QUEUE2` | `3` | Uses dedicated D3D12 copy queues for both uploads and shader write readbacks |
| `VICTORY_PORT_DESCRIPTORS` | `1` | Enables Renderer Port 2 patched descriptor store hooks (with `CHECK=8`, `EVERY=16`) |
| `VICTORY_SYNC_BESIDE` | `1` | Mirrors title descriptor heap pages concurrently with frame preparation |
| `VICTORY_LIGHT_REFRESH` | `1` | Uses block guard bits for fast buffer refresh checks before falling back to write-watch |
| `VICTORY_COPY_PLAIN` | `1` | Executes in-place AVX2 title memory copies instead of kernel syscalls |
| `VICTORY_LEVELS_ON_DEMAND` | `1` | Allocates tiled texture mip levels on demand to conserve VRAM |
| `VICTORY_WINDOW_UPLOAD` | `1` | Uses Resizable BAR / CPU-visible VRAM windows for uploads when supported |
| `VICTORY_CARD_BUFFERS_MB` | `1280` (16 GB VRAM) | Cap for card-resident host buffer copies (auto-tuned down on 8 GB GPUs) |
| `VICTORY_CARD_WINDOWS_MB` | `2048` (16 GB VRAM) | Cap for GPU upload window reservations |
| `VICTORY_REAPER` | `1` | Offloads COM / D3D12 object destruction to a background reaper thread |

### Shader and Diagnostics Switches (Development / `diag` Profile)

| Variable | Purpose |
|---|---|
| `VICTORY_THREAD_TICKET` | Enabled by default; set `0` only to reproduce legacy 2D Wave32 shadow-bar behavior for testing |
| `VICTORY_D3D12_DEBUG` | Enables the D3D12 Debug Layer (`1`, requires `diag` build) |
| `VICTORY_D3D12_DRED` | Enables Device Removed Extended Data breadcrumbs for TDR analysis |
| `VICTORY_D3D12_WARP` | Forces software WARP rendering for deterministic debugging without GPU TDR |
| `VICTORY_BENCH_SECS` / `VICTORY_BENCH_WAIT_WORLD_SECS` | Controls automated world-gameplay benchmark windows and `BENCH_SUMMARY` JSON output |
