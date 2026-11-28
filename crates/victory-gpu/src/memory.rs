//! Title memory by address, for translated shaders that read and write
//! through raw 40-bit addresses (`victory_shader::emit::SLOT_MEMORY`: the
//! console's ray-tracing structure builder and the programs that walk its
//! structures; the structures themselves lie in plain title memory, outside
//! buffer objects).
//!
//! Architecture:
//! - **Title buffer pages**: a 64 KiB page wholly inside a title buffer maps to
//!   that buffer's [`Shadow`] copy so root views and raw addresses alias the
//!   exact same GPU bytes.
//! - **VRAM Arenas**: pages outside title buffers live in dedicated 64 MiB
//!   device-local (`D3D12_HEAP_TYPE_DEFAULT`) UAV arenas, NOT 4 MiB title-RAM
//!   shadow windows. Initial bytes and CPU write-watched changes upload via
//!   `CopyBufferRegion` + deferred submission fills (`HostList::defer_fill`),
//!   while GPU-built/unpacked BVH structures remain resident in VRAM without
//!   ever being overwritten by stale title memory or copied back into live
//!   title objects.
//! - **ReBAR Directory**: the 16 MiB page directory uses `gpu_upload_buffer`
//!   (VRAM-resident on ReBAR GPUs, falling back to `shared_buffer`) with a CPU
//!   mirror so the host never reads back write-combined VRAM.
//! - **Bounded Writeback**: only small title buffers (`<= 256 KiB`) explicitly
//!   bound as written root UAVs by the builder (e.g. compacted size queries)
//!   are copied back to title memory via `gpu_writes`.
//! - **Bounded Faults**: fault-allocated arena pages are capped at `FAULT_MB`
//!   (512 MiB) with FIFO eviction (`FAULT_YOUNG = 128` frames) and at most
//!   `FAULTS_PER_FRAME` (128) new fault pages per frame.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex};

use victory_shader::emit::{MEMORY_FAULTS, MEMORY_PAGES};
use windows::Win32::Graphics::Direct3D12::*;

use crate::descriptor::host::HostHeap;
use crate::host::{HostList, host};
use crate::shadow::Shadow;

/// Initial reserved slot count for the raw-memory descriptor run (one null slot + copies).
const FIRST_RAW_PAGE_SLOTS: u32 = 1024;
/// A directory page (64 KiB).
const PAGE: u64 = 1 << 16;
/// Size of one device-local VRAM arena (64 MiB = 1,024 pages).
const ARENA: u64 = 64 << 20;
/// Maximum arena pages held in total (2 GiB cap so RT arenas do not starve textures).
const MOST_PAGES: usize = (2usize << 30) / PAGE as usize;
/// Maximum arena pages held purely from shader faults (768 MiB).
const FAULT_MB: usize = 768;
const FAULT_PAGES: usize = (FAULT_MB << 20) / PAGE as usize;
/// Minimum age in frames before a fault-held arena page can be evicted.
const FAULT_YOUNG: u64 = 32;
/// Maximum fault pages materialized per frame (128 MiB so cutscene cuts resolve in 1 frame).
const FAULTS_PER_FRAME: usize = 2048;
/// Largest title buffer whose builder UAV writes are copied back to title RAM.
const BACK_MAX: u64 = 256 << 10;
/// Largest packed ("dehydrated") BVH structure recognized by header.
const PACKED_MAX: u64 = 64 << 20;
/// Bytes around a builder read view / written view outside buffers made ready.
const VIEW_SPAN: u64 = 256 << 10;
const BUILT_SPAN: u64 = 4 << 20;
/// Minimum free arena pages kept ready for builder dispatches (16 MiB).
const SPARE_PAGES: usize = 256;

/// A numbered backing copy exposed in the raw-memory descriptor run.
enum CopySlot {
    /// A title buffer's shadow copy.
    Shadow(Arc<Shadow>),
    /// A 64 MiB device-local VRAM arena for raw-address pages outside buffers.
    Arena(ID3D12Resource),
}

impl CopySlot {
    fn resource(&self) -> &ID3D12Resource {
        match self {
            CopySlot::Shadow(s) => &s.buffer,
            CopySlot::Arena(r) => r,
        }
    }

    fn byte_len(&self) -> u64 {
        match self {
            CopySlot::Shadow(s) => s.span().1,
            CopySlot::Arena(_) => ARENA,
        }
    }
}

