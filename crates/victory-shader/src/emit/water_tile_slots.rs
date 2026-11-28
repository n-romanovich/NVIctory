//! Per-lane water transmission tile list allocation on Wave32 hosts.
//!
//! `water_shading:CS_TransmissionVolumetrics_GenerateTiles` appends every water
//! tile to one of two lists (unlit from the front, lit from the back) using a
//! 64-lane wave-wide atomic allocation: lane 0 adds the wave's active count to
//! the list counter, and each lane computes its slot from its rank in the
//! 64-lane ballot. When lowered to two 32-lane NVIDIA warps, the second
//! half-wave's rank requires the first half-wave's lane mask across LDS; if the
//! halves overwrite overlapping slots, those 16x16 water tiles receive no
//! lighting and render as dark blocks.
//!
//! This pre-translation rewrite replaces both wave-wide appends in the exact
//! console program with a per-lane `buffer_atomic_add` of `1`, preserving all
//! branch targets, waits, list-size loads, and downstream reversal math.
//! Set `VICTORY_WATER_TILE_SLOTS=0` to disable.

use crate::native::{HwStage, NativeProgram};

/// Container digest (bytes 4..20) of `CS_TransmissionVolumetrics_GenerateTiles`.
pub(super) const CONTAINER: [u8; 16] = [
    0xf5, 0xd1, 0x0c, 0xde, 0x74, 0x33, 0x37, 0x82, 0xf3, 0x0f, 0x9b, 0xb5, 0x56, 0xc0, 0x73, 0xd4,
];
/// Exact ISA byte length and FNV-1a 64-bit hash of the target shader.
const BYTES: usize = 2112;
const CODE_HASH: u64 = 0x377a_8d97_4fb8_631f;

/// `v_mov_b32 v5, 0` (patched to immediate `1`) and `s_nop` template offsets.
const MOVE_ZERO: usize = 0x6c4;
const NOP: usize = 0x6d8;

struct Append {
    body: std::ops::Range<usize>,
    kept: &'static [std::ops::Range<usize>],
}

/// Tiles without lights: `buffer_atomic_add v5, .., 0 glc`, `s_waitcnt vmcnt(0)`.
const FRONT: Append = Append {
    body: 0x6a8..0x704,
    kept: &[0x6dc..0x6e4, 0x6f0..0x6f4],
};
/// Tiles with lights: `buffer_atomic_add v5, .., offset:32 glc`, list-size load,
/// `s_waitcnt vmcnt(0)`, `s_waitcnt lgkmcnt(0)`.
const BACK: Append = Append {
    body: 0x70c..0x774,
    kept: &[0x740..0x748, 0x74c..0x754, 0x75c..0x760, 0x770..0x774],
};

pub(super) fn on() -> bool {
    std::env::var_os("VICTORY_WATER_TILE_SLOTS").is_none_or(|v| v != "0")
}

fn fnv1a(bytes: &[u8]) -> u64 {
    bytes.iter().fold(0xcbf2_9ce4_8422_2325, |h, &b| {
        (h ^ u64::from(b)).wrapping_mul(0x0000_0100_0000_01b3)
    })
}

fn matches_target(native: &NativeProgram) -> bool {
    native.stage == HwStage::Cs
        && native.wave64
        && native.code.len() == BYTES
        && fnv1a(&native.code) == CODE_HASH
}

/// Rewrites both tile-list appends in the known shader to per-lane atomic adds.
/// Any other program is untouched.
pub(super) fn rewrite(native: &mut NativeProgram) -> bool {
    if !matches_target(native) {
        return false;
    }
    rewrite_unchecked(&mut native.code);
    true
}

fn rewrite_unchecked(code: &mut [u8]) {
    let before = code.to_vec();
    let mut one: [u8; 4] = before[MOVE_ZERO..MOVE_ZERO + 4]
        .try_into()
        .expect("4-byte v_mov_b32");
    // Inline constant 0 is 0x80; inline constant 1 is 0x81.
    one[0] |= 1;
    let nop: [u8; 4] = before[NOP..NOP + 4].try_into().expect("4-byte s_nop");
    for append in [FRONT, BACK] {
        let mut out = one.to_vec();
        for piece in append.kept {
            out.extend_from_slice(&before[piece.clone()]);
        }
        let body = &mut code[append.body];
        debug_assert!(out.len() <= body.len() && body.len().is_multiple_of(4));
        body[..out.len()].copy_from_slice(&out);
        for word in body[out.len()..].chunks_exact_mut(4) {
            word.copy_from_slice(&nop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn synthetic_code() -> Vec<u8> {
        let mut code = vec![0xaa; BYTES];
        code[MOVE_ZERO..MOVE_ZERO + 4].copy_from_slice(&0x7e0a_0280u32.to_le_bytes());
        code[NOP..NOP + 4].copy_from_slice(&0xbf80_0000u32.to_le_bytes());
        for (n, piece) in FRONT.kept.iter().chain(BACK.kept).enumerate() {
            code[piece.clone()].fill(n as u8 + 1);
        }
        code
    }

    #[test]
    fn unrelated_program_is_untouched() {
        let code = synthetic_code();
        let mut native = NativeProgram {
            stage: HwStage::Cs,
            wave64: true,
            vgprs: 32,
            layout: Vec::new(),
            used: Vec::new(),
            io: crate::native::StageIo::Cs(crate::native::ComputeIo {
                rsrc2: 0,
                threads: [8, 8, 1],
            }),
            code: code.clone(),
        };
        assert!(!rewrite(&mut native));
        assert_eq!(native.code, code);
    }

    #[test]
    fn appends_become_per_lane_adds_preserving_layout() {
        let before = synthetic_code();
        let mut code = before.clone();
        rewrite_unchecked(&mut code);
        let one = 0x7e0a_0281u32.to_le_bytes();
        let nop = 0xbf80_0000u32.to_le_bytes();
        assert_eq!(code.len(), before.len());
        assert_eq!(&code[0x6a8..0x6ac], &one);
        assert_eq!(&code[0x6ac..0x6b4], &[1; 8]);
        assert_eq!(&code[0x6b4..0x6b8], &[2; 4]);
        assert!(code[0x6b8..0x704].chunks_exact(4).all(|w| w == nop));
        assert_eq!(&code[0x70c..0x710], &one);
        assert_eq!(&code[0x710..0x718], &[3; 8]);
        assert_eq!(&code[0x718..0x720], &[4; 8]);
        assert_eq!(&code[0x720..0x724], &[5; 4]);
        assert_eq!(&code[0x724..0x728], &[6; 4]);
        assert!(code[0x728..0x774].chunks_exact(4).all(|w| w == nop));
        assert_eq!(&code[..0x6a8], &before[..0x6a8]);
        assert_eq!(&code[0x704..0x70c], &before[0x704..0x70c]);
        assert_eq!(&code[0x774..], &before[0x774..]);
    }
}
