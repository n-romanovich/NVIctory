//! Every frame's length, and what the long ones were made of.
//!
//! The frame-rate line averages over a second or more, and its counters
//! are reset at each line: a single long frame is lost in it, and so is
//! what that frame was made of. Run 222's dips (150 ms frames with some of
//! 250 to 500 ms among them) could not be placed from those lines.
//!
//! Here every counter runs from the start and is never reset. At the end
//! of each present call the totals are read, and their differences since
//! the present before are that frame's. Every five seconds one line gives
//! the frame times (each one, the shortest, the median, the longest), one
//! gives the usual frame's make-up (the mean of the frames that were not
//! long), and each long frame gets a line of its own in the same form, so
//! a long frame is read against a usual one column by column.
//!
//! On by default in diagnostics builds, off in others;
//! `VICTORY_FRAME_LOG=1` or `0` says otherwise. The counters themselves
//! are plain atomic adds in every build.

use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering::Relaxed};

/// Totals since the start (microseconds unless said otherwise).
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum T {
    /// The title's present call, all of it; of it, running the queues'
    /// lines and settling submissions before our copy; and our copy to the
    /// window with the host's present.
    PresentUs,
    PresentLineUs,
    PresentShowUs,
    /// The title's submit calls (`queue::execute`), on every thread.
    ExecuteUs,
    /// The submit thread of ours (`VICTORY_ASYNC_SUBMIT=1`) at work: wall
    /// time running the queues' lines, and its processor time doing so.
    WorkerUs,
    WorkerUserUs,
    WorkerKernelUs,
    /// Submissions sent; preparing them and waiting for the card, on
    /// whichever thread (the frame-rate line's "preparing" and "on the
    /// GPU").
    Submissions,
    PrepareUs,
    CardWaitUs,
    /// The card with nothing of ours queued, and how much of that while
    /// the submitting thread was working.
    CardIdleUs,
    CardIdleBehindUs,
    /// Copies of title memory for submissions (time, bytes), and what
    /// shaders wrote copied back (time, bytes).
    CopyUs,
    CopyBytes,
    CopyBackUs,
    CopyBackBytes,
    /// List calls that record into host lists, on every thread
    /// (nanoseconds, calls). Diagnostics builds only.
    RecordNs,
    RecordCalls,
    /// The runtime changing what title memory shows: calls, the time from
    /// asking for the lock to letting it go, and of that the wait for
    /// readers.
    Remaps,
    RemapUs,
    RemapWaitUs,
    /// Texture refreshes on every thread, and of them the wait for title
    /// memory to hold still; uploads recorded.
    RefreshUs,
    RefreshStillUs,
    Uploads,
    /// Waiting for host pipelines being made.
    PipelineWaitUs,
    /// Writes taken by the guards on view memory.
    GuardFaults,
    /// The title's frame waits: time slept, on every thread.
    PaceUs,
    /// DirectStorage requests finished, their destination bytes, and the
    /// workers' time in them.
    DiskReads,
    DiskBytes,
    DiskUs,
    /// The card's time by kind of list (`crate::cardmeter`), as read a
    /// second and a half after the lists were recorded: our lists that
    /// bring copies in the card's memory up to date and hash their pieces,
    /// our compare lists, and every other list; and how many of each.
    CardSyncUs,
    CardSyncLists,
    CardCheckUs,
    CardCheckLists,
    CardListsUs,
    CardLists,
    /// Looks at which processor a thread is on ([`on_slow_core`]), and how
    /// many found a slow one (an efficiency core of a hybrid processor):
    /// the thread that presents (one look a present), our submit thread
    /// (one a turn), and the recording threads (one every couple of
    /// milliseconds of list calls).
    RenderLooks,
    RenderSlow,
    WorkerLooks,
    WorkerSlow,
    RecordLooks,
    RecordSlow,
    /// The runtime's changes of what title memory shows, by part
    /// (`victory-hle` `xmem.rs`): microseconds in the system's unmapping
    /// calls, in its mapping calls (the split of the placeholder and the
    /// mapping itself), in committing, and in the layer's own notes of the
    /// change (`title_memory_remapped`, `title_memory_view`); then the views
    /// that reached outside the range asked for and were mapped again there,
    /// and those bytes.
    RemapUnmapUs,
    RemapMapUs,
    RemapCommitUs,
    RemapNotesUs,
    RemapCuts,
    RemapCutBytes,
    /// The remapping meter (`victory-hle` `xmem.rs`, `Meter`): the system's
    /// unmapping and mapping calls counted (a remapping call of the title
    /// makes none, one or many of each); the processor cycles the calling
    /// thread used inside them and the processor's clock over the same
    /// calls (their ratio is the share of the calls' time the thread was
    /// on a processor: the rest it stood blocked in the kernel); and the
    /// calls by length (under 50 us, to 200 us, to 1 ms, longer): how many
    /// and their microseconds.
    RemapUnmapCalls,
    RemapUnmapCycles,
    RemapUnmapTsc,
    RemapUnmapC0,
    RemapUnmapC1,
    RemapUnmapC2,
    RemapUnmapC3,
    RemapUnmapU0,
    RemapUnmapU1,
    RemapUnmapU2,
    RemapUnmapU3,
    RemapMapCalls,
    RemapMapCycles,
    RemapMapTsc,
    RemapMapC0,
    RemapMapC1,
    RemapMapC2,
    RemapMapC3,
    RemapMapU0,
    RemapMapU1,
    RemapMapU2,
    RemapMapU3,
    /// Mappings tried a second time after the placeholder was split
    /// (`VICTORY_REMAP_SPLIT`); splits of a placeholder tried, those that
    /// split one, and their microseconds.
    RemapMapRetries,
    RemapSplits,
    RemapSplitsDone,
    RemapSplitUs,
    /// The queue's page-mapping copies as the runtime sees them
    /// (`map_alias`): calls and their microseconds from entry to return
    /// (the wait for the page table's lock included, which `RemapUs` leaves
    /// out); pages mapped, those that were the next page of the same
    /// section after the page mapped just before at the address just
    /// before (one view could show both), and those that were the same
    /// page as it (no view can).
    RemapAliasCalls,
    RemapAliasUs,
    RemapAliasPages,
    RemapAliasRunPages,
    RemapAliasSamePages,
    /// The title's own mapping calls (`XMemMapPhysicalPages`, and each page
    /// of `XMemMapPhysicalPagesScatter`): calls, microseconds, pages.
    RemapDirectCalls,
    RemapDirectUs,
    RemapDirectPages,
    /// The queue's page-mapping copies as the title asks for them
    /// (`queue.rs` `copy_page_mappings`): calls, and ranges and pages by
    /// kind (0 pool pages in a row, 1 one pool page each, 2 unmapped).
    PageMapCalls,
    PageMapRanges0,
    PageMapPages0,
    PageMapRanges1,
    PageMapPages1,
    PageMapRanges2,
    PageMapPages2,
    /// Views of our own on physical pages for DirectStorage's writes
    /// (`xmem.rs` `View`): how many, and the microseconds mapping,
    /// committing and unmapping them.
    DiskViews,
    DiskViewUs,
    /// Draws or dispatches skipped without submitting, and host dynamic tables
    /// refused during descriptor binding.
    DroppedDraws,
    RefusedTables,
    Count,
}

