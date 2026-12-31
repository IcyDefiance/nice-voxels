//! Which voxels on one side of a chunk are solid, and how such masks combine across LOD levels.

use crate::chunk::{CHUNK_SIZE, FULL_ROW};
use crate::positions::{Axis, Face, LocalPos, local_pos};
use glam::{BVec3, IVec3};
use std::array;

/// Which voxels in one outer layer of a chunk are solid: one bit per voxel, in 62 rows.
///
/// | Face | Row | Bit |
/// | --- | --- | --- |
/// | ±x | y | z |
/// | ±y | x | z |
/// | ±z | y | x |
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FaceMask([u64; CHUNK_SIZE]);

impl FaceMask {
    /// Every voxel is air.
    pub const EMPTY: Self = Self([0; CHUNK_SIZE]);
    /// Every voxel is solid.
    pub const FULL: Self = Self([FULL_ROW; CHUNK_SIZE]);

    /// The mask of the outer layer on the `face` side of a chunk, with the voxels solid for which
    /// `solid` is true.
    #[inline]
    pub fn from_fn(face: Face, solid: impl Fn(LocalPos) -> bool) -> Self {
        let layer = face.layer();

        // Asking for the axis for every voxel is slower.
        Self(match face.axis() {
            Axis::X => array::from_fn(|y| mask_row(|z| solid(local_pos(layer, y, z)))),
            Axis::Y => array::from_fn(|x| mask_row(|z| solid(local_pos(x, layer, z)))),
            Axis::Z => array::from_fn(|y| mask_row(|x| solid(local_pos(x, y, layer)))),
        })
    }

    /// The mask with these rows, which must not have bits set past the last voxel.
    #[inline]
    pub(crate) fn from_rows(rows: [u64; CHUNK_SIZE]) -> Self {
        debug_assert!(rows.iter().all(|&row| row <= FULL_ROW));

        Self(rows)
    }

    /// The same for rows from outside, or `None` if they have bits past the last voxel.
    pub fn from_untrusted_rows(rows: [u64; CHUNK_SIZE]) -> Option<Self> {
        rows.iter()
            .all(|&row| row <= FULL_ROW)
            .then_some(Self(rows))
    }

    /// One bit per voxel, as in the table above.
    #[inline]
    pub fn rows(&self) -> &[u64; CHUNK_SIZE] {
        &self.0
    }

    /// Whether the voxel at this row and bit is solid.
    #[inline]
    pub fn get(&self, row: usize, bit: usize) -> bool {
        debug_assert!(bit < CHUNK_SIZE);

        self.0[row] >> bit & 1 == 1
    }

    /// Clears voxels that are air one level coarser, where this mask covers the quarter of `coarse`
    /// given by `half`.
    pub(crate) fn and_coarser(&mut self, coarse: &Self, axis: Axis, half: BVec3) {
        let (row, bit) = row_bit(axis, half.into());

        for r in 0..HALF {
            let quarter_row = coarse.0[row * HALF + r] >> (bit * HALF) & HALF_ROW;
            let spread = spread_bits(quarter_row);
            let doubled = spread | spread << 1;

            self.0[2 * r] &= doubled;
            self.0[2 * r + 1] &= doubled;
        }
    }

    /// Clears voxels that aren't completely solid one level finer, where `fine` covers the quarter
    /// of this mask given by `half`.
    pub(crate) fn and_finer(&mut self, fine: &Self, axis: Axis, half: BVec3) {
        let (row, bit) = row_bit(axis, half.into());

        for r in 0..HALF {
            let both_rows = fine.0[2 * r] & fine.0[2 * r + 1];
            let solid = compact_bits(both_rows & both_rows >> 1);
            let air = !solid & HALF_ROW;

            self.0[row * HALF + r] &= !(air << (bit * HALF));
        }
    }
}

/// A row of a [`FaceMask`], with the bits set for which `solid` is true.
#[inline]
fn mask_row(solid: impl Fn(usize) -> bool) -> u64 {
    (0..CHUNK_SIZE).fold(0, |bits, bit| bits | (solid(bit) as u64) << bit)
}

const HALF: usize = CHUNK_SIZE / 2;
const HALF_ROW: u64 = (1 << HALF) - 1;

/// The parts of `v` along the rows and bits of a mask of a face that points along `axis`.
pub(crate) fn row_bit(axis: Axis, v: IVec3) -> (usize, usize) {
    let (row, bit) = match axis {
        Axis::X => (v.y, v.z),
        Axis::Y => (v.x, v.z),
        Axis::Z => (v.y, v.x),
    };
    (row as usize, bit as usize)
}

