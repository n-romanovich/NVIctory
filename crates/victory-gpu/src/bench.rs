//! Automated benchmark harness (`VICTORY_BENCH_*`) for sustained 3D gameplay
//! metrics and `perf`-compatible PNG screenshot readback without requiring the
//! `diagnostics` feature.

use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering::Relaxed};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use windows::Win32::Graphics::Direct3D12::*;
use windows::Win32::Graphics::Dxgi::Common::*;

/// True once active 3D world rendering has begun (`bench::tick`), used by
/// `gameinput` to stop `VICTORY_BENCH_AUTO_ENTER` pulses.
static IN_WORLD: AtomicBool = AtomicBool::new(false);

/// Returns whether active 3D world rendering has been observed.
pub fn in_world() -> bool {
    IN_WORLD.load(Relaxed)
}

/// Returns whether `VICTORY_BENCH_*` benchmarking is configured for this run.
pub(crate) fn enabled() -> bool {
    bench_config().is_some()
}

/// Monotonic + per-second cumulative host telemetry counters sampled once per
/// presented frame just before `Meter::frame`.
#[derive(Clone, Copy, Default)]
pub(crate) struct RawCounters {
    pub(crate) frame_us: f64,
    pub(crate) present_us: f64,
    pub(crate) prepare_us: u64,
    pub(crate) card_wait_us: u64,
    pub(crate) copy_us: u64,
    pub(crate) copy_bytes: u64,
    pub(crate) copy_back_us: u64,
    pub(crate) copy_back_bytes: u64,
    pub(crate) card_idle_us: u64,
    pub(crate) card_idle_behind_us: u64,
    pub(crate) card_sync_us: u64,
    pub(crate) card_check_us: u64,
    pub(crate) card_lists_us: u64,
    pub(crate) refresh_us: u64,
    pub(crate) submissions: u64,
    pub(crate) draws: u64,
    pub(crate) dropped_draws: u64,
    pub(crate) pipelines_made: u64,
    pub(crate) pipelines_loaded: u64,
    pub(crate) refused_tables: u64,
    pub(crate) free_vram_mb: f64,
    pub(crate) shown_per_frame: u32,
    /// True on frames where `Meter::frame` will swap the per-second counters back to zero.
    pub(crate) meter_will_reset: bool,
}

#[derive(Clone, Default)]
struct FrameSample {
    us: f64,
    present_us: f64,
    prepare_us: f64,
    card_wait_us: f64,
    copy_us: f64,
    copy_bytes: f64,
    copy_back_us: f64,
    copy_back_bytes: f64,
    card_idle_us: f64,
    card_idle_behind_us: f64,
    card_sync_us: f64,
    card_check_us: f64,
    card_lists_us: f64,
    refresh_us: f64,
    submissions: f64,
    draws: f64,
    dropped_draws: u64,
    pipelines_made: f64,
    pipelines_loaded: f64,
    refused_tables: u64,
    free_vram_mb: f64,
    shown_per_frame: f64,
}

#[derive(Clone, Debug)]
struct BenchConfig {
    secs: f64,
    max_secs: f64,
    warmup: usize,
    wait_world_secs: f64,
    out: Option<String>,
    label: String,
    shot_dir: Option<PathBuf>,
}

#[derive(Default)]
struct PrevCounters {
    initialized: bool,
    prepare_us: u64,
    card_wait_us: u64,
    copy_us: u64,
    copy_bytes: u64,
    copy_back_us: u64,
    copy_back_bytes: u64,
    card_idle_us: u64,
    card_idle_behind_us: u64,
    card_sync_us: u64,
    card_check_us: u64,
    card_lists_us: u64,
    refresh_us: u64,
    submissions: u64,
    draws: u64,
    dropped_draws: u64,
    pipelines_made: u64,
    pipelines_loaded: u64,
    refused_tables: u64,
}