static WORLD_SEEN: AtomicBool = AtomicBool::new(false);

/// Whether at least one world frame (`Submissions >= WORLD_SUBMISSIONS`) has finished.
pub fn world_seen() -> bool {
    WORLD_SEEN.load(Relaxed)
}

const N: usize = T::Count as usize;
static TOTAL: [AtomicU64; N] = [const { AtomicU64::new(0) }; N];

/// Adds to a total.
pub fn add(t: T, n: u64) {
    TOTAL[t as usize].fetch_add(n, Relaxed);
}

/// Takes from a total (a time that was summed over threads is corrected
/// to the time it took).
pub fn sub(t: T, n: u64) {
    TOTAL[t as usize].fetch_sub(n, Relaxed);
}

/// What a thread did inside our calls since its last present: for the
/// thread that presents (the title's render thread).
#[derive(Clone, Copy)]
#[repr(usize)]
pub enum H {
    /// List calls, nanoseconds.
    RecordNs,
    /// Submit calls, microseconds.
    ExecuteUs,
    /// Frame waits, microseconds slept.
    PaceUs,
    Count,
}

const HN: usize = H::Count as usize;

thread_local! {
    static HERE: std::cell::Cell<[u64; HN]> = const { std::cell::Cell::new([0; HN]) };
}

/// Adds to this thread's own count.
pub fn here(h: H, n: u64) {
    HERE.with(|c| {
        let mut v = c.get();
        v[h as usize] += n;
        c.set(v);
    });
}

/// Whether the processor this thread runs on right now is a slow one: on a
/// processor with two kinds of cores (the console has eight alike; an Intel
/// hybrid has fast cores and efficiency cores at about half their speed),
/// one of a lower efficiency class than the best. Always false where all
/// cores are alike.
pub fn on_slow_core() -> bool {
    use windows_sys::Win32::System::Threading::GetCurrentProcessorNumber;
    /// By logical processor (of group 0): whether it is slow.
    static SLOW: std::sync::OnceLock<Vec<bool>> = std::sync::OnceLock::new();
    let slow = SLOW.get_or_init(|| {
        let sets = cpu_sets();
        let best = sets.iter().map(|c| c.2).max().unwrap_or(0);
        let mut slow = vec![false; sets.iter().map(|c| c.1 as usize + 1).max().unwrap_or(0)];
        for (_, processor, class) in &sets {
            slow[*processor as usize] = *class < best;
        }
        tracing::info!(
            "processors: {} logical, {} of them slow ones (a lower efficiency class than the best); the frame log counts how \
             often the render, submit and recording threads are found on a slow one",
            slow.len(),
            slow.iter().filter(|&&s| s).count()
        );
        slow
    });
    // SAFETY: a plain query.
    let processor = unsafe { GetCurrentProcessorNumber() } as usize;
    slow.get(processor).copied().unwrap_or(false)
}

/// The system's processor sets of group 0: each one's id, its logical
/// processor and its efficiency class (higher is faster).
fn cpu_sets() -> Vec<(u32, u8, u8)> {
    use windows_sys::Win32::System::SystemInformation::{GetSystemCpuSetInformation, SYSTEM_CPU_SET_INFORMATION};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    let mut bytes = 0u32;
    // SAFETY: a size query, then the call into a buffer of that size.
    unsafe { GetSystemCpuSetInformation(std::ptr::null_mut(), 0, &mut bytes, GetCurrentProcess(), 0) };
    let mut buffer = vec![0u64; (bytes as usize).div_ceil(8).max(1)];
    // SAFETY: as above; the buffer holds `bytes` bytes, aligned for the records.
    let ok = unsafe { GetSystemCpuSetInformation(buffer.as_mut_ptr().cast(), bytes, &mut bytes, GetCurrentProcess(), 0) };
    let mut sets = Vec::new();
    let mut at = 0usize;
    while ok != 0 && at + size_of::<SYSTEM_CPU_SET_INFORMATION>() <= bytes as usize {
        // SAFETY: a record inside the buffer; each says its own size.
        let info = unsafe { &*(buffer.as_ptr().cast::<u8>().add(at).cast::<SYSTEM_CPU_SET_INFORMATION>()) };
        if info.Size == 0 {
            break;
        }
        // SAFETY: the record's type is CpuSet (the only one there is).
        let set = unsafe { &info.Anonymous.CpuSet };
        if set.Group == 0 {
            sets.push((set.Id, set.LogicalProcessorIndex, set.EfficiencyClass));
        }
        at += info.Size as usize;
    }
    sets
}

