//! Paletted chunk storage.
//!
//! Most chunks are only air or only stone, so those are stored as a single material, in 16 bytes.
//! Others have a palette of their materials, and each voxel is a position in it. See
//! [`packed`](crate::packed) for how those are stored, and how much memory they take.
//!
//! A chunk is a 62³ cube of voxels. 62 is the most that fits the `u64` column masks the mesher
//! uses: 62 voxels plus one neighbour voxel at each end makes 64 bits.

use std::array;
use std::iter::repeat_n;

use bytemuck::TransparentWrapper;
use rustc_hash::FxHashMap;
use serde::{Deserialize, Serialize};

use crate::face_mask::FaceMask;
use crate::packed::PackedIndices;
use crate::positions::{Axis, Face, LocalPos, local_pos};

/// What a voxel is made of: air, or the number of a material in the
/// [`MaterialRegistry`](crate::MaterialRegistry).
///
/// Numbers depend on the game's plugins, so get them from the registry, not from literals.
#[derive(
    Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize, bytemuck::TransparentWrapper,
)]
#[repr(transparent)]
pub struct Voxel(u16);

impl Voxel {
    /// The voxel with this number, whether or not there's a material for it.
    #[inline]
    pub const fn from_number(number: u16) -> Self {
        Self(number)
    }

    /// 0 for air.
    #[inline]
    pub const fn number(self) -> u16 {
        self.0
    }
}

/// An empty voxel, which has no material.
pub const AIR: Voxel = Voxel(0);

/// Voxels along one edge of a chunk: 15.5 m at full detail.
pub const CHUNK_SIZE: usize = 62;
/// Voxels in one horizontal layer of a chunk.
pub const CHUNK_AREA: usize = CHUNK_SIZE * CHUNK_SIZE;
/// Voxels in a chunk.
pub const CHUNK_VOLUME: usize = CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE;

/// The bits of a row of voxels that are all solid.
pub const FULL_ROW: u64 = (1 << CHUNK_SIZE) - 1;

/// The index of local voxel `(x, y, z)` within a chunk.
///
/// `z` varies fastest, then `x`, then `y`, which is up. The mesher uses the same order, so a row
/// along `z` is one contiguous copy, and so is a horizontal layer.
#[inline]
pub const fn index(x: usize, y: usize, z: usize) -> usize {
    debug_assert!(x < CHUNK_SIZE && y < CHUNK_SIZE && z < CHUNK_SIZE);

    z + x * CHUNK_SIZE + y * CHUNK_AREA
}

/// Which row along `z` is at `(x, y)`.
#[inline]
const fn row(x: usize, y: usize) -> usize {
    debug_assert!(x < CHUNK_SIZE && y < CHUNK_SIZE);

    x + y * CHUNK_SIZE
}

/// The position of index `i` within a chunk: the reverse of [`index`].
#[inline]
pub const fn position(i: usize) -> LocalPos {
    local_pos(i / CHUNK_SIZE % CHUNK_SIZE, i / CHUNK_AREA, i % CHUNK_SIZE)
}

/// Voxel data stored as packed palette indices.
#[derive(Clone, Debug)]
pub struct Paletted {
    /// The materials in this chunk. An entry whose count is zero is free for reuse.
    palette: Vec<Voxel>,
    /// How many voxels use each palette entry.
    counts: Vec<u32>,
    /// Each voxel's position in `palette`.
    indices: PackedIndices,
}

impl Paletted {
    fn from_uniform(voxel: Voxel) -> Self {
        Self {
            palette: vec![voxel],
            counts: vec![CHUNK_VOLUME as u32],
            indices: PackedIndices::zeroed(1),
        }
    }