struct BenchState {
    started: Instant,
    warmup_left: usize,
    first_world_at: Option<Instant>,
    measurement_active: bool,
    start_shot_armed: bool,
    measure_start: Option<Instant>,
    measure_done_s: Option<f64>,
    world_frames: Vec<FrameSample>,
    all_post_warmup: usize,
    post_shot_stage: u8,
    post_wait_frames: usize,
    pending_shot: Option<&'static str>,
    shot_taken: bool,
    prev: PrevCounters,
}

impl BenchState {
    fn new(warmup: usize) -> Self {
        Self {
            started: Instant::now(),
            warmup_left: warmup,
            first_world_at: None,
            measurement_active: false,
            start_shot_armed: false,
            measure_start: None,
            measure_done_s: None,
            world_frames: Vec::new(),
            all_post_warmup: 0,
            post_shot_stage: 0,
            post_wait_frames: 0,
            pending_shot: None,
            shot_taken: false,
            prev: PrevCounters::default(),
        }
    }

    fn ready_to_measure_at(&self, wait_world_secs: f64, now: Instant) -> bool {
        self.warmup_left == 0
            && self
                .first_world_at
                .is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() >= wait_world_secs)
    }
}

static BENCH_STATE: Mutex<Option<BenchState>> = Mutex::new(None);
static BENCH_DONE: AtomicBool = AtomicBool::new(false);

fn bench_config() -> Option<&'static BenchConfig> {
    static CFG: OnceLock<Option<BenchConfig>> = OnceLock::new();
    CFG.get_or_init(|| {
        let secs = std::env::var("VICTORY_BENCH_SECS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v > 0.0)
            .unwrap_or(0.0);
        let max_secs_env = std::env::var("VICTORY_BENCH_MAX_SECS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v > 0.0);
        if secs <= 0.0 && max_secs_env.is_none() {
            return None;
        }
        let max_secs = max_secs_env.unwrap_or(240.0);
        let warmup = std::env::var("VICTORY_BENCH_WARMUP")
            .ok()
            .and_then(|v| v.parse::<usize>().ok())
            .unwrap_or(5);
        let wait_world_secs = std::env::var("VICTORY_BENCH_WAIT_WORLD_SECS")
            .ok()
            .and_then(|v| v.parse::<f64>().ok())
            .filter(|&v| v.is_finite() && v > 0.0)
            .unwrap_or(0.0);
        let out = std::env::var("VICTORY_BENCH_OUT").ok().filter(|v| !v.is_empty());
        let label = std::env::var("VICTORY_BENCH_LABEL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| String::from("unlabeled"));
        let shot_dir = std::env::var_os("VICTORY_BENCH_SHOT_DIR")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from);
        Some(BenchConfig {
            secs,
            max_secs,
            warmup,
            wait_world_secs,
            out,
            label,
            shot_dir,
        })
    })
    .as_ref()
}

fn ensure_watchdog(cfg: &BenchConfig) {
    static WATCHDOG: std::sync::Once = std::sync::Once::new();
    {
        let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
        if guard.is_none() {
            *guard = Some(BenchState::new(cfg.warmup));
        }
    }
    WATCHDOG.call_once(|| {
        let max_secs = cfg.max_secs;
        let _ = std::thread::Builder::new()
            .name(String::from("victory-bench-watchdog"))
            .spawn(move || {
                std::thread::sleep(Duration::from_secs_f64(max_secs));
                bench_finalize(true);
            });
    });
}

/// Returns the filename stem of a queued benchmark screenshot (`shot_0_start`, etc.).
pub(crate) fn take_pending_shot() -> Option<&'static str> {
    if !enabled() {
        return None;
    }
    let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
    guard.as_mut().and_then(|s| s.pending_shot.take())
}

/// Records that the synchronous benchmark screenshot readback completed this frame.
pub(crate) fn mark_shot_taken() {
    let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
    if let Some(s) = guard.as_mut() {
        s.shot_taken = true;
    }
}

fn delta_resettable(prev: &mut u64, cur: u64, will_reset: bool) -> u64 {
    let d = if cur >= *prev { cur - *prev } else { cur };
    *prev = if will_reset { 0 } else { cur };
    d
}

fn delta_monotonic(prev: &mut u64, cur: u64) -> u64 {
    let d = cur.saturating_sub(*prev);
    *prev = cur;
    d
}

