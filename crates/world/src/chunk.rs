//! Paletted chunk storage.
//!
//! A chunk is a 62³ cube of voxels. 62 is the most that fits the `u64` column masks the mesher
//! uses: 62 voxels plus one neighbour voxel at each end makes 64 bits.

use serde::{Deserialize, Serialize};

use crate::packed::PackedIndices;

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

/// The empty material.
pub const AIR: Voxel = Voxel(0);

/// Voxels along one edge of a chunk.
pub const CHUNK_SIZE: usize = 62;
/// Voxels in one layer of a chunk.
pub const CHUNK_AREA: usize = CHUNK_SIZE * CHUNK_SIZE;
/// Voxels in a chunk.
pub const CHUNK_VOLUME: usize = CHUNK_SIZE * CHUNK_SIZE * CHUNK_SIZE;

/// The index of local voxel `(x, y, z)` within a chunk.
///
/// `z` varies fastest, then `x`, then `y`: the same order the mesher uses, so a run of `z` is
/// one contiguous copy.
#[inline]
pub const fn index(x: usize, y: usize, z: usize) -> usize {
    z + x * CHUNK_SIZE + y * CHUNK_AREA
}

/// A chunk's voxels.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Chunk {
    /// Every voxel is the same material. This costs no heap memory.
    Uniform(Voxel),
    /// Voxels are indices into a palette of the materials in this chunk.
    Paletted(Box<Paletted>),
}