    /// The palette index for `voxel`, adding it if needed. The caller has to count the voxels that
    /// use it.
    fn find_or_insert(&mut self, voxel: Voxel) -> usize {
        if let Some(palette_index) = self.palette.iter().position(|&v| v == voxel) {
            return palette_index;
        }

        if let Some(palette_index) = self.counts.iter().position(|&c| c == 0) {
            self.palette[palette_index] = voxel;
            return palette_index;
        }

        self.palette.push(voxel);
        self.counts.push(0);

        if self.palette.len() > self.indices.capacity() {
            self.indices.grow();
        }

        self.palette.len() - 1
    }
}

/// A mask with bit `z` set where `row[z]` is solid.
#[inline]
fn solid_mask(row: &[Voxel; CHUNK_SIZE]) -> u64 {
    let mut mask = 0;

    for (z, &v) in row.iter().enumerate() {
        mask |= u64::from(v != AIR) << z;
    }

    mask
}

/// A chunk's voxels.
#[derive(Clone, Debug)]
pub enum Chunk {
    /// Every voxel is the same material. This costs no heap memory.
    Uniform(Voxel),
    /// Voxels are indices into a palette of the materials in this chunk.
    Paletted(Box<Paletted>),
}

impl Chunk {
    /// A chunk of air.
    pub const AIR: Chunk = Chunk::Uniform(AIR);

    /// Builds a chunk from `CHUNK_VOLUME` voxels in [`index`] order.
    pub fn from_dense(voxels: &[Voxel]) -> Self {
        assert_eq!(voxels.len(), CHUNK_VOLUME);

        let mut palette = Vec::new();
        let mut counts = Vec::new();
        // The palette index of each material.
        let mut palette_indices = FxHashMap::default();
        let mut indices = Vec::with_capacity(CHUNK_VOLUME);

        for run in voxels.chunk_by(|a, b| a == b) {
            let palette_index = *palette_indices.entry(run[0]).or_insert(palette.len());

            // It's new, so it goes at the end.
            if palette_index == palette.len() {
                palette.push(run[0]);
                counts.push(0);
            }

            counts[palette_index] += run.len() as u32;
            indices.extend(repeat_n(palette_index as u16, run.len()));
        }

        if palette.len() == 1 {
            return Chunk::Uniform(palette[0]);
        }

        let mut packed = PackedIndices::zeroed(palette.len());

        let (rows, _) = indices.as_chunks();
        for (row, values) in rows.iter().enumerate() {
            packed.pack_row(row, values);
        }

        Chunk::Paletted(Box::new(Paletted {
            palette,
            counts,
            indices: packed,
        }))
    }

    /// [`from_dense`](Self::from_dense) with the numbers of the voxels.
    pub fn from_numbers(numbers: &[u16]) -> Self {
        Self::from_dense(TransparentWrapper::wrap_slice(numbers))
    }

    /// The voxel at `pos`.
    #[inline]
    pub fn get(&self, pos: LocalPos) -> Voxel {
        match self {
            Chunk::Uniform(v) => *v,
            Chunk::Paletted(paletted) => {
                paletted.palette[paletted.indices.get(row(pos.x, pos.y), pos.z)]
            }
        }
    }

    /// Whether every voxel is `voxel`.
    #[inline]
    pub fn is_all(&self, voxel: Voxel) -> bool {
        matches!(self, Chunk::Uniform(v) if *v == voxel)
    }

    /// Sets the voxel at `pos`. Returns whether it changed.
    ///
    /// A chunk left with one material collapses back to [`Chunk::Uniform`].
    pub fn set(&mut self, pos: LocalPos, voxel: Voxel) -> bool {
        if let Chunk::Uniform(u) = *self {
            if u == voxel {
                return false;
            }

            *self = Chunk::Paletted(Box::new(Paletted::from_uniform(u)));
        }

        let Chunk::Paletted(paletted) = self else {
            unreachable!()
        };

        let row = row(pos.x, pos.y);
        let old = paletted.indices.get(row, pos.z);

        if paletted.palette[old] == voxel {
            return false;
        }

        // Before looking for a place, so that the new material can take this one if it's free now.
        paletted.counts[old] -= 1;

        let new = paletted.find_or_insert(voxel);
        paletted.counts[new] += 1;
        paletted.indices.set(row, pos.z, new);

        if paletted.counts[new] == CHUNK_VOLUME as u32 {
            *self = Chunk::Uniform(voxel);
        }

        true
    }