fn compute_sample(prev: &mut PrevCounters, raw: &RawCounters) -> FrameSample {
    let r = raw.meter_will_reset;
    if !prev.initialized {
        prev.initialized = true;
        prev.prepare_us = if r { 0 } else { raw.prepare_us };
        prev.card_wait_us = if r { 0 } else { raw.card_wait_us };
        prev.copy_us = if r { 0 } else { raw.copy_us };
        prev.copy_bytes = if r { 0 } else { raw.copy_bytes };
        prev.copy_back_us = if r { 0 } else { raw.copy_back_us };
        prev.copy_back_bytes = if r { 0 } else { raw.copy_back_bytes };
        prev.card_idle_us = if r { 0 } else { raw.card_idle_us };
        prev.card_idle_behind_us = if r { 0 } else { raw.card_idle_behind_us };
        prev.card_sync_us = if r { 0 } else { raw.card_sync_us };
        prev.card_check_us = if r { 0 } else { raw.card_check_us };
        prev.card_lists_us = if r { 0 } else { raw.card_lists_us };
        prev.refresh_us = if r { 0 } else { raw.refresh_us };
        prev.submissions = raw.submissions;
        prev.draws = raw.draws;
        prev.dropped_draws = raw.dropped_draws;
        prev.pipelines_made = raw.pipelines_made;
        prev.pipelines_loaded = raw.pipelines_loaded;
        prev.refused_tables = raw.refused_tables;
        return FrameSample {
            us: raw.frame_us,
            present_us: raw.present_us,
            free_vram_mb: raw.free_vram_mb,
            shown_per_frame: f64::from(raw.shown_per_frame.max(1)),
            ..Default::default()
        };
    }
    FrameSample {
        us: raw.frame_us,
        present_us: raw.present_us,
        prepare_us: delta_resettable(&mut prev.prepare_us, raw.prepare_us, r) as f64,
        card_wait_us: delta_resettable(&mut prev.card_wait_us, raw.card_wait_us, r) as f64,
        copy_us: delta_resettable(&mut prev.copy_us, raw.copy_us, r) as f64,
        copy_bytes: delta_resettable(&mut prev.copy_bytes, raw.copy_bytes, r) as f64,
        copy_back_us: delta_resettable(&mut prev.copy_back_us, raw.copy_back_us, r) as f64,
        copy_back_bytes: delta_resettable(&mut prev.copy_back_bytes, raw.copy_back_bytes, r) as f64,
        card_idle_us: delta_resettable(&mut prev.card_idle_us, raw.card_idle_us, r) as f64,
        card_idle_behind_us: delta_resettable(&mut prev.card_idle_behind_us, raw.card_idle_behind_us, r) as f64,
        card_sync_us: delta_resettable(&mut prev.card_sync_us, raw.card_sync_us, r) as f64,
        card_check_us: delta_resettable(&mut prev.card_check_us, raw.card_check_us, r) as f64,
        card_lists_us: delta_resettable(&mut prev.card_lists_us, raw.card_lists_us, r) as f64,
        refresh_us: delta_resettable(&mut prev.refresh_us, raw.refresh_us, r) as f64,
        submissions: delta_monotonic(&mut prev.submissions, raw.submissions) as f64,
        draws: delta_monotonic(&mut prev.draws, raw.draws) as f64,
        dropped_draws: delta_monotonic(&mut prev.dropped_draws, raw.dropped_draws),
        pipelines_made: delta_monotonic(&mut prev.pipelines_made, raw.pipelines_made) as f64,
        pipelines_loaded: delta_monotonic(&mut prev.pipelines_loaded, raw.pipelines_loaded) as f64,
        refused_tables: delta_monotonic(&mut prev.refused_tables, raw.refused_tables),
        free_vram_mb: raw.free_vram_mb,
        shown_per_frame: f64::from(raw.shown_per_frame.max(1)),
    }
}