/// The slow logical processors of group 0 as a mask (a lower efficiency
/// class than the best): 0 where all cores are alike.
pub fn slow_processors() -> usize {
    let sets = cpu_sets();
    let best = sets.iter().map(|c| c.2).max().unwrap_or(0);
    sets.iter().filter(|c| c.2 < best && c.1 < usize::BITS as u8).fold(0, |mask, c| mask | 1usize << c.1)
}

/// Asks the system to run the calling thread on the fast cores only, where
/// the processor has two kinds (`VICTORY_FAST_CORES=0`: not asked).
///
/// The title keeps its own threads on fast cores (run 229: its render
/// thread in 3,484 looks of 3,484, its recording threads in 104,254 of
/// 104,254), as on the console, whose eight cores are alike. The layer's
/// submit thread was found on a slow one in 1,529 looks of 24,021, and the
/// frame waits for that thread. A set of processors selected for a thread
/// is a preference the scheduler keeps unless nothing of it is free.
pub fn keep_on_fast_cores(what: &str) {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadSelectedCpuSets};
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    if !*ON.get_or_init(|| std::env::var_os("VICTORY_FAST_CORES").is_none_or(|v| v != "0")) {
        return;
    }
    let sets = cpu_sets();
    let best = sets.iter().map(|c| c.2).max().unwrap_or(0);
    let fast: Vec<u32> = sets.iter().filter(|c| c.2 == best).map(|c| c.0).collect();
    // All alike (or nothing known): nothing to ask for.
    if fast.is_empty() || fast.len() == sets.len() {
        return;
    }
    // SAFETY: our own thread and a list of the system's own set ids.
    let ok = unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), fast.as_ptr(), fast.len() as u32) };
    if ok == 0 {
        tracing::warn!(what, error = %std::io::Error::last_os_error(), "the thread could not be kept on the fast cores");
    } else {
        tracing::info!(what, fast = fast.len(), of = sets.len(), "the thread is kept on the fast cores (VICTORY_FAST_CORES=0: not)");
    }
}

/// Asks the system to run the calling thread on the slow cores only, where
/// the processor has two kinds and at least eight slow logical processors
/// (a helper that must not take a fast core from the title's threads).
/// True if it was asked.
///
/// The title pins its threads as on the console, where disk decompression
/// is the hardware's: measured on a 14700KF, 31 of its threads are tied to
/// logical processors 0-13, the fast cores. The layer decompresses on as
/// many worker threads as there are logical processors (28), free to run
/// anywhere: in the opening cutscene's streaming stretch about ten of them
/// were busy while the title's recording calls took three times as long.
pub fn keep_on_slow_cores(what: &str) -> bool {
    use windows_sys::Win32::System::Threading::{GetCurrentThread, SetThreadSelectedCpuSets};
    let sets = cpu_sets();
    let best = sets.iter().map(|c| c.2).max().unwrap_or(0);
    let slow: Vec<u32> = sets.iter().filter(|c| c.2 < best).map(|c| c.0).collect();
    if slow.len() < 8 {
        return false;
    }
    // SAFETY: our own thread and a list of the system's own set ids.
    let ok = unsafe { SetThreadSelectedCpuSets(GetCurrentThread(), slow.as_ptr(), slow.len() as u32) } != 0;
    static ONCE: std::sync::Once = std::sync::Once::new();
    ONCE.call_once(|| {
        tracing::info!(what, slow = slow.len(), of = sets.len(), ok, "helper threads are kept on the slow cores: the first one");
    });
    ok
}

/// Whether frames are logged.
pub fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| {
        if bench_config().is_some() {
            return true;
        }
        match std::env::var_os("VICTORY_FRAME_LOG") {
            Some(v) => v != "0",
            None => cfg!(feature = "diagnostics"),
        }
    })
}

fn micros(t: windows_sys::Win32::Foundation::FILETIME) -> u64 {
    (u64::from(t.dwHighDateTime) << 32 | u64::from(t.dwLowDateTime)) / 10
}

/// This thread's processor time so far (user, kernel), in microseconds.
pub fn thread_times() -> (u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentThread, GetThreadTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: our own thread and four valid out pointers.
    unsafe { GetThreadTimes(GetCurrentThread(), &mut created, &mut exited, &mut kernel, &mut user) };
    (micros(user), micros(kernel))
}

/// The process's processor time so far (user, kernel), in microseconds.
fn process_times() -> (u64, u64) {
    use windows_sys::Win32::Foundation::FILETIME;
    use windows_sys::Win32::System::Threading::{GetCurrentProcess, GetProcessTimes};
    let zero = FILETIME { dwLowDateTime: 0, dwHighDateTime: 0 };
    let (mut created, mut exited, mut kernel, mut user) = (zero, zero, zero, zero);
    // SAFETY: our own process and four valid out pointers.
    unsafe { GetProcessTimes(GetCurrentProcess(), &mut created, &mut exited, &mut kernel, &mut user) };
    (micros(user), micros(kernel))
}

/// The process's page faults so far (soft and hard).
fn page_faults() -> u64 {
    use windows_sys::Win32::System::ProcessStatus::{K32GetProcessMemoryInfo, PROCESS_MEMORY_COUNTERS};
    use windows_sys::Win32::System::Threading::GetCurrentProcess;
    // SAFETY: plain data the call fills in.
    let mut c: PROCESS_MEMORY_COUNTERS = unsafe { std::mem::zeroed() };
    c.cb = size_of::<PROCESS_MEMORY_COUNTERS>() as u32;
    // SAFETY: our own process and a sized structure.
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb) };
    u64::from(c.PageFaultCount)
}

/// The PC's free physical memory, in MiB.
pub(crate) fn free_mb() -> u64 {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    // SAFETY: plain data the call fills in.
    let mut m: MEMORYSTATUSEX = unsafe { std::mem::zeroed() };
    m.dwLength = size_of::<MEMORYSTATUSEX>() as u32;
    // SAFETY: a sized structure.
    unsafe { GlobalMemoryStatusEx(&mut m) };
    m.ullAvailPhys >> 20
}