// Once `u64::deposit_bits` and `extract_bits` are stable, they can replace these two functions.

/// Moves bit i to bit 2i, for a `v` of at most 32 bits.
///
/// It moves the upper half of the bits away from the lower one, then does the same within each
/// half, and so on. With 8 bits:
///
/// ```text
/// 00000000 abcdefgh
/// 0000abcd 0000efgh
/// 00ab00cd 00ef00gh
/// 0a0b0c0d 0e0f0g0h
/// ```
fn spread_bits(mut v: u64) -> u64 {
    debug_assert!(v <= u64::from(u32::MAX));

    v = (v | v << 16) & 0x0000_FFFF_0000_FFFF;
    v = (v | v << 8) & 0x00FF_00FF_00FF_00FF;
    v = (v | v << 4) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | v << 2) & 0x3333_3333_3333_3333;
    (v | v << 1) & 0x5555_5555_5555_5555
}

/// Moves bit 2i to bit i and drops odd bits: the reverse of [`spread_bits`], with its steps in the
/// opposite order.
fn compact_bits(mut v: u64) -> u64 {
    v &= 0x5555_5555_5555_5555;
    v = (v | v >> 1) & 0x3333_3333_3333_3333;
    v = (v | v >> 2) & 0x0F0F_0F0F_0F0F_0F0F;
    v = (v | v >> 4) & 0x00FF_00FF_00FF_00FF;
    v = (v | v >> 8) & 0x0000_FFFF_0000_FFFF;
    (v | v >> 16) & 0x0000_0000_FFFF_FFFF
}

#[cfg(test)]
mod tests {
    use std::hash::BuildHasher;

    use rustc_hash::FxBuildHasher;

    use super::*;
    use crate::positions::ChunkPos;

    #[test]
    fn bits_round_trip() {
        for v in [0, 1, 0x7FFF_FFFF, 0x1234_5678] {
            assert_eq!(compact_bits(spread_bits(v)), v);
        }
    }

    /// A mask with about three in four voxels solid, different for each seed.
    fn random_mask(seed: usize) -> FaceMask {
        FaceMask::from_fn(Face::NegX, |p| {
            !FxBuildHasher.hash_one((seed, p.y, p.z)).is_multiple_of(4)
        })
    }

    /// Calls `check` with two different masks, for every axis and half.
    fn for_all_quarters(check: impl Fn(FaceMask, FaceMask, Axis, BVec3)) {
        for (i, axis) in [Axis::X, Axis::Y, Axis::Z].into_iter().enumerate() {
            for half in ChunkPos::ZERO.children().map(ChunkPos::half) {
                check(random_mask(2 * i), random_mask(2 * i + 1), axis, half);
            }
        }
    }

    #[test]
    fn and_coarser_clears_air_of_the_quarter() {
        for_all_quarters(|mask, coarse, axis, half| {
            let (row, bit) = row_bit(axis, half.into());
            let mut result = mask.clone();
            result.and_coarser(&coarse, axis, half);

            for (r, b) in (0..CHUNK_SIZE).flat_map(|r| (0..CHUNK_SIZE).map(move |b| (r, b))) {
                let solid = coarse.get(row * HALF + r / 2, bit * HALF + b / 2);
                assert_eq!(result.get(r, b), mask.get(r, b) && solid, "{axis:?} {half}");
            }
        });
    }

    #[test]
    fn and_finer_clears_the_quarter_unless_all_solid() {
        for_all_quarters(|mask, fine, axis, half| {
            let (row, bit) = row_bit(axis, half.into());
            let mut result = mask.clone();
            result.and_finer(&fine, axis, half);

            for (r, b) in (0..CHUNK_SIZE).flat_map(|r| (0..CHUNK_SIZE).map(move |b| (r, b))) {
                let in_quarter = (r / HALF, b / HALF) == (row, bit);
                let (r2, b2) = (r % HALF * 2, b % HALF * 2);
                let solid = [(0, 0), (0, 1), (1, 0), (1, 1)]
                    .iter()
                    .all(|(dr, db)| fine.get(r2 + dr, b2 + db));
                let expected = mask.get(r, b) && (!in_quarter || solid);
                assert_eq!(result.get(r, b), expected, "{axis:?} {half}");
            }
        });
    }
}