/// Metadata for a 64 KiB title page mapped into a VRAM arena.
struct HeldPage {
    /// Index in `Memory::copies` (an `Arena`).
    copy: usize,
    /// Byte offset inside that arena (multiple of `PAGE`).
    offset: u64,
    /// Write-watch asking number when last uploaded (0: never uploaded yet).
    taken: u64,
    /// Last frame checked against `watch::writes`.
    looked: u64,
    /// Frame when this page was placed.
    born: u64,
    /// Unique holding serial (distinguishes re-mapped pages in FIFO queues).
    serial: u64,
    /// True if placed solely from a shader fault (eligible for FIFO eviction).
    from_fault: bool,
    /// True if queued to be uploaded on the next command list submission.
    dirty: bool,
}

/// A packed ("dehydrated") bottom-level structure seen at a builder root view.
struct PackedStruct {
    frame: u64,
    header: u64,
}

struct Memory {
    /// Directory buffer, write-combined GPU mapping, GPU virtual address, and
    /// CPU mirror (`MEMORY_PAGES * 2` dwords) so we never read back VRAM.
    directory: (ID3D12Resource, *mut u32, u64),
    dir_cpu: Vec<u32>,
    /// Fault buffer, CPU mapping, GPU virtual address.
    faults: (ID3D12Resource, *mut u32, u64),
    /// Copy `n` (1-based in directory) is `copies[n - 1]`.
    copies: Vec<CopySlot>,
    /// Title buffer shadow ID -> 0-based index in `copies`.
    numbers: HashMap<u64, usize>,
    /// Title page -> arena holding metadata.
    pages: HashMap<u64, HeldPage>,
    /// Free arena slots: `(copy_index, byte_offset)`.
    free: Vec<(usize, u64)>,
    /// FIFO queue of fault-allocated arena pages: `(title_page, serial)`.
    fault_order: VecDeque<(u64, u64)>,
    fault_held: usize,
    holdings: u64,
    /// Packed BVH structures seen at builder views.
    packed: HashMap<u64, PackedStruct>,
    /// Per host view heap (by address): `(first_slot, reserved_slots, populated_copies)`.
    heaps: HashMap<usize, (u32, u32, u32)>,
    /// Last frame faults were drained.
    frame: u64,
    /// Fault pages materialized in the current frame (bounded by `FAULTS_PER_FRAME`).
    frame_faults_made: usize,
    /// Pages refused this frame (not committed title memory).
    refused: HashSet<u64>,
    /// Number of arenas allocated.
    arenas: usize,
    /// Last periodic telemetry report time.
    last_report: std::time::Instant,
    report_faults: u64,
    report_uploads: u64,
    report_evicts: u64,
    report_backs: u64,
}

// SAFETY: the mappings belong to D3D12 buffers owned by `Memory`; all access is
// serialized under `MEMORY`.
unsafe impl Send for Memory {}

static MEMORY: Mutex<Option<Memory>> = Mutex::new(None);

/// What a draw or dispatch binds.
pub(crate) struct Ready {
    pub(crate) directory: u64,
    pub(crate) faults: u64,
    /// The view heap slot of the null view; copy `n`'s view is `n` further.
    pub(crate) base: u32,
    /// Last copy number prepared for this bind.
    pub(crate) count: u32,
}