    /// Writes row `(x, y, 0..62)` into `out`. Returns a mask with bit `z` set where voxel `z`
    /// is solid.
    #[inline]
    pub fn unpack_row(&self, x: usize, y: usize, out: &mut [Voxel; CHUNK_SIZE]) -> u64 {
        let row = row(x, y);

        match self {
            Chunk::Uniform(v) => {
                out.fill(*v);
                if *v == AIR { 0 } else { FULL_ROW }
            }
            Chunk::Paletted(paletted) => {
                paletted.indices.unpack_row(row, &paletted.palette, out);
                solid_mask(out)
            }
        }
    }

    /// The solid voxels in the outer layer on the `face` side of the chunk.
    pub fn face_mask(&self, face: Face) -> FaceMask {
        if let Chunk::Uniform(voxel) = self {
            return if *voxel == AIR {
                FaceMask::EMPTY
            } else {
                FaceMask::FULL
            };
        }

        let layer = face.layer();
        let mut voxels = [AIR; CHUNK_SIZE];

        // Rows of ±x and ±y faces run along `z`, the order voxels are stored in, so they unpack whole.
        match face.axis() {
            Axis::X => {
                FaceMask::from_rows(array::from_fn(|y| self.unpack_row(layer, y, &mut voxels)))
            }
            Axis::Y => {
                FaceMask::from_rows(array::from_fn(|x| self.unpack_row(x, layer, &mut voxels)))
            }
            Axis::Z => FaceMask::from_fn(face, |p| self.get(p) != AIR),
        }
    }

    /// Writes all `CHUNK_VOLUME` voxels into `out` in [`index`] order.
    pub fn unpack(&self, out: &mut [Voxel]) {
        assert_eq!(out.len(), CHUNK_VOLUME);

        let (rows, _) = out.as_chunks_mut();
        for (row, out) in rows.iter_mut().enumerate() {
            self.unpack_row(row % CHUNK_SIZE, row / CHUNK_SIZE, out);
        }
    }

    /// All voxels in [`index`] order.
    pub(crate) fn voxels(&self) -> Vec<Voxel> {
        let mut voxels = vec![AIR; CHUNK_VOLUME];
        self.unpack(&mut voxels);
        voxels
    }

    /// Bits per voxel: 0 for a uniform chunk.
    pub fn bits(&self) -> u32 {
        match self {
            Chunk::Uniform(_) => 0,
            Chunk::Paletted(paletted) => paletted.indices.bits(),
        }
    }

    /// Materials in use.
    pub fn palette_len(&self) -> usize {
        match self {
            Chunk::Uniform(_) => 1,
            Chunk::Paletted(paletted) => paletted.counts.iter().filter(|&&c| c > 0).count(),
        }
    }

    /// Whether every voxel's material passes `is_known`, which is asked once for each material.
    pub fn has_only(&self, is_known: impl Fn(Voxel) -> bool) -> bool {
        match self {
            Chunk::Uniform(voxel) => is_known(*voxel),
            Chunk::Paletted(paletted) => {
                let mut used = paletted.palette.iter().zip(&paletted.counts);
                used.all(|(&voxel, &count)| count == 0 || is_known(voxel))
            }
        }
    }