/// Values read when a frame ends, all running totals but the last.
const S: usize = 11;
const S_THREAD_USER: usize = 0;
const S_THREAD_KERNEL: usize = 1;
const S_PROCESS_USER: usize = 2;
const S_PROCESS_KERNEL: usize = 3;
const S_PAGE_FAULTS: usize = 4;
const S_DRAWS: usize = 5;
const S_PIPELINES_MADE: usize = 6;
const S_PIPELINES_LOADED: usize = 7;
const S_STAGING_REUSED: usize = 8;
const S_STAGING_MADE: usize = 9;
/// Not a total: the free memory then.
const S_FREE_MB: usize = 10;

fn sample() -> [u64; S] {
    let (tu, tk) = thread_times();
    let (pu, pk) = process_times();
    [
        tu,
        tk,
        pu,
        pk,
        page_faults(),
        crate::draw::drawn(),
        crate::pipeline::frame_log_counts().0,
        crate::pipeline::frame_log_counts().1,
        crate::texture::SPARE_STATS[0].load(Relaxed),
        crate::texture::SPARE_STATS[1].load(Relaxed),
        free_mb(),
    ]
}

/// One frame: its number, when it ended (seconds since the first), its
/// length in microseconds, and the differences of the totals, the sampled
/// values and the presenting thread's own counts over it.
#[derive(Clone)]
struct Frame {
    number: u64,
    at: f64,
    us: f64,
    t: [f64; N],
    s: [f64; S],
    h: [f64; HN],
}

struct State {
    first: std::time::Instant,
    /// The last frame's end: when, the totals and samples then, and the
    /// thread that presented.
    last: Option<(std::time::Instant, [u64; N], [u64; S], u32)>,
    number: u64,
    frames: Vec<Frame>,
    since: std::time::Instant,
    /// The lengths of the last frames (microseconds), for the usual one.
    recent: std::collections::VecDeque<f64>,
}

static STATE: Mutex<Option<State>> = Mutex::new(None);

fn median(values: impl Iterator<Item = f64>) -> f64 {
    let mut v: Vec<f64> = values.collect();
    if v.is_empty() {
        return 0.0;
    }
    v.sort_by(f64::total_cmp);
    v[v.len() / 2]
}

/// A frame's make-up as text (`f` may be a mean of frames).
fn text(f: &Frame) -> String {
    let t = |x: T| f.t[x as usize];
    let ms = |x: T| f.t[x as usize] / 1e3;
    let s = |i: usize| f.s[i];
    let h = |x: H| f.h[x as usize];
    let line = format!(
        "{:.0} ms | render thread: ran {:.0} ms (user {:.0}, kernel {:.0}); in the present call {:.1} (lines and settling \
         {:.1}, copy and show {:.1}), in submit calls {:.1}, in list calls {:.1}, paced {:.1} | submit thread: at work \
         {:.1} ms (user {:.1}, kernel {:.1}); {:.0} submissions, preparing {:.1}, waiting for the card {:.1}; copies {:.1} \
         ms {:.1} MB; copy-back {:.1} ms {:.2} MB | card: idle {:.1} ms ({:.1} behind us); by its own clock, of the lists of a moment ago: our \
         send-and-hash lists {:.1} ms in {:.0}, our compare lists {:.1} ms in {:.0}, all other lists {:.1} ms in {:.0} | \
         recording, all threads: {:.1} ms in {:.0} calls; all submit calls {:.1} ms | textures: refresh {:.1} ms ({:.1} waiting for memory to hold \
         still), {:.0} uploads, staging {:.0} made {:.0} reused | remapping: {:.0} calls {:.1} ms ({:.1} waiting for \
         readers; of it the system's unmapping {:.1}, its mapping {:.1}, committing {:.1}, our own notes of the change \
         {:.1}; {:.0} views cut, {:.1} MB of them mapped again) | pipelines: {:.0} made, {:.0} loaded, {:.1} ms waited | disk: {:.0} reads {:.1} MB {:.1} worker ms | \
         faults: {:.0} page, {:.0} guard | process: {:.0} user {:.0} kernel ms | pacing, all threads {:.1} ms | {:.0} \
         draws | {:.0} MB free | found on a slow core: the render thread {:.0} of {:.0} looks, the submit thread {:.0} of {:.0}, recording threads {:.0} of {:.0}",
        f.us / 1e3,
        (s(S_THREAD_USER) + s(S_THREAD_KERNEL)) / 1e3,
        s(S_THREAD_USER) / 1e3,
        s(S_THREAD_KERNEL) / 1e3,
        ms(T::PresentUs),
        ms(T::PresentLineUs),
        ms(T::PresentShowUs),
        h(H::ExecuteUs) / 1e3,
        h(H::RecordNs) / 1e6,
        h(H::PaceUs) / 1e3,
        ms(T::WorkerUs),
        ms(T::WorkerUserUs),
        ms(T::WorkerKernelUs),
        t(T::Submissions),
        ms(T::PrepareUs),
        ms(T::CardWaitUs),
        ms(T::CopyUs),
        t(T::CopyBytes) / 1e6,
        ms(T::CopyBackUs),
        t(T::CopyBackBytes) / 1e6,
        ms(T::CardIdleUs),
        ms(T::CardIdleBehindUs),
        ms(T::CardSyncUs),
        t(T::CardSyncLists),
        ms(T::CardCheckUs),
        t(T::CardCheckLists),
        ms(T::CardListsUs),
        t(T::CardLists),
        t(T::RecordNs) / 1e6,
        t(T::RecordCalls),
        ms(T::ExecuteUs),
        ms(T::RefreshUs),
        ms(T::RefreshStillUs),
        t(T::Uploads),
        s(S_STAGING_MADE),
        s(S_STAGING_REUSED),
        t(T::Remaps),
        ms(T::RemapUs),
        ms(T::RemapWaitUs),
        ms(T::RemapUnmapUs),
        ms(T::RemapMapUs),
        ms(T::RemapCommitUs),
        ms(T::RemapNotesUs),
        t(T::RemapCuts),
        t(T::RemapCutBytes) / (1 << 20) as f64,
        s(S_PIPELINES_MADE),
        s(S_PIPELINES_LOADED),
        ms(T::PipelineWaitUs),
        t(T::DiskReads),
        t(T::DiskBytes) / 1e6,
        ms(T::DiskUs),
        s(S_PAGE_FAULTS),
        t(T::GuardFaults),
        s(S_PROCESS_USER) / 1e3,
        s(S_PROCESS_KERNEL) / 1e3,
        ms(T::PaceUs),
        s(S_DRAWS),
        s(S_FREE_MB),
        t(T::RenderSlow),
        t(T::RenderLooks),
        t(T::WorkerSlow),
        t(T::WorkerLooks),
        t(T::RecordSlow),
        t(T::RecordLooks),
    );
    line + &remap_meter(f)
}

