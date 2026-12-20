//! Paletted chunk storage.
//!
//! A chunk is a 62³ cube of voxels. 62 is the most that fits the `u64` column masks the mesher
//! uses: 62 voxels plus one neighbour voxel at each end makes 64 bits.

/// A voxel's material id. `0` is air.
pub type Voxel = u16;

/// The empty material.
pub const AIR: Voxel = 0;

/// Voxels along one edge of a chunk.
pub const CS: usize = 62;
/// Voxels in one layer of a chunk.
pub const CS2: usize = CS * CS;
/// Voxels in a chunk.
pub const CS3: usize = CS * CS * CS;

/// The index of local voxel `(x, y, z)` within a chunk.
///
/// `z` varies fastest, then `x`, then `y`: the same order the mesher uses, so a run of `z` is
/// one contiguous copy.
#[inline]
pub const fn index(x: usize, y: usize, z: usize) -> usize {
    z + x * CS + y * CS2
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
    /// log2 of the bits per voxel: 0 to 4, so 1, 2, 4, 8 or 16 bits. Power-of-two widths mean
    /// no index spans two words.
    log_bits: u32,
    /// Packed palette indices.
    words: Vec<u64>,
}

impl Paletted {
    /// Each row of 62 voxels (one `x, y`) takes a whole number of words: `2^log_bits` of them,
    /// leaving two voxels' worth of bits spare. Rows then unpack without straddling words.
    fn words_for(log_bits: u32) -> usize {
        CS2 << log_bits
    }

    fn from_uniform(voxel: Voxel) -> Self {
        Self {
            palette: vec![voxel],
            counts: vec![CS3 as u32],
            log_bits: 0,
            words: vec![0; Self::words_for(0)],
        }
    }

    /// The word and bit shift of voxel index `i`.
    #[inline]
    fn locate(&self, i: usize) -> (usize, usize) {
        let (row, z) = (i / CS, i % CS);
        let per_word_shift = 6 - self.log_bits;
        let word = (row << self.log_bits) + (z >> per_word_shift);
        let shift = (z & ((1 << per_word_shift) - 1)) << self.log_bits;
        (word, shift)
    }

    #[inline]
    fn get_index(&self, i: usize) -> usize {
        let (word, shift) = self.locate(i);
        let mask = (1u64 << (1 << self.log_bits)) - 1;
        ((self.words[word] >> shift) & mask) as usize
    }

    #[inline]
    fn set_index(&mut self, i: usize, p: usize) {
        let (word, shift) = self.locate(i);
        let mask = (1u64 << (1 << self.log_bits)) - 1;
        let word = &mut self.words[word];
        *word = (*word & !(mask << shift)) | ((p as u64) << shift);
    }

    /// Unpacks one row, with the bit width fixed at compile time so the loop unrolls. Returns
    /// a mask with bit `z` set where voxel `z` is solid.
    #[inline]
    fn unpack_row<const LOG_BITS: u32>(&self, row: usize, out: &mut [Voxel; CS]) -> u64 {
        debug_assert_eq!(LOG_BITS, self.log_bits);
        let per_word = 64 >> LOG_BITS;
        let mask = (1u64 << (1 << LOG_BITS)) - 1;
        let words = &self.words[row << LOG_BITS..(row + 1) << LOG_BITS];
        for (out, &word) in out.chunks_mut(per_word).zip(words) {
            for (j, o) in out.iter_mut().enumerate() {
                *o = self.palette[((word >> (j << LOG_BITS)) & mask) as usize];
            }
        }
        solid_mask(out)
    }
    /// Doubles the bits per voxel.
    fn grow(&mut self) {
        assert!(
            self.log_bits < 4,
            "a chunk can't hold more than 65536 materials"
        );
        let mut grown = Self {
            palette: Vec::new(),
            counts: Vec::new(),
            log_bits: self.log_bits + 1,
            words: vec![0; Self::words_for(self.log_bits + 1)],
        };
        for i in 0..CS3 {
            grown.set_index(i, self.get_index(i));
        }
        self.log_bits = grown.log_bits;
        self.words = grown.words;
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
        if self.palette.len() > 1 << (1 << self.log_bits) {
            self.grow();
        }
        self.palette.len() - 1
    }
}

/// A mask with bit `z` set where `row[z]` is solid.
#[inline]
fn solid_mask(row: &[Voxel; CS]) -> u64 {
    let mut mask = 0;
    for (z, &v) in row.iter().enumerate() {
        mask |= u64::from(v != AIR) << z;
    }
    mask
}

impl Chunk {
    /// A chunk of air.
    pub const AIR: Chunk = Chunk::Uniform(AIR);