/// Advances the automated benchmark state machine by one presented frame.
pub(crate) fn tick(raw: RawCounters) {
    let Some(cfg) = bench_config() else { return };
    ensure_watchdog(cfg);
    let has_shots = cfg.shot_dir.is_some();
    let should_finish = {
        let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.get_or_insert_with(|| BenchState::new(cfg.warmup));
        let sample = compute_sample(&mut state.prev, &raw);
        let shot_taken = std::mem::take(&mut state.shot_taken);
        let is_world = sample.draws >= 500.0 || (sample.submissions >= 6.0 && sample.draws >= 200.0);
        if is_world && !IN_WORLD.load(Relaxed) {
            IN_WORLD.store(true, Relaxed);
        }
        if state.post_shot_stage > 0 {
            if is_world {
                match state.post_shot_stage {
                    1 if shot_taken => {
                        state.post_shot_stage = 2;
                        state.post_wait_frames = 12;
                    }
                    2 => {
                        if state.post_wait_frames > 0 {
                            state.post_wait_frames -= 1;
                            if state.post_wait_frames == 0 {
                                state.pending_shot = Some("shot_2_post");
                                state.post_shot_stage = 3;
                            }
                        }
                    }
                    3 if shot_taken => {
                        state.post_shot_stage = 4;
                    }
                    _ => {}
                }
            }
            state.post_shot_stage >= 4
        } else if !state.measurement_active {
            let now = Instant::now();
            if is_world {
                state.first_world_at.get_or_insert(now);
                if state.warmup_left > 0 {
                    state.warmup_left -= 1;
                }
            }
            let timed_out_warm = state
                .first_world_at
                .is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() >= cfg.wait_world_secs + 30.0);
            let pipelines_settled = crate::pipeline::making() == 0 || timed_out_warm;
            if pipelines_settled && state.ready_to_measure_at(cfg.wait_world_secs, now) {
                state.measurement_active = true;
                if has_shots && !state.start_shot_armed {
                    state.start_shot_armed = true;
                    state.pending_shot = Some("shot_0_start");
                }
            }
            false
        } else if shot_taken {
            false
        } else {
            state.all_post_warmup += 1;
            if is_world {
                if state.measure_start.is_none() {
                    state.measure_start = Some(Instant::now());
                }
                state.world_frames.push(sample);
            }
            let done = cfg.secs > 0.0
                && state
                    .measure_start
                    .is_some_and(|t| t.elapsed().as_secs_f64() >= cfg.secs)
                && state.world_frames.len() >= 2;
            if done {
                state.measure_done_s = state.measure_start.map(|t| t.elapsed().as_secs_f64());
                if has_shots {
                    state.pending_shot = Some("shot_1_end");
                    state.post_shot_stage = 1;
                    false
                } else {
                    true
                }
            } else {
                false
            }
        }
    };
    if should_finish {
        bench_finalize(false);
    }
}

fn percentile_ms(sorted_ms: &[f64], p: f64) -> f64 {
    if sorted_ms.is_empty() {
        return 0.0;
    }
    let idx = ((sorted_ms.len() - 1) as f64 * p).round() as usize;
    sorted_ms[idx.min(sorted_ms.len() - 1)]
}

fn escape_json_str(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for ch in s.chars() {
        match ch {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c if c.is_control() => out.push_str(&format!("\\u{:04x}", c as u32)),
            c => out.push(c),
        }
    }
    out
}