impl Memory {
    fn new() -> Option<Memory> {
        let host = host()?;
        let dir_dwords = MEMORY_PAGES as usize * 2;
        let dir_bytes = (dir_dwords * 4) as u64;
        // Prefer ReBAR VRAM (`gpu_upload_buffer`) so ray-walker directory reads
        // stay in local VRAM instead of crossing PCIe; fall back to shared.
        let (dir_buf, dir_ptr, dir_kind) = match host.gpu_upload_buffer(dir_bytes) {
            Some((b, p)) => (b, p, "VRAM (ReBAR)"),
            None => {
                let (b, p) = host.shared_buffer(dir_bytes)?;
                (b, p, "shared")
            }
        };
        crate::host::name(&dir_buf, || "title memory by address: directory".into());
        // SAFETY: fresh mapping of `dir_bytes`.
        unsafe { std::ptr::write_bytes(dir_ptr, 0, dir_bytes as usize) };
        // SAFETY: live buffer.
        let dir_gpu = unsafe { dir_buf.GetGPUVirtualAddress() };

        let fault_bytes = u64::from(MEMORY_FAULTS) * 4;
        let (fault_buf, fault_ptr) = host.shared_buffer(fault_bytes)?;
        crate::host::name(&fault_buf, || "title memory by address: faults".into());
        // SAFETY: fresh mapping of `fault_bytes`.
        unsafe { std::ptr::write_bytes(fault_ptr, 0, fault_bytes as usize) };
        // SAFETY: live buffer.
        let fault_gpu = unsafe { fault_buf.GetGPUVirtualAddress() };

        tracing::info!(
            directory = dir_kind,
            "title memory by address: VRAM arena allocator active (64 MiB arenas, 512 MiB fault budget)"
        );
        Some(Memory {
            directory: (dir_buf, dir_ptr.cast::<u32>(), dir_gpu),
            dir_cpu: vec![0u32; dir_dwords],
            faults: (fault_buf, fault_ptr.cast::<u32>(), fault_gpu),
            copies: Vec::new(),
            numbers: HashMap::new(),
            pages: HashMap::new(),
            free: Vec::new(),
            fault_order: VecDeque::new(),
            fault_held: 0,
            holdings: 0,
            packed: HashMap::new(),
            heaps: HashMap::new(),
            frame: u64::MAX,
            frame_faults_made: 0,
            refused: HashSet::new(),
            arenas: 0,
            last_report: std::time::Instant::now(),
            report_faults: 0,
            report_uploads: 0,
            report_evicts: 0,
            report_backs: 0,
        })
    }

    #[inline]
    fn dir_copy(&self, page: u64) -> u32 {
        self.dir_cpu[page as usize * 2]
    }

    /// Writes `(copy_1based, offset)` to both the CPU mirror and GPU directory.
    /// Offset is written first so shaders observing a non-zero copy see its offset.
    #[inline]
    fn set_dir(&mut self, page: u64, copy_1based: u32, offset: u32) {
        let idx = page as usize * 2;
        self.dir_cpu[idx + 1] = offset;
        self.dir_cpu[idx] = copy_1based;
        // SAFETY: `page < MEMORY_PAGES` is checked by callers; directory mapping is valid.
        unsafe {
            let entry = self.directory.1.add(idx);
            entry.add(1).write_volatile(offset);
            entry.write_volatile(copy_1based);
        }
    }

    /// Allocates another 64 MiB device-local VRAM arena and adds its 1,024 pages
    /// to `self.free`. Reclaims aged fault pages first when GPU VRAM is above 92%.
    fn alloc_arena(&mut self) -> bool {
        if self.pages.len() + self.free.len() >= MOST_PAGES {
            let mut reclaimed = 0usize;
            while reclaimed < 256 && self.evict_fault_page() {
                reclaimed += 1;
            }
            return reclaimed > 0;
        }
        let Some(host) = host() else {
            return false;
        };
        if let Some([budget, used, ..]) = host.video_memory()
            && used.saturating_add(ARENA) > budget / 100 * 92
        {
            let mut reclaimed = 0usize;
            while reclaimed < 64 && self.evict_fault_page() {
                reclaimed += 1;
            }
            if reclaimed > 0 {
                return true;
            }
            if used.saturating_add(ARENA) > budget / 100 * 96 {
                return false;
            }
        }
        if u32::try_from(self.copies.len())
            .ok()
            .and_then(|c| c.checked_add(1))
            .is_none()
        {
            return false;
        }
        let Some(buf) = host.uav_buffer(ARENA) else {
            return false;
        };
        let arena_idx = self.arenas;
        crate::host::name(&buf, || format!("title memory by address: arena {arena_idx}"));
        let copy_idx = self.copies.len();
        self.copies.push(CopySlot::Arena(buf));
        self.arenas += 1;
        let pages_in_arena = (ARENA / PAGE) as usize;
        self.free.reserve(pages_in_arena);
        for i in (0..pages_in_arena).rev() {
            self.free.push((copy_idx, i as u64 * PAGE));
        }
        true
    }