/// Voxel data stored as packed palette indices.
#[derive(Clone, Debug, PartialEq, Eq)]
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

    /// The palette index for `voxel`, adding it if needed.
    fn find_or_insert(&mut self, voxel: Voxel) -> usize {
        if let Some(p) = self.palette.iter().position(|&v| v == voxel) {
            return p;
        }
        if let Some(p) = self.counts.iter().position(|&c| c == 0) {
            self.palette[p] = voxel;
            return p;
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

impl Chunk {
    /// A chunk of air.
    pub const AIR: Chunk = Chunk::Uniform(AIR);

    /// Builds a chunk from `CHUNK_VOLUME` voxels in [`index`] order.
    pub fn from_dense(voxels: &[Voxel]) -> Self {
        assert_eq!(voxels.len(), CHUNK_VOLUME);
        let mut palette: Vec<Voxel> = vec![voxels[0]];
        let mut counts: Vec<u32> = vec![0];
        let mut indices = vec![0u16; CHUNK_VOLUME];
        // Runs of one material are common, so look up the palette only where the material changes.
        let (mut material, mut p, mut run_start) = (voxels[0], 0, 0);
        for (i, (&v, index)) in voxels.iter().zip(&mut indices).enumerate() {
            if v != material {
                counts[p] += (i - run_start) as u32;
                p = match palette.iter().position(|&e| e == v) {
                    Some(p) => p,
                    None => {
                        palette.push(v);
                        counts.push(0);
                        palette.len() - 1
                    }
                };
                (material, run_start) = (v, i);
            }
            *index = p as u16;
        }
        counts[p] += (CHUNK_VOLUME - run_start) as u32;
        if palette.len() == 1 {
            return Chunk::Uniform(palette[0]);
        }
        let mut packed = PackedIndices::zeroed(palette.len());
        for (row, values) in indices.chunks_exact(CHUNK_SIZE).enumerate() {
            packed.pack_row(row, values.try_into().unwrap());
        }
        Chunk::Paletted(Box::new(Paletted {
            palette,
            counts,
            indices: packed,
        }))
    }

    /// The voxel at index `i`.
    #[inline]
    pub fn get(&self, i: usize) -> Voxel {
        match self {
            Chunk::Uniform(v) => *v,
            Chunk::Paletted(p) => p.palette[p.indices.get(i)],
        }
    }

    /// Sets the voxel at index `i`. Returns whether it changed.
    ///
    /// A chunk left with one material collapses back to [`Chunk::Uniform`].
    pub fn set(&mut self, i: usize, voxel: Voxel) -> bool {
        if let Chunk::Uniform(u) = *self {
            if u == voxel {
                return false;
            }
            *self = Chunk::Paletted(Box::new(Paletted::from_uniform(u)));
        }
        let Chunk::Paletted(p) = self else {
            unreachable!()
        };
        let old = p.indices.get(i);
        if p.palette[old] == voxel {
            return false;
        }
        p.counts[old] -= 1;
        let new = p.find_or_insert(voxel);
        p.counts[new] += 1;
        p.indices.set(i, new);
        if p.counts[new] == CHUNK_VOLUME as u32 {
            *self = Chunk::Uniform(voxel);
        }
        true
    }

    /// Writes row `(x, y, 0..62)` into `out`. Returns a mask with bit `z` set where voxel `z`
    /// is solid.
    #[inline]
    pub fn unpack_row(&self, x: usize, y: usize, out: &mut [Voxel; CHUNK_SIZE]) -> u64 {
        let row = x + y * CHUNK_SIZE;
        match self {
            Chunk::Uniform(v) => {
                out.fill(*v);
                if *v == AIR { 0 } else { (1 << CHUNK_SIZE) - 1 }
            }
            Chunk::Paletted(p) => {
                p.indices.unpack_row(row, &p.palette, out);
                solid_mask(out)
            }
        }
    }

    /// Writes all `CHUNK_VOLUME` voxels into `out` in [`index`] order.
    pub fn unpack(&self, out: &mut [Voxel]) {
        assert_eq!(out.len(), CHUNK_VOLUME);
        for (row, out) in out.chunks_mut(CHUNK_SIZE).enumerate() {
            self.unpack_row(row % CHUNK_SIZE, row / CHUNK_SIZE, out.try_into().unwrap());
        }
    }

    /// Bits per voxel: 0 for a uniform chunk.
    pub fn bits(&self) -> u32 {
        match self {
            Chunk::Uniform(_) => 0,
            Chunk::Paletted(p) => p.indices.bits(),
        }
    }

    /// Materials in use.
    pub fn palette_len(&self) -> usize {
        match self {
            Chunk::Uniform(_) => 1,
            Chunk::Paletted(p) => p.counts.iter().filter(|&&c| c > 0).count(),
        }
    }

    /// Heap bytes this chunk owns, not counting the `Chunk` value itself.
    pub fn heap_bytes(&self) -> usize {
        match self {
            Chunk::Uniform(_) => 0,
            Chunk::Paletted(p) => {
                size_of::<Paletted>()
                    + p.palette.capacity() * size_of::<Voxel>()
                    + p.counts.capacity() * size_of::<u32>()
                    + p.indices.heap_bytes()
            }
        }
    }

    /// A simple byte encoding, used to measure how well chunks compress.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Chunk::Uniform(v) => {
                let mut out = vec![0];
                out.extend_from_slice(&v.0.to_le_bytes());
                out
            }
            Chunk::Paletted(p) => {
                let mut out = vec![1, p.indices.bits() as u8];
                out.extend_from_slice(&(p.palette.len() as u32).to_le_bytes());
                for v in &p.palette {
                    out.extend_from_slice(&v.0.to_le_bytes());
                }
                for w in p.indices.words() {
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
    fn set_and_get_match_a_plain_array() {
        let mut chunk = Chunk::AIR;
        let mut dense = vec![AIR; CHUNK_VOLUME];
        let mut seed = 1;
        // 300 materials forces the palette through every width up to 16 bits.
        for step in 0..20_000 {
            let i = (rng(&mut seed) % CHUNK_VOLUME as u64) as usize;
            let v = Voxel((rng(&mut seed) % (1 + (step / 60) as u64)) as u16);
            assert_eq!(chunk.set(i, v), dense[i] != v);
            dense[i] = v;
        }
        assert_eq!(chunk.bits(), 16);
        for (i, &v) in dense.iter().enumerate() {
            assert_eq!(chunk.get(i), v);
        }
        assert_eq!(Chunk::from_dense(&dense), {
            let mut out = vec![AIR; CHUNK_VOLUME];
            chunk.unpack(&mut out);
            Chunk::from_dense(&out)
        });
    }

    #[test]
    fn collapses_to_uniform() {
        let mut chunk = Chunk::Uniform(Voxel(3));
        assert!(chunk.set(index(1, 2, 3), Voxel(7)));
        assert_eq!(chunk.bits(), 1);
        assert!(chunk.set(index(1, 2, 3), Voxel(3)));
        assert_eq!(chunk, Chunk::Uniform(Voxel(3)));
    }

    #[test]
    fn from_dense_round_trips() {
        let dense: Vec<Voxel> = (0..CHUNK_VOLUME).map(|i| Voxel((i % 5) as u16)).collect();
        let chunk = Chunk::from_dense(&dense);
        assert_eq!(chunk.bits(), 4);
        assert_eq!(chunk.palette_len(), 5);
        let mut out = vec![AIR; CHUNK_VOLUME];
        chunk.unpack(&mut out);
        assert_eq!(out, dense);
        assert_eq!(
            Chunk::from_dense(&vec![Voxel(9); CHUNK_VOLUME]),
            Chunk::Uniform(Voxel(9))
        );
    }
}