/// The remapping meter's part of a frame's line (the totals are described
/// at [`T::RemapUnmapCalls`] and after it).
fn remap_meter(f: &Frame) -> String {
    let t = |x: T| f.t[x as usize];
    let ms = |x: T| f.t[x as usize] / 1e3;
    // The share of the calls' time their thread was on a processor. The
    // cycles are read just outside the clock's two readings, so a short
    // call can come out a little over the whole.
    let on = |cycles: T, tsc: T| if t(tsc) > 0.0 { (100.0 * t(cycles) / t(tsc)).min(100.0) } else { 0.0 };
    format!(
        " | remapping, metered: {:.0} system unmaps (on a processor {:.0} % of their time; under 50 us {:.0} = {:.1} ms, \
         to 200 us {:.0} = {:.1}, to 1 ms {:.0} = {:.1}, longer {:.0} = {:.1}), {:.0} system maps (on a processor {:.0} %; \
         under 50 us {:.0} = {:.1} ms, to 200 us {:.0} = {:.1}, to 1 ms {:.0} = {:.1}, longer {:.0} = {:.1}; {:.0} tried again \
         after a split); splits tried {:.0}, needed {:.0}, {:.1} ms; through the queue's page-mapping copies {:.0} calls \
         {:.1} ms with the wait for the page table ({:.0} copies: {:.0} ranges {:.0} pages of pool pages in a row, {:.0} \
         ranges {:.0} pages of one pool page each, {:.0} ranges {:.0} pages unmapped), {:.0} pages mapped, {:.0} the next \
         page after the one before, {:.0} the same page as the one before; the title's own mapping calls {:.0}, {:.1} \
         ms, {:.0} pages; views for disk writes {:.0}, {:.1} ms",
        t(T::RemapUnmapCalls),
        on(T::RemapUnmapCycles, T::RemapUnmapTsc),
        t(T::RemapUnmapC0),
        ms(T::RemapUnmapU0),
        t(T::RemapUnmapC1),
        ms(T::RemapUnmapU1),
        t(T::RemapUnmapC2),
        ms(T::RemapUnmapU2),
        t(T::RemapUnmapC3),
        ms(T::RemapUnmapU3),
        t(T::RemapMapCalls),
        on(T::RemapMapCycles, T::RemapMapTsc),
        t(T::RemapMapC0),
        ms(T::RemapMapU0),
        t(T::RemapMapC1),
        ms(T::RemapMapU1),
        t(T::RemapMapC2),
        ms(T::RemapMapU2),
        t(T::RemapMapC3),
        ms(T::RemapMapU3),
        t(T::RemapMapRetries),
        t(T::RemapSplits),
        t(T::RemapSplitsDone),
        ms(T::RemapSplitUs),
        t(T::RemapAliasCalls),
        ms(T::RemapAliasUs),
        t(T::PageMapCalls),
        t(T::PageMapRanges0),
        t(T::PageMapPages0),
        t(T::PageMapRanges1),
        t(T::PageMapPages1),
        t(T::PageMapRanges2),
        t(T::PageMapPages2),
        t(T::RemapAliasPages),
        t(T::RemapAliasRunPages),
        t(T::RemapAliasSamePages),
        t(T::RemapDirectCalls),
        ms(T::RemapDirectUs),
        t(T::RemapDirectPages),
        t(T::DiskViews),
        ms(T::DiskViewUs),
    )
}

/// The mean of `frames` (not empty).
fn mean(frames: &[&Frame]) -> Frame {
    let n = frames.len() as f64;
    let mut out = Frame { number: 0, at: 0.0, us: 0.0, t: [0.0; N], s: [0.0; S], h: [0.0; HN] };
    for f in frames {
        out.us += f.us / n;
        for i in 0..N {
            out.t[i] += f.t[i] / n;
        }
        for i in 0..S {
            out.s[i] += f.s[i] / n;
        }
        for i in 0..HN {
            out.h[i] += f.h[i] / n;
        }
    }
    out
}

/// Over how many microseconds a frame is long, the usual one being
/// `usual`: half as long again, and at least 40 ms more.
fn long_over(usual: f64) -> f64 {
    (usual * 1.5).max(usual + 40_000.0)
}