    /// Evicts the oldest fault-held arena page if it is at least `FAULT_YOUNG`
    /// frames old.
    fn evict_fault_page(&mut self) -> bool {
        while let Some(&(page, serial)) = self.fault_order.front() {
            let Some(born) = self
                .pages
                .get(&page)
                .filter(|h| h.serial == serial && h.from_fault)
                .map(|h| h.born)
            else {
                self.fault_order.pop_front();
                continue;
            };
            if self.frame.wrapping_sub(born) < FAULT_YOUNG {
                return false;
            }
            self.fault_order.pop_front();
            if let Some(held) = self.pages.remove(&page) {
                self.fault_held = self.fault_held.saturating_sub(1);
                self.set_dir(page, 0, 0);
                self.free.push((held.copy, held.offset));
                self.report_evicts += 1;
                return true;
            }
        }
        false
    }

    /// Promotes a fault-held page to permanent if a command list explicitly names it.
    fn adopt(&mut self, page: u64) {
        if self.fault_held == 0 {
            return;
        }
        if let Some(held) = self.pages.get_mut(&page)
            && held.from_fault
        {
            held.from_fault = false;
            self.fault_held = self.fault_held.saturating_sub(1);
        }
    }

    /// Maps `page` (64 KiB index) either to its containing title buffer's shadow
    /// or to a 64 KiB slot in a VRAM arena.
    fn map_page(&mut self, page: u64, from_fault: bool) -> bool {
        // Below 4 GiB is never valid raw-address GPU memory; last entry stays null.
        if page < 0x1_0000 || page >= u64::from(MEMORY_PAGES) - 1 {
            return false;
        }
        if self.dir_copy(page) != 0 {
            if !from_fault {
                self.adopt(page);
            }
            return true;
        }
        if self.refused.contains(&page) {
            return false;
        }
        let start = page * PAGE;
        if !crate::texture::committed(start as *const u8, PAGE as usize) {
            self.refused.insert(page);
            return false;
        }
        // 1. If the page lies wholly inside an existing title buffer, reuse its shadow
        //    so root views and raw-address accesses see the exact same GPU buffer.
        if crate::shadow::in_buffer(start, PAGE).is_some() {
            let whole = |s: &Arc<Shadow>| s.offset_in(start).is_some_and(|_| s.left(start) >= PAGE);
            if let Some(shadow) = crate::shadow::find(start, PAGE).filter(whole) {
                // SAFETY: live buffer.
                let flags = unsafe { shadow.buffer.GetDesc() }.Flags;
                if flags.0 & D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS.0 != 0 {
                    let n = match self.numbers.get(&shadow.id()).copied() {
                        Some(n) => n,
                        None => {
                            if u32::try_from(self.copies.len())
                                .ok()
                                .and_then(|c| c.checked_add(1))
                                .is_none()
                            {
                                return false;
                            }
                            let n = self.copies.len();
                            self.numbers.insert(shadow.id(), n);
                            self.copies.push(CopySlot::Shadow(shadow.clone()));
                            let (first, len) = shadow.span();
                            let mut at = first.next_multiple_of(PAGE);
                            while at + PAGE <= first + len
                                && at / PAGE < u64::from(MEMORY_PAGES) - 1
                            {
                                let p = at / PAGE;
                                if self.dir_copy(p) == 0 {
                                    self.set_dir(p, n as u32 + 1, (at - first) as u32);
                                }
                                at += PAGE;
                            }
                            n
                        }
                    };
                    if self.dir_copy(page) == 0 {
                        let off = shadow.offset_in(start).unwrap_or(0);
                        self.set_dir(page, n as u32 + 1, off as u32);
                    }
                    return true;
                }
            }
        }
        // 2. Otherwise, place the page in a 64 KiB slot of a VRAM arena.
        if from_fault && self.fault_held >= FAULT_PAGES && !self.evict_fault_page() {
            return false;
        }
        if self.free.is_empty() && !self.alloc_arena() {
            return false;
        }
        let Some((copy, offset)) = self.free.pop() else {
            return false;
        };
        self.holdings += 1;
        let serial = self.holdings;
        self.pages.insert(
            page,
            HeldPage {
                copy,
                offset,
                taken: 0,
                looked: u64::MAX,
                born: self.frame,
                serial,
                from_fault,
                dirty: true,
            },
        );
        if from_fault {
            self.fault_order.push_back((page, serial));
            self.fault_held += 1;
        }
        self.set_dir(page, copy as u32 + 1, offset as u32);
        true
    }

