//! A few slow mesh pipelines made before the title starts, on its actual device.
//! Static samplers, their root signatures and these PSOs never cross processes.

use super::host::GraphicsState;
use std::collections::HashMap;
use std::sync::OnceLock;
use std::sync::atomic::{AtomicU64, Ordering};
use windows::Win32::Graphics::Direct3D12::{
    ID3D12Device, ID3D12PipelineState, ID3D12RootSignature,
};

const LIMIT: usize = 8;
const FILE_LIMIT: u64 = 4096;

pub(super) struct Entry {
    device: ID3D12Device,
    description: Vec<u8>,
    root: ID3D12RootSignature,
    pso: ID3D12PipelineState,
}

// SAFETY: the retained D3D12 device, pipeline state and root signature are
// free-threaded COM objects. After publication these references are only cloned.
unsafe impl Send for Entry {}
unsafe impl Sync for Entry {}

pub(super) struct Seen {
    pub(super) entry: Option<Entry>,
    hits: AtomicU64,
    misses: AtomicU64,
}

impl Seen {
    pub(super) fn empty() -> Self {
        Self {
            entry: None,
            hits: AtomicU64::new(0),
            misses: AtomicU64::new(0),
        }
    }

    pub(super) fn lookup(
        &self,
        key: &str,
        device: &ID3D12Device,
        describe: impl FnOnce() -> Vec<u8>,
    ) -> Option<(ID3D12RootSignature, ID3D12PipelineState)> {
        if let Some(entry) = &self.entry
            && &entry.device == device
            && entry.description == describe()
        {
            if self.hits.fetch_add(1, Ordering::Relaxed) == 0 {
                tracing::info!(key, "process-local mesh pipeline hit");
            }
            return Some((entry.root.clone(), entry.pso.clone()));
        }
        if self.misses.fetch_add(1, Ordering::Relaxed) == 0 {
            tracing::info!(key, "process-local mesh pipeline miss");
        }
        None
    }
}

static RESIDENT: OnceLock<HashMap<String, Seen>> = OnceLock::new();

pub(super) fn install(items: HashMap<String, Seen>) {
    let prepared = items.values().filter(|e| e.entry.is_some()).count();
    tracing::info!(
        selected = items.len(),
        prepared,
        "process-local static mesh pipelines at startup"
    );
    let _ = RESIDENT.set(items);
}

pub fn report() {
    if let Some(items) = RESIDENT.get() {
        let hits: u64 = items
            .values()
            .map(|item| item.hits.load(Ordering::Relaxed))
            .sum();
        let misses: u64 = items
            .values()
            .map(|item| item.misses.load(Ordering::Relaxed))
            .sum();
        tracing::info!(hits, misses, "process-local static mesh pipelines at exit");
    }
}

pub(super) fn selected() -> Option<Vec<String>> {
    use std::io::Read;
    let path = std::env::var_os("VICTORY_LIVE_MESH_KEYS")?;
    let read = || -> std::io::Result<String> {
        let mut text = String::new();
        std::fs::File::open(&path)?
            .take(FILE_LIMIT + 1)
            .read_to_string(&mut text)?;
        Ok(text)
    };
    match read() {
        Ok(text) if text.len() <= FILE_LIMIT as usize => Some(keys(&text)),
        Ok(_) => {
            tracing::warn!("process-local mesh key file too large");
            None
        }
        Err(error) => {
            tracing::warn!(%error, "process-local mesh key file unreadable");
            None
        }
    }
}

fn keys(text: &str) -> Vec<String> {
    let mut keys = Vec::new();
    for line in text.trim_start_matches('\u{feff}').lines().map(str::trim) {
        if line.len() == 32 && line.bytes().all(|c| c.is_ascii_hexdigit()) {
            let key = line.to_ascii_lowercase();
            if !keys.contains(&key) {
                keys.push(key);
                if keys.len() == LIMIT {
                    break;
                }
            }
        }
    }
    keys
}

/// Record exact bytes. In particular linked MS/PS code and root static samplers can differ
/// even if the title recipe is unchanged; the recipe is only an index into this small set.
pub(super) fn description(
    root: &[u8],
    ms: &[u8],
    ps: &[u8],
    state: &GraphicsState,
    depth_bounds: bool,
) -> Vec<u8> {
    let mut bytes = vec![u8::from(depth_bounds)];
    for part in [root, ms, ps] {
        bytes.extend_from_slice(&(part.len() as u64).to_le_bytes());
        bytes.extend_from_slice(part);
    }
    state.put(&mut bytes);
    bytes
}

pub(super) enum Use<'a> {
    Offline,
    Playing(&'a str),
    Preparing(&'a mut Option<Entry>),
}

impl Use<'_> {
    pub(super) fn preparing(&self) -> bool {
        matches!(self, Self::Preparing(_))
    }

    pub(super) fn resolve(
        self,
        device: &ID3D12Device,
        root: ID3D12RootSignature,
        describe: impl FnOnce() -> Vec<u8>,
        create: impl FnOnce(&ID3D12RootSignature) -> windows::core::Result<ID3D12PipelineState>,
    ) -> windows::core::Result<(ID3D12RootSignature, ID3D12PipelineState)> {
        match self {
            Self::Preparing(slot) => {
                let _guard = super::library::without_disk_library();
                let pso = create(&root)?;
                *slot = Some(Entry {
                    device: device.clone(),
                    description: describe(),
                    root: root.clone(),
                    pso: pso.clone(),
                });
                return Ok((root, pso));
            }
            Self::Playing(key) => {
                if let Some(item) = RESIDENT.get().and_then(|set| set.get(key))
                    && let Some(pair) = item.lookup(key, device, describe)
                {
                    return Ok(pair);
                }
            }
            Self::Offline => {}
        }
        let pso = create(&root)?;
        Ok((root, pso))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn key_list_is_bounded_and_deduplicated_in_order() {
        let ids = (0..12).map(|i| format!("{i:032x}")).collect::<Vec<_>>();
        let lines = format!(
            "\u{feff}{}\r\n{}\nother\n{}",
            ids[0],
            ids[0],
            ids.join("\n")
        );
        assert_eq!(keys(&lines), ids[..LIMIT]);
    }

    #[test]
    fn exact_mesh_description_separates_every_input() {
        let mut state = GraphicsState::default();
        let base = description(b"root", b"mesh", b"pixel", &state, false);
        assert_ne!(base, description(b"roo", b"tmesh", b"pixel", &state, false));
        assert_ne!(
            base,
            description(b"root", b"mesh", b"pixel!", &state, false)
        );
        assert_ne!(
            base,
            description(b"root", b"mesh!", b"pixel", &state, false)
        );
        assert_ne!(base, description(b"root", b"mesh", b"pixel", &state, true));
        state.sample_mask ^= 1;
        assert_ne!(base, description(b"root", b"mesh", b"pixel", &state, false));
    }
}