fn bench_summary_json(
    label: &str,
    timed_out: bool,
    elapsed_total_s: f64,
    measure_s: f64,
    world_frames: &[FrameSample],
    all_frames: usize,
) -> String {
    let profile = if cfg!(feature = "diagnostics") {
        "diagnostics"
    } else {
        "perf"
    };
    let mut ms_list: Vec<f64> = world_frames.iter().map(|f| f.us / 1e3).collect();
    ms_list.sort_by(f64::total_cmp);
    let min_ms = ms_list.first().copied().unwrap_or(0.0);
    let max_ms = ms_list.last().copied().unwrap_or(0.0);
    let p50_ms = percentile_ms(&ms_list, 0.50);
    let p95_ms = percentile_ms(&ms_list, 0.95);
    let p99_ms = percentile_ms(&ms_list, 0.99);
    let world_us_sum: f64 = world_frames.iter().map(|f| f.us).sum();
    let world_count = world_frames.len();
    let avg_world_fps = if world_us_sum > 0.0 {
        world_count as f64 * 1e6 / world_us_sum
    } else {
        0.0
    };
    let wall_world_fps = if measure_s > 0.0 && world_count > 0 {
        world_count as f64 / measure_s
    } else {
        0.0
    };
    let n = world_count.max(1) as f64;
    let avg = |f: fn(&FrameSample) -> f64| -> f64 { world_frames.iter().map(f).sum::<f64>() / n };
    let dropped_draws: u64 = world_frames.iter().map(|f| f.dropped_draws).sum();
    let refused_tables: u64 = world_frames.iter().map(|f| f.refused_tables).sum();
    let min_free_mb = world_frames
        .iter()
        .map(|f| f.free_vram_mb)
        .fold(f64::INFINITY, f64::min);
    let min_free_mb = if min_free_mb.is_finite() { min_free_mb } else { 0.0 };
    let shown_mult = if world_frames.is_empty() { 1.0 } else { avg(|f| f.shown_per_frame) };
    let shown_fps = avg_world_fps * shown_mult;

    format!(
        "{{\
\"label\":\"{}\",\
\"build_profile\":\"{}\",\
\"timed_out\":{},\
\"elapsed_total_s\":{:.3},\
\"measure_s\":{:.3},\
\"world_frames\":{},\
\"all_frames\":{},\
\"avg_world_fps\":{:.3},\
\"wall_world_fps\":{:.3},\
\"shown_fps\":{:.3},\
\"mean_ms\":{:.3},\
\"p50_ms\":{:.3},\
\"p95_ms\":{:.3},\
\"p99_ms\":{:.3},\
\"min_ms\":{:.3},\
\"max_ms\":{:.3},\
\"present_ms\":{:.3},\
\"prepare_ms\":{:.3},\
\"worker_ms\":0.000,\
\"card_wait_ms\":{:.3},\
\"copy_ms\":{:.3},\
\"copy_mb\":{:.3},\
\"copy_back_ms\":{:.3},\
\"copy_back_mb\":{:.3},\
\"card_idle_ms\":{:.3},\
\"card_idle_behind_ms\":{:.3},\
\"card_sync_ms\":{:.3},\
\"card_check_ms\":{:.3},\
\"card_lists_ms\":{:.3},\
\"refresh_ms\":{:.3},\
\"refresh_still_ms\":0.000,\
\"remap_ms\":0.000,\
\"uploads\":0.0,\
\"draws\":{:.1},\
\"submissions\":{:.1},\
\"pipelines_made\":{:.1},\
\"pipelines_loaded\":{:.1},\
\"pipeline_wait_ms\":0.000,\
\"guard_faults\":0.0,\
\"page_faults\":0.0,\
\"dropped_draws\":{},\
\"refused_tables\":{},\
\"min_free_mb\":{:.0}\
}}",
        escape_json_str(label),
        profile,
        timed_out,
        elapsed_total_s,
        measure_s,
        world_count,
        all_frames,
        avg_world_fps,
        wall_world_fps,
        shown_fps,
        avg(|f| f.us) / 1e3,
        p50_ms,
        p95_ms,
        p99_ms,
        min_ms,
        max_ms,
        avg(|f| f.present_us) / 1e3,
        avg(|f| f.prepare_us) / 1e3,
        avg(|f| f.card_wait_us) / 1e3,
        avg(|f| f.copy_us) / 1e3,
        avg(|f| f.copy_bytes) / 1e6,
        avg(|f| f.copy_back_us) / 1e3,
        avg(|f| f.copy_back_bytes) / 1e6,
        avg(|f| f.card_idle_us) / 1e3,
        avg(|f| f.card_idle_behind_us) / 1e3,
        avg(|f| f.card_sync_us) / 1e3,
        avg(|f| f.card_check_us) / 1e3,
        avg(|f| f.card_lists_us) / 1e3,
        avg(|f| f.refresh_us) / 1e3,
        avg(|f| f.draws),
        avg(|f| f.submissions),
        avg(|f| f.pipelines_made),
        avg(|f| f.pipelines_loaded),
        dropped_draws,
        refused_tables,
        min_free_mb,
    )
}