    /// Maps `[address, address + len)` up to the first uncommitted page and
    /// checks write-watch dirty state for any arena pages in that range.
    fn map_range(&mut self, address: u64, len: u64, force_upload: bool) {
        let first = address / PAGE;
        let last = address.saturating_add(len.max(1) - 1) / PAGE;
        let mut end = first;
        while end <= last && self.map_page(end, false) {
            end += 1;
        }
        self.check_writes(first, end, force_upload);
    }

    /// Marks arena pages in `[first, end)` dirty if they have never been
    /// uploaded, `force` is true, or `watch::writes` reports a CPU write since
    /// `held.taken`. Unwritten arena pages are NEVER overwritten so GPU-built
    /// BVH structures stay intact in VRAM.
    fn check_writes(&mut self, first: u64, end: u64, force: bool) {
        if first >= end {
            return;
        }
        let frame = self.frame;
        let need_check = (first..end).any(|p| {
            self.pages
                .get(&p)
                .is_some_and(|h| force || h.taken == 0 || h.looked != frame)
        });
        if !need_check {
            return;
        }
        let answer = crate::watch::writes((first * PAGE) as usize, (end * PAGE) as usize, true);
        let now = answer.as_ref().map_or(1, |a| a.0).max(1);
        for page in first..end {
            let Some(held) = self.pages.get_mut(&page) else {
                continue;
            };
            if !force && held.taken != 0 && held.looked == frame {
                continue;
            }
            held.looked = frame;
            let wrote = answer.as_ref().map(|(_, w)| {
                w.binary_search_by_key(&(page as usize), |w| w.0)
                    .map_or(0, |i| w[i].1)
            });
            let stale = force || held.taken == 0 || wrote.is_none_or(|w| w > held.taken);
            if stale {
                held.taken = now;
                held.dirty = true;
            }
        }
    }

    /// Drains shader fault notes (bounded to `FAULTS_PER_FRAME` per frame).
    /// Pre-maps the aligned 256 KiB (4-page) block around each faulted page so
    /// contiguous BVH/BLAS and geometry buffers resolve in 1 frame instead of 4.
    fn take_faults(&mut self) {
        if self.frame_faults_made >= FAULTS_PER_FRAME {
            return;
        }
        let mut raw = Vec::new();
        for i in 1..MEMORY_FAULTS as usize {
            // SAFETY: inside fault buffer mapping.
            let at = unsafe { self.faults.1.add(i) };
            let page = unsafe { at.read_volatile() };
            if page != 0 {
                raw.push(u64::from(page));
                unsafe { at.write_volatile(0) };
            }
        }
        if raw.is_empty() {
            return;
        }
        raw.sort_unstable();
        raw.dedup();
        self.report_faults += raw.len() as u64;
        for page in raw {
            if self.frame_faults_made >= FAULTS_PER_FRAME {
                break;
            }
            if page < 0x1_0000 {
                continue;
            }
            let block = page & !1;
            for p in block..block + 2 {
                if self.frame_faults_made >= FAULTS_PER_FRAME {
                    break;
                }
                if p >= u64::from(MEMORY_PAGES) - 1 || self.dir_copy(p) != 0 {
                    continue;
                }
                if self.map_page(p, true) {
                    self.frame_faults_made += 1;
                    self.check_writes(p, p + 1, true);
                }
            }
        }
    }

