//! Placed 64 KiB `DEFAULT` UAV buffer pool backed by 16 MiB heaps.
//!
//! Avoids thousands of WDDM `CreateCommittedResource` calls and per-buffer
//! `buffer_mapped` waits for small card-side shadow buffers (`MIN_KB=64`) and
//! `card_make_before` 16-byte-per-piece hash buffers while preserving exact
//! `D3D12_RESOURCE_DESC.Width`.

use super::*;
use std::collections::{BTreeMap, VecDeque};
use std::sync::Mutex;

/// Maximum buffer size served from this pool (matches shadow's 64 KiB rounding).
pub(crate) const SLOT_BYTES: u64 = 64 << 10;
const HEAP_SLOTS: usize = 256;
const HEAP_BYTES: u64 = SLOT_BYTES * HEAP_SLOTS as u64;
const MAX_FREE_SLOTS: usize = 8192;

struct Pool {
    heaps: Vec<ID3D12Heap>,
    next_slot: usize,
    free: BTreeMap<u64, VecDeque<ID3D12Resource>>,
    free_count: usize,
}

// SAFETY: D3D12 heaps and resources are free-threaded; pool state is serialized by `POOL`.
unsafe impl Send for Pool {}

static POOL: Mutex<Pool> = Mutex::new(Pool {
    heaps: Vec::new(),
    next_slot: HEAP_SLOTS,
    free: BTreeMap::new(),
    free_count: 0,
});

struct Recycled(ID3D12Resource);

impl Drop for Recycled {
    fn drop(&mut self) {
        recycle_now(self.0.clone());
    }
}

fn buffer_desc(width: u64) -> D3D12_RESOURCE_DESC {
    D3D12_RESOURCE_DESC {
        Dimension: D3D12_RESOURCE_DIMENSION_BUFFER,
        Width: width.max(1),
        Height: 1,
        DepthOrArraySize: 1,
        MipLevels: 1,
        SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
        Layout: D3D12_TEXTURE_LAYOUT_ROW_MAJOR,
        Flags: D3D12_RESOURCE_FLAG_ALLOW_UNORDERED_ACCESS,
        ..Default::default()
    }
}

/// Allocates a device-local UAV buffer of exact `size.max(1)` bytes (<= `SLOT_BYTES`)
/// from pooled 16 MiB heaps or the per-width recycled free list.
pub(crate) fn take(device: &ID3D12Device, size: u64) -> Option<ID3D12Resource> {
    let width = size.max(1);
    if width > SLOT_BYTES {
        return None;
    }
    let (heap, slot_idx) = {
        let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(bucket) = pool.free.get_mut(&width)
            && let Some(buf) = bucket.pop_front()
        {
            pool.free_count -= 1;
            return Some(buf);
        }
        if pool.heaps.is_empty() || pool.next_slot >= HEAP_SLOTS {
            let desc = D3D12_HEAP_DESC {
                SizeInBytes: HEAP_BYTES,
                Properties: D3D12_HEAP_PROPERTIES {
                    Type: D3D12_HEAP_TYPE_DEFAULT,
                    ..Default::default()
                },
                Alignment: SLOT_BYTES,
                Flags: D3D12_HEAP_FLAG_ALLOW_ONLY_BUFFERS | super::buffer_not_resident(),
            };
            let mut heap: Option<ID3D12Heap> = None;
            // SAFETY: plain heap creation on a live device.
            let ok = unsafe { device.CreateHeap(&desc, &mut heap) }.is_ok();
            let heap = ok.then_some(heap).flatten()?;
            if let Err(e) = super::buffer_resident(device, &heap).and_then(|()| super::buffer_mapped(device)) {
                tracing::warn!(error = %e, "small_uav: failed to make 16 MiB heap resident");
                return None;
            }
            pool.heaps.push(heap);
            pool.next_slot = 0;
        }
        let idx = pool.next_slot;
        pool.next_slot += 1;
        let heap = pool.heaps.last()?.clone();
        (heap, idx)
    };
    let offset = (slot_idx as u64) * SLOT_BYTES;
    let desc = buffer_desc(width);
    let mut buffer: Option<ID3D12Resource> = None;
    // SAFETY: `offset + SLOT_BYTES <= HEAP_BYTES`, `width <= SLOT_BYTES`, and `heap` outlives all placed slots.
    let res = unsafe {
        device.CreatePlacedResource(
            &heap,
            offset,
            &desc,
            D3D12_RESOURCE_STATE_COMMON,
            None,
            &mut buffer,
        )
    };
    match (res, buffer) {
        (Ok(()), Some(buf)) => Some(buf),
        (Err(e), _) => {
            tracing::warn!(error = %e, offset, width, "small_uav: CreatePlacedResource failed");
            None
        }
        (Ok(()), None) => None,
    }
}

pub(crate) fn recycle_now(buf: ID3D12Resource) {
    // SAFETY: live D3D12 resource.
    let desc = unsafe { buf.GetDesc() };
    if desc.Dimension != D3D12_RESOURCE_DIMENSION_BUFFER || desc.Width > SLOT_BYTES {
        return;
    }
    let mut pool = POOL.lock().unwrap_or_else(|e| e.into_inner());
    if pool.free_count < MAX_FREE_SLOTS {
        pool.free.entry(desc.Width).or_default().push_back(buf);
        pool.free_count += 1;
    }
}

/// Returns `buf` to the free list once all currently running GPU submissions finish.
pub(crate) fn recycle_after_gpu(buf: ID3D12Resource) {
    super::retire(Recycled(buf));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn small_uav_pool_takes_and_recycles_valid_buffers() {
        let Some(host) = host() else {
            return;
        };
        let a = take(&host.device, 48).expect("first placed small UAV buffer");
        let b = take(&host.device, 100).expect("second placed small UAV buffer");
        // SAFETY: live D3D12 resources.
        let (desc_a, desc_b, gpu_a, gpu_b) =
            unsafe { (a.GetDesc(), b.GetDesc(), a.GetGPUVirtualAddress(), b.GetGPUVirtualAddress()) };
        assert_eq!(desc_a.Width, 48);
        assert_eq!(desc_b.Width, 100);
        assert_ne!(gpu_a, 0);
        assert_ne!(gpu_b, 0);
        assert_ne!(gpu_a, gpu_b);
        recycle_now(a);
        let c = take(&host.device, 48).expect("reused small UAV buffer");
        // SAFETY: live D3D12 resource.
        let gpu_c = unsafe { c.GetGPUVirtualAddress() };
        assert_eq!(gpu_c, gpu_a);
        recycle_now(b);
        recycle_now(c);
    }
}