/// The lines of a reading: the frame times, the usual frame, the long ones.
fn lines(frames: &[Frame], usual: f64, seconds: f64) -> Vec<String> {
    let over = long_over(usual);
    let (long, plain): (Vec<&Frame>, Vec<&Frame>) = frames.iter().partition(|f| f.us > over);
    let each: Vec<String> = frames.iter().map(|f| format!("{:.0}", f.us / 1e3)).collect();
    let shortest = frames.iter().map(|f| f.us).fold(f64::INFINITY, f64::min);
    let longest = frames.iter().map(|f| f.us).fold(0.0, f64::max);
    let mut out = vec![format!(
        "frame times: {} frames in {seconds:.1} s: shortest {:.0} ms, median {:.0}, longest {:.0}; {} long (over {:.0} ms, \
         the usual frame of the last {RECENT} being {:.0}); each: {}",
        frames.len(),
        shortest / 1e3,
        median(frames.iter().map(|f| f.us)) / 1e3,
        longest / 1e3,
        long.len(),
        over / 1e3,
        usual / 1e3,
        each.join(" ")
    )];
    if !plain.is_empty() {
        out.push(format!("usual frame (the mean of {} not long): {}", plain.len(), text(&mean(&plain))));
    }
    for f in long.iter().take(LONG_MOST) {
        out.push(format!("long frame {} at {:.1} s: {}", f.number, f.at, text(f)));
    }
    if long.len() > LONG_MOST {
        out.push(format!("long frames: {} more in this reading are not listed", long.len() - LONG_MOST));
    }
    out
}

/// Frames whose lengths give the usual one, and the long frames listed in
/// a reading at most.
const RECENT: usize = 64;
const LONG_MOST: usize = 8;

/// A frame ends: called at the end of the title's present call, on the
/// thread that made it.
pub fn frame() {
    if !on() {
        return;
    }
    crate::cardmeter::collect();
    add(T::RenderLooks, 1);
    if on_slow_core() {
        add(T::RenderSlow, 1);
    }
    let now = std::time::Instant::now();
    let totals: [u64; N] = std::array::from_fn(|i| TOTAL[i].load(Relaxed));
    let sampled = sample();
    let here = HERE.with(|c| c.replace([0; HN]));
    // SAFETY: a plain query.
    let thread = unsafe { windows_sys::Win32::System::Threading::GetCurrentThreadId() };
    let mut state = STATE.lock().unwrap_or_else(|e| e.into_inner());
    let state = state.get_or_insert_with(|| State {
        first: now,
        last: None,
        number: 0,
        frames: Vec::new(),
        since: now,
        recent: std::collections::VecDeque::new(),
    });
    state.number += 1;
    if let Some((then, t0, s0, thread0)) = state.last.replace((now, totals, sampled, thread)) {
        let mut f = Frame {
            number: state.number,
            at: (now - state.first).as_secs_f64(),
            us: (now - then).as_micros() as f64,
            t: std::array::from_fn(|i| totals[i].wrapping_sub(t0[i]) as i64 as f64),
            s: std::array::from_fn(|i| sampled[i].wrapping_sub(s0[i]) as i64 as f64),
            h: here.map(|v| v as f64),
        };
        f.s[S_FREE_MB] = sampled[S_FREE_MB] as f64;
        if thread != thread0 {
            // Another thread presented: its processor time is not this frame's.
            (f.s[S_THREAD_USER], f.s[S_THREAD_KERNEL]) = (0.0, 0.0);
        }
        if f.t[T::Submissions as usize] >= WORLD_SUBMISSIONS {
            WORLD_SEEN.store(true, Relaxed);
        }
        bench_tick(&f);
        state.frames.push(f);
    } else {
        bench_init();
    }
    let elapsed = state.since.elapsed();
    if elapsed < std::time::Duration::from_secs(5) || state.frames.is_empty() {
        return;
    }
    let frames = std::mem::take(&mut state.frames);
    state.since = now;
    // The usual frame: the median of the last frames, this reading's with
    // those before it.
    for f in &frames {
        if state.recent.len() == RECENT {
            state.recent.pop_front();
        }
        state.recent.push_back(f.us);
    }
    let usual = median(state.recent.iter().copied());
    for line in lines(&frames, usual, elapsed.as_secs_f64()) {
        tracing::info!("{line}");
    }
    tracing::info!("{}", kinds(&frames));
}

/// Host submissions a frame from which a frame counts as one of the world:
/// the title's frame there is a burst (9 to 12 host submissions at the boat
/// save, 29 in the first rooms); its menus, fades and loading screens send
/// two or three and run at the title's own 30 a second.
const WORLD_SUBMISSIONS: f64 = 6.0;

/// One more line of a reading: the frames of the world apart from the
/// others, each kind with its own time. A run's frames a second over "the
/// world phase" counted both: runs 306 and 308 (the boat save) read 9.1 and
/// 9.6 a second with 6.7 and 6.2 in the world's own frames, and run 309
/// read 9.3 with 8.7 there, so a gain of a third looked like none.
fn kinds(frames: &[Frame]) -> String {
    let (world, other): (Vec<&Frame>, Vec<&Frame>) =
        frames.iter().partition(|f| f.t[T::Submissions as usize] >= WORLD_SUBMISSIONS);
    let sum = |v: &[&Frame]| v.iter().map(|f| f.us).sum::<f64>();
    let (w, o) = (sum(&world), sum(&other));
    format!(
        "frames by kind: {} of the world ({WORLD_SUBMISSIONS:.0} or more host submissions) in {:.1} s: mean {:.0} ms, {:.2} a second while they ran; {} menu or loading frames (fewer submissions) in {:.1} s: mean {:.0} ms",
        world.len(),
        w / 1e6,
        w / 1e3 / world.len().max(1) as f64,
        world.len() as f64 * 1e6 / w.max(1.0),
        other.len(),
        o / 1e6,
        o / 1e3 / other.len().max(1) as f64
    )
}

#[derive(Clone, Debug)]
struct BenchConfig {
    secs: f64,
    max_secs: f64,
    warmup: usize,
    wait_world_secs: f64,
    out: Option<String>,
    label: String,
    has_shots: bool,
}

struct BenchState {
    started: std::time::Instant,
    warmup_left: usize,
    first_world_at: Option<std::time::Instant>,
    measurement_active: bool,
    start_shot_armed: bool,
    measure_start: Option<std::time::Instant>,
    measure_done_s: Option<f64>,
    world_frames: Vec<Frame>,
    all_post_warmup: usize,
    post_shot_stage: u8,
    post_wait_frames: usize,
}