    /// Flushes all dirty arena pages into `list` via batched `CopyBufferRegion`
    /// + `HostList::defer_fill` (so title memory is copied at submission time).
    fn flush_dirty_arenas(&mut self, list: &HostList) {
        let mut by_arena: HashMap<usize, Vec<(u64, u64)>> = HashMap::new();
        for (&page, held) in &mut self.pages {
            if held.dirty {
                held.dirty = false;
                by_arena
                    .entry(held.copy)
                    .or_default()
                    .push((page, held.offset));
            }
        }
        if by_arena.is_empty() {
            return;
        }
        let Some(host) = host() else {
            return;
        };
        let raw = &list.list;
        for (copy_idx, mut uploads) in by_arena {
            let CopySlot::Arena(arena_buf) = &self.copies[copy_idx] else {
                continue;
            };
            uploads.sort_unstable_by_key(|&(_, off)| off);
            let total_bytes = uploads.len() as u64 * PAGE;
            let Some((upload_buf, upload_ptr)) = list.upload(host, total_bytes) else {
                // Re-mark dirty so a subsequent list retries.
                for (page, _) in uploads {
                    if let Some(h) = self.pages.get_mut(&page) {
                        h.dirty = true;
                    }
                }
                continue;
            };
            // First use of this arena in `list`: buffer starts in COMMON and
            // implicitly promotes to COPY_DEST. Subsequent uses in the same
            // list are already in UNORDERED_ACCESS and need an explicit barrier.
            let arena_key = usize::MAX - 0x1_0000 - copy_idx;
            if !list.first_use(arena_key) {
                let b = transition_barrier(
                    arena_buf,
                    D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
                    D3D12_RESOURCE_STATE_COPY_DEST,
                );
                // SAFETY: open list, live arena buffer.
                unsafe { raw.ResourceBarrier(&[b]) };
            }
            for (i, (page, arena_off)) in uploads.iter().enumerate() {
                let src_off = i as u64 * PAGE;
                // SAFETY: `upload_ptr` spans `total_bytes`.
                let dst = unsafe { upload_ptr.add(src_off as usize) };
                list.defer_fill(dst, (*page * PAGE) as *const u8, PAGE as usize);
                // SAFETY: open list, valid offsets inside upload and arena buffers.
                unsafe {
                    raw.CopyBufferRegion(arena_buf, *arena_off, &upload_buf, src_off, PAGE);
                }
            }
            let b = transition_barrier(
                arena_buf,
                D3D12_RESOURCE_STATE_COPY_DEST,
                D3D12_RESOURCE_STATE_UNORDERED_ACCESS,
            );
            // SAFETY: open list, live arena buffer.
            unsafe { raw.ResourceBarrier(&[b]) };
            list.keep(arena_buf);
            self.report_uploads += uploads.len() as u64;
        }
    }

    fn maybe_report(&mut self) {
        if self.last_report.elapsed().as_secs_f64() < 10.0 {
            return;
        }
        tracing::info!(
            arenas = self.arenas,
            arena_pages = self.pages.len(),
            arena_mb = (self.pages.len() as u64 * PAGE) >> 20,
            fault_pages = self.fault_held,
            copies = self.copies.len(),
            faults = self.report_faults,
            uploads = self.report_uploads,
            evicts = self.report_evicts,
            small_backs = self.report_backs,
            "title memory by address: arena status"
        );
        self.report_faults = 0;
        self.report_uploads = 0;
        self.report_evicts = 0;
        self.report_backs = 0;
        self.last_report = std::time::Instant::now();
    }
}

/// Checks if `[address, address + 8)` holds a packed ("dehydrated") BLAS header
/// (version 6 with marks `0x8100`) and returns `(unpacked_bytes, header)`.
fn packed_at(address: u64) -> Option<(u64, u64)> {
    if address & 0xFF != 0 || !crate::texture::committed(address as *const u8, 8) {
        return None;
    }
    let mut bytes = [0u8; 8];
    crate::host::copy_mapped(bytes.as_mut_ptr(), address as *const u8, 8, false);
    let header = u64::from_le_bytes(bytes);
    let (version, nodes) = (header as u32, header >> 32);
    let marks = version >> 16;
    let len = (nodes.saturating_add(1)).saturating_mul(64);
    (version & 0xFFFF == 6 && marks & 0x8100 == 0x8100 && nodes > 0 && len <= PACKED_MAX)
        .then_some((len, header))
}

fn transition_barrier(
    resource: &ID3D12Resource,
    before: D3D12_RESOURCE_STATES,
    after: D3D12_RESOURCE_STATES,
) -> D3D12_RESOURCE_BARRIER {
    D3D12_RESOURCE_BARRIER {
        Type: D3D12_RESOURCE_BARRIER_TYPE_TRANSITION,
        Flags: D3D12_RESOURCE_BARRIER_FLAG_NONE,
        Anonymous: D3D12_RESOURCE_BARRIER_0 {
            Transition: std::mem::ManuallyDrop::new(D3D12_RESOURCE_TRANSITION_BARRIER {
                // SAFETY: borrowed pointer, not ref-counted; caller keeps resource alive.
                pResource: unsafe { std::mem::transmute_copy(resource) },
                Subresource: D3D12_RESOURCE_BARRIER_ALL_SUBRESOURCES,
                StateBefore: before,
                StateAfter: after,
            }),
        },
    }
}

