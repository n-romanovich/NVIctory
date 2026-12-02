//! What the title asks its ray-tracing structure builder for, counted
//! (`VICTORY_BVH_WATCH=1`, off without it; VIctory-Neo).
//!
//! The title does not use a ray-tracing API for its rays, but it does
//! describe what it wants built in Direct3D 12's own terms: its
//! `XboxBvhBuilder.dll` exports a class whose methods take
//! `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS` and descriptions
//! around it (`GetRaytracingAccelerationStructurePrebuildInfo`,
//! `BuildRaytracingAccelerationStructureBatched2X`,
//! `RehydrateRaytracingAccelerationStructureBatched2X`,
//! `CopyRaytracingAccelerationStructure`). So the geometry behind every
//! structure is named at that boundary: vertex and index buffers by address,
//! counts, formats, instance lists.
//!
//! This module only watches: the title's imports of those four go through
//! functions here that count and then call the title's own. Every few seconds
//! of calls a line says how many structures of each kind were asked for and
//! how large (geometries, triangles, instances), which is what a builder of
//! our own, or the host's ray tracing, would have to take on. Nothing is
//! changed in what the title's builder does.

use std::ffi::c_void;
use std::sync::Mutex;
use std::sync::atomic::{AtomicUsize, Ordering::Relaxed};

use victory_loader::{ImportResolver, Provenance, Resolution};
use victory_pe::ImportSymbol;

const DLL: &str = "XboxBvhBuilder.dll";
/// The starts of the decorated names watched (the rest is their argument types).
const NAMES: [&str; 4] = [
    "?GetRaytracingAccelerationStructurePrebuildInfo@XboxBvhBuilder@@",
    "?BuildRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
    "?RehydrateRaytracingAccelerationStructureBatched2X@XboxBvhBuilder@@",
    "?CopyRaytracingAccelerationStructure@XboxBvhBuilder@@",
];
static ORIGINALS: [AtomicUsize; 4] = [const { AtomicUsize::new(0) }; 4];

fn on() -> bool {
    static ON: std::sync::OnceLock<bool> = std::sync::OnceLock::new();
    *ON.get_or_init(|| std::env::var_os("VICTORY_BVH_WATCH").is_some_and(|v| v == "1"))
}

/// Binds the title's imports of the builder's four entry points to the
/// counting functions here (with `VICTORY_BVH_WATCH=1`), keeping what `inner`
/// binds them to for those to call; otherwise binds as `inner` does.
pub struct Interpose<'a> {
    pub inner: &'a dyn ImportResolver,
}