fn bench_finalize(timed_out: bool) {
    if BENCH_DONE.swap(true, Relaxed) {
        return;
    }
    let Some(cfg) = bench_config() else { return };
    crate::pipeline::save_pipeline_cache();
    let snapshot = {
        let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
        guard.take()
    };
    let (elapsed_total_s, measure_s, world_frames, all_frames) = match snapshot {
        Some(s) => (
            s.started.elapsed().as_secs_f64(),
            s.measure_done_s
                .unwrap_or_else(|| s.measure_start.map_or(0.0, |t| t.elapsed().as_secs_f64())),
            s.world_frames,
            s.all_post_warmup,
        ),
        None => (0.0, 0.0, Vec::new(), 0),
    };
    let json = bench_summary_json(
        &cfg.label,
        timed_out,
        elapsed_total_s,
        measure_s,
        &world_frames,
        all_frames,
    );
    if let Some(ref out) = cfg.out {
        let path = std::path::Path::new(out);
        if let Some(parent) = path.parent().filter(|p| !p.as_os_str().is_empty()) {
            let _ = std::fs::create_dir_all(parent);
        }
        if let Err(e) = std::fs::write(path, &json) {
            tracing::warn!(out, error = %e, "benchmark summary file not written");
        }
    }
    tracing::info!("BENCH_SUMMARY: {json}");
    let code = if timed_out { 2 } else { 0 };
    // TerminateProcess avoids Windows CRT DLL_PROCESS_DETACH deadlocks with D3D12/title threads.
    unsafe {
        windows_sys::Win32::System::Threading::TerminateProcess(
            windows_sys::Win32::System::Threading::GetCurrentProcess(),
            code,
        );
    }
}

/// Records a synchronous readback copy of `texture` (in COPY_SOURCE state) for
/// `bench` PNG screenshot verification in any build profile.
pub(crate) fn read_back(
    device: &ID3D12Device,
    list: &ID3D12GraphicsCommandList,
    texture: &ID3D12Resource,
) -> Option<(ID3D12Resource, D3D12_PLACED_SUBRESOURCE_FOOTPRINT)> {
    let mut footprint = D3D12_PLACED_SUBRESOURCE_FOOTPRINT::default();
    let mut total = 0;
    // SAFETY: live texture and command list.
    unsafe {
        let desc = texture.GetDesc();
        device.GetCopyableFootprints(&desc, 0, 1, 0, Some(&mut footprint), None, None, Some(&mut total));
    }
    let heap = D3D12_HEAP_PROPERTIES {
        Type: D3D12_HEAP_TYPE_READBACK,
        ..Default::default()
    };
    let desc = D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: total,
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        ..Default::default()
    };
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: valid device/list/resource args.
    unsafe {
        device
            .CreateCommittedResource(&heap, D3D12_HEAP_FLAG_NONE, &desc, D3D12_RESOURCE_STATE_COPY_DEST, None, &mut buffer)
            .ok()?;
        let buffer = buffer?;
        let to = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(&buffer),
            Type: D3D12_TEXTURE_COPY_TYPE_PLACED_FOOTPRINT,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { PlacedFootprint: footprint },
        };
        let from = D3D12_TEXTURE_COPY_LOCATION {
            pResource: std::mem::transmute_copy(texture),
            Type: D3D12_TEXTURE_COPY_TYPE_SUBRESOURCE_INDEX,
            Anonymous: D3D12_TEXTURE_COPY_LOCATION_0 { SubresourceIndex: 0 },
        };
        list.CopyTextureRegion(&to, 0, 0, 0, &from, None);
        Some((buffer, footprint))
    }
}