/// Before a draw or dispatch whose shader accesses title memory by raw 40-bit
/// address: prepares directory entries, VRAM arenas, descriptor slots, and
/// bounded writeback for small builder UAV buffers.
pub(crate) fn ready(
    list: &HostList,
    heap: &HostHeap,
    addresses: &[u64],
    written: &[u64],
    constants: &[u32],
    writes: bool,
) -> Option<Ready> {
    let mut guard = MEMORY.lock().unwrap_or_else(|e| e.into_inner());
    if guard.is_none() {
        *guard = Memory::new();
    }
    let m = guard.as_mut()?;
    let frame = crate::frame::current();
    if m.frame != frame {
        m.frame = frame;
        m.frame_faults_made = 0;
        m.refused.clear();
        m.maybe_report();
    }
    const FAULT_DRAIN: usize = usize::MAX - 0x6e;
    if list.first_use(FAULT_DRAIN) {
        m.take_faults();
    }
    if writes {
        while m.free.len() < SPARE_PAGES && m.alloc_arena() {}
    }
    let numbered = m.copies.len();
    let named = |kind: usize, at: u64| {
        list.first_use(usize::MAX - (kind << 26) - (at / PAGE) as usize)
    };

    // 1. Root constants that look like 40-bit title addresses (or 256-byte shifted
    //    addresses for the builder).
    for (i, &c) in constants.iter().enumerate() {
        if let Some(&high) = constants.get(i + 1)
            && (1..=0x1F).contains(&high)
            && c >= 0x1_0000
        {
            let at = u64::from(c) | (u64::from(high) << 32);
            if named(1, at) {
                m.map_range(at, PAGE, false);
            }
        }
        if writes && (0x0100_0000..0x2000_0000).contains(&c) {
            let at = u64::from(c) << 8;
            if named(1, at) {
                m.map_range(at, PAGE, false);
            }
        }
    }

    // 2. Root views: handle packed BLAS rehydration, builder written targets,
    //    and bounded writeback for small (`<= 256 KiB`) title buffers.
    for &at in addresses.iter().filter(|&&a| a >= 1 << 32) {
        let is_written = writes && written.contains(&at);
        if is_written
            && let Some((buf_start, buf_len)) = crate::shadow::in_buffer(at, 1)
            && buf_len <= BACK_MAX
            && list.first_use(usize::MAX - (5 << 33) - ((buf_start >> 2) & 0x7FFF_FFFF) as usize)
            && let Some(shadow) = crate::shadow::find(buf_start, buf_len)
        {
            shadow.refresh(list, buf_start, buf_len);
            shadow.gpu_writes(list, buf_start, buf_len);
            m.report_backs += 1;
        }
        if writes
            && crate::shadow::in_buffer(at, 1).is_none()
            && let Some((len, header)) = packed_at(at)
        {
            let force = match m.packed.get_mut(&at) {
                Some(known) if known.header == header && known.frame + 8 >= frame => {
                    known.frame = frame;
                    false
                }
                _ => {
                    m.packed.insert(at, PackedStruct { frame, header });
                    true
                }
            };
            m.map_range(at, len, force);
            continue;
        }
        if !named(2, at) {
            continue;
        }
        let span = if crate::shadow::in_buffer(at, 1).is_some() {
            PAGE
        } else if is_written {
            BUILT_SPAN
        } else if writes {
            VIEW_SPAN
        } else {
            PAGE
        };
        m.map_range(at, span, false);
    }

    // 3. Flush dirty arena pages to VRAM on `list` before the dispatch runs.
    m.flush_dirty_arenas(list);

    // 4. Populate raw UAV descriptors for all numbered copies in `heap`'s run.
    let key = std::ptr::from_ref(heap) as usize;
    let requested = u32::try_from(m.copies.len()).ok()?;
    let (base, slots, count, made) = plan_run(
        m.heaps.get(&key).copied(),
        requested,
        heap.dynamic_capacity(),
        |want| {
            let base = heap.dynamic(want)?;
            heap.null_raw_uav_at(base);
            Some(base)
        },
    )?;
    if count < requested {
        static WARN: std::sync::Once = std::sync::Once::new();
        WARN.call_once(|| {
            tracing::warn!(
                requested,
                count,
                "raw memory bindings are limited by the available descriptor heap"
            )
        });
    }
    for (n, copy) in m.copies[..count as usize].iter().enumerate().skip(made as usize) {
        heap.raw_uav_at(base + 1 + n as u32, copy.resource(), 0, copy.byte_len());
    }
    m.heaps.insert(key, (base, slots, made.max(count)));

    // 5. Refresh title-buffer shadow copies once per list (NEVER call
    //    `gpu_writes` globally — only bounded `<= 256 KiB` builder UAVs above).
    const READ: usize = usize::MAX - 0x6d;
    let first_read = list.first_use(READ);
    for (n, copy) in m.copies[..count as usize].iter().enumerate() {
        match copy {
            CopySlot::Shadow(shadow) => {
                if first_read || n >= numbered {
                    let (start, len) = shadow.span();
                    shadow.refresh(list, start, len);
                }
            }
            CopySlot::Arena(res) => {
                if first_read || n >= numbered {
                    list.keep(res);
                }
            }
        }
    }
    if first_read {
        list.keep(&m.directory.0);
        list.keep(&m.faults.0);
    }
    Some(Ready {
        directory: m.directory.2,
        faults: m.faults.2,
        base,
        count,
    })
}