impl ImportResolver for Interpose<'_> {
    fn resolve(&self, dll: &str, symbol: &ImportSymbol) -> Resolution {
        let found = self.inner.resolve(dll, symbol);
        if !on() || !dll.eq_ignore_ascii_case(DLL) {
            return found;
        }
        match (&found, symbol) {
            (&Resolution::Found { address, .. }, ImportSymbol::Name { name, .. }) => {
                let Some(i) = NAMES.iter().position(|n| name.starts_with(n)) else {
                    return found;
                };
                ORIGINALS[i].store(address, Relaxed);
                let ours = [
                    prebuild_info as *const () as usize,
                    build_batched as *const () as usize,
                    rehydrate_batched as *const () as usize,
                    copy as *const () as usize,
                ][i];
                tracing::info!(name, "ray-tracing structure builder: the title's import is counted (VICTORY_BVH_WATCH=1)");
                Resolution::Found { address: ours, provenance: Provenance::Hle }
            }
            _ => found,
        }
    }
}

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_INPUTS`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Inputs {
    /// 0 top level (instances), 1 bottom level (geometry).
    kind: u32,
    flags: u32,
    descs: u32,
    /// 0 an array, 1 an array of pointers.
    layout: u32,
    /// Instances: an address of the title's graphics memory. Geometry: a
    /// pointer of the process.
    at: u64,
}
const _: () = assert!(size_of::<Inputs>() == 24);

/// `D3D12_BUILD_RAYTRACING_ACCELERATION_STRUCTURE_DESC`.
#[repr(C)]
#[derive(Clone, Copy)]
struct Build {
    dest: u64,
    inputs: Inputs,
    source: u64,
    scratch: u64,
}
const _: () = assert!(size_of::<Build>() == 48);

/// `D3D12_RAYTRACING_GEOMETRY_DESC`, as triangles.
#[repr(C)]
#[derive(Clone, Copy)]
struct Geometry {
    /// 0 triangles, 1 boxes of a procedural primitive.
    kind: u32,
    flags: u32,
    transform: u64,
    index_format: u32,
    vertex_format: u32,
    indices: u32,
    vertices: u32,
    index_buffer: u64,
    vertex_buffer: u64,
    vertex_stride: u64,
}
const _: () = assert!(size_of::<Geometry>() == 56);

/// `PERFORM_UPDATE`: a refit of a structure built before.
const UPDATE: u32 = 0x20;
/// Bytes of one element of a batched build (see [`build_batched`]).
const BATCHED_ELEMENT: usize = 80;

#[link(name = "kernel32")]
unsafe extern "system" {
    fn GetCurrentProcess() -> *mut c_void;
    fn ReadProcessMemory(process: *mut c_void, at: *const c_void, to: *mut c_void, size: usize, read: *mut usize) -> i32;
}

/// A `T` read from the process's own memory at `at`, if it is all readable
/// (the descriptions are the title's: nothing here may fault on them).
/// Also the native mouse hook's reads of the title's objects (`mousehook`).
pub(crate) fn read<T: Copy>(at: usize) -> Option<T> {
    if at == 0 {
        return None;
    }
    let mut value = std::mem::MaybeUninit::<T>::uninit();
    let mut done = 0usize;
    // SAFETY: the system copies only what is readable and says how much.
    let ok = unsafe { ReadProcessMemory(GetCurrentProcess(), at as *const c_void, value.as_mut_ptr().cast(), size_of::<T>(), &mut done) };
    // SAFETY: all of it was written.
    (ok != 0 && done == size_of::<T>()).then(|| unsafe { value.assume_init() })
}

#[derive(Default)]
struct Counts {
    /// Calls of each of the four.
    calls: [u64; 4],
    /// Bottom level structures: asked, of them refits, their geometries and triangles.
    bottom: u64,
    bottom_refit: u64,
    geometries: u64,
    triangles: u64,
    /// The largest single bottom level structure, in triangles.
    largest: u64,
    /// Geometries that are not triangle lists (procedural boxes).
    boxes: u64,
    /// Top level structures: asked, of them refits, their instances.
    top: u64,
    top_refit: u64,
    instances: u64,
    /// Elements in batched builds whose description did not read as one.
    unread: u64,
    /// Sizes asked for (no build): bottom level structures and their triangles, top level ones and their instances.
    sized_bottom: u64,
    sized_triangles: u64,
    sized_top: u64,
    sized_instances: u64,
    /// Structures in rehydrations (the shipped ones unpacked) and copies.
    rehydrated: u64,
    since: Option<std::time::Instant>,
    lines: u32,
}

static COUNTS: Mutex<Option<Counts>> = Mutex::new(None);

/// One structure's inputs, measured.
struct Measured {
    top: bool,
    refit: bool,
    descs: u64,
    triangles: u64,
    boxes: u64,
}

/// What one structure's inputs ask for; `None` if they do not read as inputs.
fn measure(i: &Inputs) -> Option<Measured> {
    if i.kind > 1 || i.layout > 1 || i.descs > 1 << 22 {
        return None;
    }
    let refit = i.flags & UPDATE != 0;
    if i.kind == 0 {
        return Some(Measured { top: true, refit, descs: u64::from(i.descs), triangles: 0, boxes: 0 });
    }
    let (mut triangles, mut boxes) = (0u64, 0u64);
    for n in 0..i.descs as usize {
        let at = if i.layout == 0 {
            i.at as usize + n * size_of::<Geometry>()
        } else {
            read::<usize>(i.at as usize + n * size_of::<usize>()).unwrap_or(0)
        };
        let Some(g) = read::<Geometry>(at) else { break };
        if g.kind != 0 {
            boxes += 1;
        } else if g.index_format != 0 && g.index_buffer != 0 {
            triangles += u64::from(g.indices / 3);
        } else {
            triangles += u64::from(g.vertices / 3);
        }
    }
    Some(Measured { top: false, refit, descs: u64::from(i.descs), triangles, boxes })
}

/// Counts one structure that is built; false if its inputs do not read as inputs.
fn tally(c: &mut Counts, i: &Inputs) -> bool {
    let Some(m) = measure(i) else { return false };
    if m.top {
        c.top += 1;
        c.top_refit += u64::from(m.refit);
        c.instances += m.descs;
    } else {
        c.bottom += 1;
        c.bottom_refit += u64::from(m.refit);
        c.geometries += m.descs;
        c.triangles += m.triangles;
        c.boxes += m.boxes;
        c.largest = c.largest.max(m.triangles);
    }
    true
}

/// After a call: every five seconds a line of what was asked since the last.
fn counted(f: impl FnOnce(&mut Counts)) {
    let mut guard = COUNTS.lock().unwrap_or_else(|e| e.into_inner());
    let c = guard.get_or_insert_with(Counts::default);
    f(c);
    let since = *c.since.get_or_insert_with(std::time::Instant::now);
    let secs = since.elapsed().as_secs_f64();
    if secs < 5.0 {
        return;
    }
    let lines = c.lines + 1;
    let per = |n: u64| n as f64 / secs;
    tracing::info!(
        "ray-tracing structures the title asked its builder for, per second over {secs:.1} s (VICTORY_BVH_WATCH): \
         sizes asked {:.0}, batched builds {:.0} calls, rehydrations {:.0} calls ({:.0} structures), copies {:.0}; \
         bottom level {:.0} ({:.0} of them refits) of {:.0} geometries and {:.0} triangles (the largest one {} triangles, {:.0} box geometries); \
         top level {:.0} ({:.0} refits) of {:.0} instances; {:.0} batched elements did not read as a description;          sizes were asked for {:.0} bottom level structures of {:.0} triangles and {:.0} top level ones of {:.0} instances",
        per(c.calls[0]),
        per(c.calls[1]),
        per(c.calls[2]),
        per(c.rehydrated),
        per(c.calls[3]),
        per(c.bottom),
        per(c.bottom_refit),
        per(c.geometries),
        per(c.triangles),
        c.largest,
        per(c.boxes),
        per(c.top),
        per(c.top_refit),
        per(c.instances),
        per(c.unread),
        per(c.sized_bottom),
        per(c.sized_triangles),
        per(c.sized_top),
        per(c.sized_instances),
    );
    *c = Counts { lines, ..Counts::default() };
}

fn original(i: usize) -> Option<*const ()> {
    let address = ORIGINALS[i].load(Relaxed);
    (address != 0).then_some(address as *const ())
}

type PrebuildInfo = unsafe extern "C" fn(*mut c_void, *const Inputs, *const c_void, *mut c_void);
type Batched = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const c_void);
type Rehydrate = unsafe extern "C" fn(*mut c_void, *mut c_void, u32, *const Build, *const u64) -> i32;
type CopyFn = unsafe extern "C" fn(*mut c_void, *mut c_void, u64, u64, u32);

/// `XboxBvhBuilder::GetRaytracingAccelerationStructurePrebuildInfo(inputs, stream, info)`.
/// Sizes are asked without building: counted apart from what is built.
extern "C" fn prebuild_info(this: *mut c_void, inputs: *const Inputs, stream: *const c_void, info: *mut c_void) {
    let measured = read::<Inputs>(inputs as usize).and_then(|i| measure(&i));
    counted(|c| {
        c.calls[0] += 1;
        match measured {
            Some(m) if m.top => {
                c.sized_top += 1;
                c.sized_instances += m.descs;
            }
            Some(m) => {
                c.sized_bottom += 1;
                c.sized_triangles += m.triangles;
            }
            None => {}
        }
    });
    if let Some(f) = original(0) {
        // SAFETY: the title's own function, with its arguments.
        unsafe { std::mem::transmute::<*const (), PrebuildInfo>(f)(this, inputs, stream, info) }
    }
}

/// `XboxBvhBuilder::BuildRaytracingAccelerationStructureBatched2X(list, count, descs)`.
/// The element is an Xbox structure whose layout is not public. As the title
/// fills it (the first calls' words, run w15b_cell) it is ten 64-bit words:
/// the build's description (destination, inputs, source, scratch: six words),
/// a count of post-build descriptions with a pointer to them, and two words
/// that were zero. Each element's inputs are checked as they are read; the
/// first calls are still written out as words.
extern "C" fn build_batched(this: *mut c_void, list: *mut c_void, count: u32, descs: *const c_void) {
    static SHOWN: AtomicUsize = AtomicUsize::new(0);
    if count != 0 && SHOWN.fetch_add(1, Relaxed) < 6 {
        let words: Vec<String> = (0..40)
            .map_while(|n| read::<u64>(descs as usize + n * 8))
            .map(|w| format!("{w:x}"))
            .collect();
        tracing::info!(count, words = words.join(" "), "ray-tracing structure builder: a batched build's descriptions, as 64-bit words");
    }
    counted(|c| {
        c.calls[1] += 1;
        for n in 0..count as usize {
            match read::<Build>(descs as usize + n * BATCHED_ELEMENT) {
                Some(b) if tally(c, &b.inputs) => {}
                _ => c.unread += 1,
            }
        }
    });
    if let Some(f) = original(1) {
        // SAFETY: the title's own function, with its arguments.
        unsafe { std::mem::transmute::<*const (), Batched>(f)(this, list, count, descs) }
    }
}

/// `XboxBvhBuilder::RehydrateRaytracingAccelerationStructureBatched2X(list, count, descs, sizes)`:
/// the structures the title ships built, unpacked into memory.
extern "C" fn rehydrate_batched(this: *mut c_void, list: *mut c_void, count: u32, descs: *const Build, sizes: *const u64) -> i32 {
    counted(|c| {
        c.calls[2] += 1;
        c.rehydrated += u64::from(count);
    });
    match original(2) {
        // SAFETY: the title's own function, with its arguments.
        Some(f) => unsafe { std::mem::transmute::<*const (), Rehydrate>(f)(this, list, count, descs, sizes) },
        None => 0,
    }
}

/// `XboxBvhBuilder::CopyRaytracingAccelerationStructure(list, dest, source, mode)`.
extern "C" fn copy(this: *mut c_void, list: *mut c_void, dest: u64, source: u64, mode: u32) {
    counted(|c| c.calls[3] += 1);
    if let Some(f) = original(3) {
        // SAFETY: the title's own function, with its arguments.
        unsafe { std::mem::transmute::<*const (), CopyFn>(f)(this, list, dest, source, mode) }
    }
}