/// Maps a completed readback buffer and writes a half-resolution 8-bit RGB PNG
/// named `<name>.png` into `VICTORY_BENCH_SHOT_DIR`.
pub(crate) fn save_read_back(
    name: &str,
    buffer: &ID3D12Resource,
    footprint: &D3D12_PLACED_SUBRESOURCE_FOOTPRINT,
) {
    let Some(dir) = bench_config().and_then(|c| c.shot_dir.as_ref()) else { return };
    let f = footprint.Footprint;
    #[derive(Clone, Copy)]
    enum Kind { Rgba8, Bgra8, Rgb10a2 }
    let kind = match f.Format {
        DXGI_FORMAT_R8G8B8A8_UNORM | DXGI_FORMAT_R8G8B8A8_UNORM_SRGB => Kind::Rgba8,
        DXGI_FORMAT_B8G8R8A8_UNORM | DXGI_FORMAT_B8G8R8A8_UNORM_SRGB => Kind::Bgra8,
        DXGI_FORMAT_R10G10B10A2_UNORM => Kind::Rgb10a2,
        other => {
            tracing::warn!(format = other.0, name, "bench shot skipped: unsupported format");
            return;
        }
    };
    let mut data = std::ptr::null_mut();
    // SAFETY: copy command list finished executing before save_read_back.
    unsafe {
        if buffer.Map(0, None, Some(&mut data)).is_err() || data.is_null() {
            return;
        }
        let pitch = f.RowPitch as usize;
        let rows = std::slice::from_raw_parts(data.cast::<u8>(), pitch * f.Height as usize);
        let (w, h) = ((f.Width / 2).max(1), (f.Height / 2).max(1));
        let mut raw = Vec::with_capacity((w as usize * 3 + 1) * h as usize);
        for y in 0..h as usize {
            raw.push(0);
            let row = &rows[(2 * y).min(f.Height as usize - 1) * pitch..];
            for x in 0..w as usize {
                let p = &row[(2 * x).min(f.Width as usize - 1) * 4..][..4];
                match kind {
                    Kind::Rgba8 => raw.extend([p[0], p[1], p[2]]),
                    Kind::Bgra8 => raw.extend([p[2], p[1], p[0]]),
                    Kind::Rgb10a2 => {
                        let v = u32::from_le_bytes([p[0], p[1], p[2], p[3]]);
                        raw.extend([((v & 0x3ff) >> 2) as u8, (((v >> 10) & 0x3ff) >> 2) as u8, (((v >> 20) & 0x3ff) >> 2) as u8]);
                    }
                }
            }
        }
        buffer.Unmap(0, None);
        let _ = std::fs::create_dir_all(dir);
        let path = dir.join(format!("{name}.png"));
        let png = encode_png(w, h, &raw);
        match std::fs::write(&path, png) {
            Ok(()) => tracing::info!(path = %path.display(), "bench shot saved"),
            Err(e) => tracing::warn!(error = %e, path = %path.display(), "bench shot failed"),
        }
    }
}

fn encode_png(w: u32, h: u32, raw: &[u8]) -> Vec<u8> {
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::with_capacity(13);
    ihdr.extend(w.to_be_bytes());
    ihdr.extend(h.to_be_bytes());
    ihdr.extend([8, 2, 0, 0, 0]);
    png_chunk(&mut png, b"IHDR", &ihdr);
    let mut compressed = vec![0u8; zlib_rs::compress_bound(raw.len())];
    let (idat, rc) = zlib_rs::compress_slice(&mut compressed, raw, zlib_rs::DeflateConfig::new(3));
    debug_assert_eq!(rc, zlib_rs::ReturnCode::Ok);
    png_chunk(&mut png, b"IDAT", idat);
    png_chunk(&mut png, b"IEND", &[]);
    png
}

fn png_chunk(png: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    png.extend((data.len() as u32).to_be_bytes());
    let start = png.len();
    png.extend(kind);
    png.extend(data);
    let mut crc = !0u32;
    for &b in &png[start..] {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = (crc >> 1) ^ (0xedb8_8320 & (crc & 1).wrapping_neg());
        }
    }
    png.extend((!crc).to_be_bytes());
}