/// Forgets the run of title-memory views kept for host view heap `heap`
/// when the title releases its heap.
pub(crate) fn forget_heap(heap: &HostHeap) {
    let key = std::ptr::from_ref(heap) as usize;
    if let Some(m) = MEMORY.lock().unwrap_or_else(|e| e.into_inner()).as_mut() {
        m.heaps.remove(&key);
    }
}

/// Whether a run of title-memory views is kept for the host view heap at
/// address `key` (tests).
#[cfg(test)]
pub(crate) fn has_run(key: usize) -> bool {
    MEMORY
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .as_ref()
        .is_some_and(|m| m.heaps.contains_key(&key))
}

/// Reserves or grows the raw-memory descriptor run geometrically so older
/// recorded command lists keep their original `(base, count)` until heap drop.
fn plan_run(
    current: Option<(u32, u32, u32)>,
    requested: u32,
    capacity: u32,
    mut reserve: impl FnMut(u32) -> Option<u32>,
) -> Option<(u32, u32, u32, u32)> {
    let needed = requested.saturating_add(1);
    let (mut base, mut slots, mut made) = current.unwrap_or((0, 0, 0));
    if (slots == 0 || needed > slots) && slots < capacity {
        let want = needed
            .checked_next_power_of_two()
            .unwrap_or(u32::MAX)
            .max(FIRST_RAW_PAGE_SLOTS)
            .min(capacity);
        let grown = reserve(want).map(|b| (b, want)).or_else(|| {
            let small = needed.min(FIRST_RAW_PAGE_SLOTS).min(capacity);
            if slots > 0 || small == 0 || small >= want {
                return None;
            }
            reserve(small).map(|b| (b, small))
        });
        if let Some((new_base, new_slots)) = grown {
            if slots > 0 {
                tracing::info!(
                    previous = slots,
                    slots = new_slots,
                    "grew raw memory descriptor run"
                );
            }
            (base, slots, made) = (new_base, new_slots, 0);
        }
    }
    if slots == 0 {
        return None;
    }
    let count = requested.min(slots - 1);
    Some((base, slots, count, made))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn raw_memory_runs_grow_geometrically_past_initial_1023_copies() {
        let mut cursor = 10u32;
        let cap = 8192u32;
        let mut alloc = |n: u32| {
            let b = cursor;
            cursor += n;
            Some(b)
        };
        let r1 = plan_run(None, 50, cap, &mut alloc).unwrap();
        assert_eq!(r1, (10, 1024, 50, 0));
        let r2 = plan_run(Some((10, 1024, 50)), 1023, cap, &mut alloc).unwrap();
        assert_eq!(r2, (10, 1024, 1023, 50));
        let r3 = plan_run(Some((10, 1024, 1023)), 1024, cap, &mut alloc).unwrap();
        assert_eq!(r3, (10 + 1024, 2048, 1024, 0));
        let r4 = plan_run(Some((10, 1024, 1023)), 1500, cap, |_| None).unwrap();
        assert_eq!(r4, (10, 1024, 1023, 1023));
    }
}