    /// Heap bytes this chunk owns, not counting the `Chunk` value itself.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Chunk::Uniform(_) => 0,
            Chunk::Paletted(paletted) => {
                size_of::<Paletted>()
                    + paletted.palette.capacity() * size_of::<Voxel>()
                    + paletted.counts.capacity() * size_of::<u32>()
                    + paletted.indices.heap_bytes()
            }
        }
    }

    /// A simple byte encoding of how the chunk is stored. Chunks with the same voxels can differ.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Chunk::Uniform(v) => {
                let mut out = vec![0];
                out.extend_from_slice(&v.0.to_le_bytes());
                out
            }
            Chunk::Paletted(paletted) => {
                let mut out = vec![1, paletted.indices.bits() as u8];
                out.extend_from_slice(&(paletted.palette.len() as u32).to_le_bytes());
                for v in &paletted.palette {
                    out.extend_from_slice(&v.0.to_le_bytes());
                }
                for w in paletted.indices.words() {
                    out.extend_from_slice(&w.to_le_bytes());
                }
                out
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: &mut u64) -> u64 {
        *seed = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = *seed;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }

    #[test]
    fn positions_reverse_indices() {
        for i in 0..CHUNK_VOLUME {
            let pos = position(i);
            assert_eq!(index(pos.x, pos.y, pos.z), i);
        }
    }

    #[test]
    fn set_and_get_match_a_plain_array() {
        let mut chunk = Chunk::AIR;
        let mut dense = vec![AIR; CHUNK_VOLUME];
        let mut seed = 1;
        // 300 materials forces the palette through every width up to 16 bits.
        for step in 0..20_000 {
            let i = (rng(&mut seed) % CHUNK_VOLUME as u64) as usize;
            let v = Voxel((rng(&mut seed) % (1 + (step / 60) as u64)) as u16);
            assert_eq!(chunk.set(position(i), v), dense[i] != v);
            dense[i] = v;
        }
        assert_eq!(chunk.bits(), 16);
        for (i, &v) in dense.iter().enumerate() {
            assert_eq!(chunk.get(position(i)), v);
        }
        assert!(chunk.voxels() == dense);
    }

    #[test]
    fn reuses_free_places_in_the_palette() {
        let mut chunk = Chunk::Uniform(Voxel(1));
        let pos = local_pos(1, 2, 3);

        for number in 2..1000 {
            chunk.set(pos, Voxel(number));
            assert_eq!(chunk.get(pos), Voxel(number));
            assert_eq!(chunk.bits(), 1);
        }
    }

    #[test]
    fn collapses_to_uniform() {
        let mut chunk = Chunk::Uniform(Voxel(3));
        let pos = local_pos(1, 2, 3);
        assert!(chunk.set(pos, Voxel(7)));
        assert_eq!(chunk.bits(), 1);
        assert!(chunk.set(pos, Voxel(3)));
        assert!(chunk.is_all(Voxel(3)));
    }

    #[test]
    fn masks_show_solid_voxels() {
        let mut mixed = Chunk::Uniform(Voxel(3));
        mixed.set(local_pos(1, 2, 0), AIR);
        mixed.set(local_pos(1, 2, 61), AIR);

        for chunk in [Chunk::AIR, Chunk::Uniform(Voxel(3)), mixed] {
            let mut row = [AIR; CHUNK_SIZE];
            let mask = chunk.unpack_row(1, 2, &mut row);

            for (z, voxel) in row.into_iter().enumerate() {
                assert_eq!(voxel, chunk.get(local_pos(1, 2, z)));
                assert_eq!(mask >> z & 1 == 1, voxel != AIR);
            }

            // The two bits above the row are for the neighbours.
            assert_eq!(mask >> CHUNK_SIZE, 0);
        }
    }

    #[test]
    fn from_dense_round_trips() {
        let dense: Vec<Voxel> = (0..CHUNK_VOLUME).map(|i| Voxel((i % 5) as u16)).collect();
        let chunk = Chunk::from_dense(&dense);
        assert_eq!(chunk.bits(), 4);
        assert_eq!(chunk.palette_len(), 5);
        assert!(chunk.voxels() == dense);
        assert!(Chunk::from_dense(&vec![Voxel(9); CHUNK_VOLUME]).is_all(Voxel(9)));
    }
}