    /// Builds a chunk from `CS3` voxels in [`index`] order.
    pub fn from_dense(voxels: &[Voxel]) -> Self {
        assert_eq!(voxels.len(), CS3);
        let mut palette: Vec<Voxel> = Vec::new();
        let mut counts: Vec<u32> = Vec::new();
        let mut indices: Vec<u16> = Vec::with_capacity(CS3);
        let mut last = (voxels[0], usize::MAX);
        for &v in voxels {
            let p = if last.0 == v && last.1 != usize::MAX {
                last.1
            } else {
                let p = match palette.iter().position(|&e| e == v) {
                    Some(p) => p,
                    None => {
                        palette.push(v);
                        counts.push(0);
                        palette.len() - 1
                    }
                };
                last = (v, p);
                p
            };
            counts[p] += 1;
            indices.push(p as u16);
        }
        if palette.len() == 1 {
            return Chunk::Uniform(palette[0]);
        }
        let mut log_bits = 0;
        while palette.len() > 1 << (1 << log_bits) {
            log_bits += 1;
        }
        let mut paletted = Paletted {
            palette,
            counts,
            log_bits,
            words: vec![0; Paletted::words_for(log_bits)],
        };
        for (i, &p) in indices.iter().enumerate() {
            paletted.set_index(i, p as usize);
        }
        Chunk::Paletted(Box::new(paletted))
    }

    /// The voxel at index `i`.
    #[inline]
    pub fn get(&self, i: usize) -> Voxel {
        match self {
            Chunk::Uniform(v) => *v,
            Chunk::Paletted(p) => p.palette[p.get_index(i)],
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
        let old = p.get_index(i);
        if p.palette[old] == voxel {
            return false;
        }
        p.counts[old] -= 1;
        let new = p.find_or_insert(voxel);
        p.counts[new] += 1;
        p.set_index(i, new);
        if p.counts[new] == CS3 as u32 {
            *self = Chunk::Uniform(voxel);
        }
        true
    }

    /// Writes row `(x, y, 0..62)` into `out`. Returns a mask with bit `z` set where voxel `z`
    /// is solid.
    #[inline]
    pub fn unpack_row(&self, x: usize, y: usize, out: &mut [Voxel; CS]) -> u64 {
        let row = x + y * CS;
        match self {
            Chunk::Uniform(v) => {
                out.fill(*v);
                if *v == AIR { 0 } else { (1 << CS) - 1 }
            }
            Chunk::Paletted(p) => match p.log_bits {
                0 => p.unpack_row::<0>(row, out),
                1 => p.unpack_row::<1>(row, out),
                2 => p.unpack_row::<2>(row, out),
                3 => p.unpack_row::<3>(row, out),
                _ => p.unpack_row::<4>(row, out),
            },
        }
    }

    /// Writes all `CS3` voxels into `out` in [`index`] order.
    pub fn unpack(&self, out: &mut [Voxel]) {
        assert_eq!(out.len(), CS3);
        for (row, out) in out.chunks_mut(CS).enumerate() {
            self.unpack_row(row % CS, row / CS, out.try_into().unwrap());
        }
    }

    /// Bits per voxel: 0 for a uniform chunk.
    pub fn bits(&self) -> u32 {
        match self {
            Chunk::Uniform(_) => 0,
            Chunk::Paletted(p) => 1 << p.log_bits,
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
                    + p.words.capacity() * size_of::<u64>()
            }
        }
    }

    /// A simple byte encoding, used to measure how well chunks compress.
    pub fn to_bytes(&self) -> Vec<u8> {
        match self {
            Chunk::Uniform(v) => {
                let mut out = vec![0];
                out.extend_from_slice(&v.to_le_bytes());
                out
            }
            Chunk::Paletted(p) => {
                let mut out = vec![1, p.log_bits as u8];
                out.extend_from_slice(&(p.palette.len() as u32).to_le_bytes());
                for v in &p.palette {
                    out.extend_from_slice(&v.to_le_bytes());
                }
                for w in &p.words {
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
        let mut dense = vec![AIR; CS3];
        let mut seed = 1;
        // 300 materials forces the palette through every width up to 16 bits.
        for step in 0..20_000 {
            let i = (rng(&mut seed) % CS3 as u64) as usize;
            let v = (rng(&mut seed) % (1 + (step / 60) as u64)) as Voxel;
            assert_eq!(chunk.set(i, v), dense[i] != v);
            dense[i] = v;
        }
        assert_eq!(chunk.bits(), 16);
        for (i, &v) in dense.iter().enumerate() {
            assert_eq!(chunk.get(i), v);
        }
        assert_eq!(Chunk::from_dense(&dense), {
            let mut out = vec![AIR; CS3];
            chunk.unpack(&mut out);
            Chunk::from_dense(&out)
        });
    }

    #[test]
    fn collapses_to_uniform() {
        let mut chunk = Chunk::Uniform(3);
        assert!(chunk.set(index(1, 2, 3), 7));
        assert_eq!(chunk.bits(), 1);
        assert!(chunk.set(index(1, 2, 3), 3));
        assert_eq!(chunk, Chunk::Uniform(3));
    }

    #[test]
    fn from_dense_round_trips() {
        let dense: Vec<Voxel> = (0..CS3).map(|i| (i % 5) as Voxel).collect();
        let chunk = Chunk::from_dense(&dense);
        assert_eq!(chunk.bits(), 4);
        assert_eq!(chunk.palette_len(), 5);
        let mut out = vec![AIR; CS3];
        chunk.unpack(&mut out);
        assert_eq!(out, dense);
        assert_eq!(Chunk::from_dense(&vec![9; CS3]), Chunk::Uniform(9));
    }
}