impl BenchState {
    fn new(warmup: usize) -> Self {
        Self {
            started: std::time::Instant::now(),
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
        }
    }

    fn ready_to_measure_at(&self, wait_world_secs: f64, now: std::time::Instant) -> bool {
        self.warmup_left == 0
            && self
                .first_world_at
                .is_some_and(|t| now.saturating_duration_since(t).as_secs_f64() >= wait_world_secs)
    }
}

fn parse_wait_world_secs(raw: Option<&str>) -> f64 {
    raw.and_then(|v| v.parse::<f64>().ok())
        .filter(|&v| v.is_finite() && v > 0.0)
        .unwrap_or(0.0)
}

static BENCH_STATE: Mutex<Option<BenchState>> = Mutex::new(None);
static BENCH_DONE: AtomicBool = AtomicBool::new(false);

fn bench_config() -> Option<&'static BenchConfig> {
    static CFG: std::sync::OnceLock<Option<BenchConfig>> = std::sync::OnceLock::new();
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
        let wait_world_secs = parse_wait_world_secs(
            std::env::var("VICTORY_BENCH_WAIT_WORLD_SECS").ok().as_deref(),
        );
        let out = std::env::var("VICTORY_BENCH_OUT").ok().filter(|v| !v.is_empty());
        let label = std::env::var("VICTORY_BENCH_LABEL")
            .ok()
            .filter(|v| !v.is_empty())
            .unwrap_or_else(|| String::from("unlabeled"));
        let has_shots = std::env::var_os("VICTORY_BENCH_SHOT_DIR")
            .is_some_and(|v| !v.is_empty());
        Some(BenchConfig {
            secs,
            max_secs,
            warmup,
            wait_world_secs,
            out,
            label,
            has_shots,
        })
    })
    .as_ref()
}

fn bench_init() {
    let Some(cfg) = bench_config() else { return };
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
                std::thread::sleep(std::time::Duration::from_secs_f64(max_secs));
                bench_finalize(true);
            });
    });
}

fn bench_tick(f: &Frame) {
    let Some(cfg) = bench_config() else { return };
    bench_init();
    let shot_taken = crate::capture::take_bench_shot_taken();
    let is_world = f.t[T::Submissions as usize] >= WORLD_SUBMISSIONS;
    let should_finish = {
        let mut guard = BENCH_STATE.lock().unwrap_or_else(|e| e.into_inner());
        let state = guard.get_or_insert_with(|| BenchState::new(cfg.warmup));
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
                                crate::capture::arm_bench_shot("shot_2_post");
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
            let now = std::time::Instant::now();
            if is_world {
                state.first_world_at.get_or_insert(now);
                if state.warmup_left > 0 {
                    state.warmup_left -= 1;
                }
            }
            if state.ready_to_measure_at(cfg.wait_world_secs, now) {
                state.measurement_active = true;
                if cfg.has_shots && !state.start_shot_armed {
                    state.start_shot_armed = true;
                    crate::capture::arm_bench_shot("shot_0_start");
                }
            }
            false
        } else if shot_taken {
            // Exclude the readback screenshot frame from timing.
            false
        } else {
            state.all_post_warmup += 1;
            if is_world {
                if state.measure_start.is_none() {
                    state.measure_start = Some(std::time::Instant::now());
                }
                state.world_frames.push(f.clone());
            }
            let done = cfg.secs > 0.0
                && state
                    .measure_start
                    .is_some_and(|t| t.elapsed().as_secs_f64() >= cfg.secs)
                && state.world_frames.len() >= 2;
            if done {
                state.measure_done_s = state.measure_start.map(|t| t.elapsed().as_secs_f64());
                if cfg.has_shots {
                    crate::capture::arm_bench_shot("shot_1_end");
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
    world_frames: &[Frame],
    all_frames: usize,
) -> String {
    let profile = if cfg!(feature = "diagnostics") {
        "diagnostics"
    } else {
        "release"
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
    let refs: Vec<&Frame> = world_frames.iter().collect();
    let m = if refs.is_empty() {
        Frame {
            number: 0,
            at: 0.0,
            us: 0.0,
            t: [0.0; N],
            s: [0.0; S],
            h: [0.0; HN],
        }
    } else {
        mean(&refs)
    };
    let dropped_draws: u64 = world_frames
        .iter()
        .map(|f| f.t[T::DroppedDraws as usize].max(0.0) as u64)
        .sum();
    let refused_tables: u64 = world_frames
        .iter()
        .map(|f| f.t[T::RefusedTables as usize].max(0.0) as u64)
        .sum();
    let min_free_mb = world_frames
        .iter()
        .map(|f| f.s[S_FREE_MB])
        .fold(f64::INFINITY, f64::min);
    let min_free_mb = if min_free_mb.is_finite() { min_free_mb } else { 0.0 };
    let mt = |x: T| m.t[x as usize] / 1e3;
    let vt = |x: T| m.t[x as usize];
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
\"mean_ms\":{:.3},\
\"p50_ms\":{:.3},\
\"p95_ms\":{:.3},\
\"p99_ms\":{:.3},\
\"min_ms\":{:.3},\
\"max_ms\":{:.3},\
\"present_ms\":{:.3},\
\"prepare_ms\":{:.3},\
\"worker_ms\":{:.3},\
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
\"refresh_still_ms\":{:.3},\
\"remap_ms\":{:.3},\
\"uploads\":{:.1},\
\"draws\":{:.1},\
\"submissions\":{:.1},\
\"pipelines_made\":{:.1},\
\"pipelines_loaded\":{:.1},\
\"pipeline_wait_ms\":{:.3},\
\"guard_faults\":{:.1},\
\"page_faults\":{:.1},\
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
        m.us / 1e3,
        p50_ms,
        p95_ms,
        p99_ms,
        min_ms,
        max_ms,
        mt(T::PresentUs),
        mt(T::PrepareUs),
        mt(T::WorkerUs),
        mt(T::CardWaitUs),
        mt(T::CopyUs),
        vt(T::CopyBytes) / 1e6,
        mt(T::CopyBackUs),
        vt(T::CopyBackBytes) / 1e6,
        mt(T::CardIdleUs),
        mt(T::CardIdleBehindUs),
        mt(T::CardSyncUs),
        mt(T::CardCheckUs),
        mt(T::CardListsUs),
        mt(T::RefreshUs),
        mt(T::RefreshStillUs),
        mt(T::RemapUs),
        vt(T::Uploads),
        m.s[S_DRAWS],
        vt(T::Submissions),
        m.s[S_PIPELINES_MADE],
        m.s[S_PIPELINES_LOADED],
        mt(T::PipelineWaitUs),
        vt(T::GuardFaults),
        m.s[S_PAGE_FAULTS],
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
    #[cfg(windows)]
    crate::pipeline::save_library();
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
    std::process::exit(if timed_out { 2 } else { 0 });
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(number: u64, ms: f64) -> Frame {
        let mut f = Frame { number, at: number as f64, us: ms * 1e3, t: [0.0; N], s: [0.0; S], h: [0.0; HN] };
        f.t[T::PresentUs as usize] = ms * 100.0;
        f.t[T::Uploads as usize] = ms;
        f
    }

    #[test]
    fn a_long_frame_is_listed_beside_the_usual_one() {
        let frames: Vec<Frame> = [150.0, 160.0, 140.0, 400.0, 150.0].iter().enumerate().map(|(i, &ms)| frame(i as u64, ms)).collect();
        let out = lines(&frames, 150_000.0, 1.0);
        assert_eq!(out.len(), 3, "{out:#?}");
        assert!(out[0].starts_with("frame times: 5 frames in 1.0 s: shortest 140 ms, median 150, longest 400; 1 long (over 225 ms"), "{}", out[0]);
        assert!(out[0].ends_with("each: 150 160 140 400 150"), "{}", out[0]);
        // The usual frame is the mean of the four that are not long.
        assert!(out[1].starts_with("usual frame (the mean of 4 not long): 150 ms |"), "{}", out[1]);
        assert!(out[1].contains("in the present call 15.0 "), "{}", out[1]);
        assert!(out[1].contains(" 150 uploads"), "{}", out[1]);
        assert!(out[2].starts_with("long frame 3 at 3.0 s: 400 ms |"), "{}", out[2]);
        assert!(out[2].contains("in the present call 40.0 "), "{}", out[2]);
        assert!(out[2].contains(" 400 uploads"), "{}", out[2]);
    }

    #[test]
    fn long_is_half_as_long_again_and_at_least_40_ms_more() {
        assert_eq!(long_over(150_000.0), 225_000.0);
        assert_eq!(long_over(30_000.0), 70_000.0);
    }

    #[test]
    fn more_long_frames_than_are_listed_are_counted() {
        let mut frames: Vec<Frame> = (0..12).map(|i| frame(i, 500.0)).collect();
        frames.push(frame(12, 100.0));
        let out = lines(&frames, 100_000.0, 5.0);
        assert_eq!(out.iter().filter(|l| l.starts_with("long frame ")).count(), LONG_MOST);
        assert!(out.last().unwrap().starts_with("long frames: 4 more"), "{out:#?}");
    }

    #[test]
    fn totals_and_a_threads_own_counts_add_up() {
        let before = TOTAL[T::DiskReads as usize].load(Relaxed);
        add(T::DiskReads, 3);
        sub(T::DiskReads, 1);
        assert_eq!(TOTAL[T::DiskReads as usize].load(Relaxed) - before, 2);
        here(H::PaceUs, 5);
        here(H::PaceUs, 6);
        assert_eq!(HERE.with(|c| c.get())[H::PaceUs as usize], 11);
    }

    #[test]
    fn bench_summary_computes_fps_percentiles_and_drops() {
        let mut f0 = frame(1, 50.0);
        f0.t[T::Submissions as usize] = 10.0;
        f0.t[T::DroppedDraws as usize] = 2.0;
        f0.s[S_FREE_MB] = 12_000.0;
        let mut f1 = frame(2, 100.0);
        f1.t[T::Submissions as usize] = 12.0;
        f1.t[T::RefusedTables as usize] = 1.0;
        f1.s[S_FREE_MB] = 11_500.0;
        let mut f2 = frame(3, 150.0);
        f2.t[T::Submissions as usize] = 9.0;
        f2.s[S_FREE_MB] = 11_800.0;
        let json = bench_summary_json("test", false, 1.0, 0.3, &[f0, f1, f2], 4);
        assert!(json.contains("\"avg_world_fps\":10.000"), "{json}");
        assert!(json.contains("\"p50_ms\":100.000"), "{json}");
        assert!(json.contains("\"p95_ms\":150.000"), "{json}");
        assert!(json.contains("\"dropped_draws\":2"), "{json}");
        assert!(json.contains("\"refused_tables\":1"), "{json}");
        assert!(json.contains("\"min_free_mb\":11500"), "{json}");
    }

    #[test]
    fn wait_world_secs_gates_measurement_readiness() {
        assert_eq!(parse_wait_world_secs(None), 0.0);
        assert_eq!(parse_wait_world_secs(Some("-5")), 0.0);
        assert_eq!(parse_wait_world_secs(Some("nan")), 0.0);
        assert_eq!(parse_wait_world_secs(Some("12.5")), 12.5);

        let t0 = std::time::Instant::now();
        let mut state = BenchState::new(1);
        assert!(!state.ready_to_measure_at(5.0, t0));
        state.first_world_at = Some(t0);
        assert!(!state.ready_to_measure_at(5.0, t0 + std::time::Duration::from_secs(6)));
        state.warmup_left = 0;
        assert!(!state.ready_to_measure_at(5.0, t0 + std::time::Duration::from_secs(4)));
        assert!(state.ready_to_measure_at(5.0, t0 + std::time::Duration::from_secs(5)));
    }
}
