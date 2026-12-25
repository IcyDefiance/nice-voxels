//! Bit-packed storage for a chunk's palette indices.

use crate::chunk::{CHUNK_AREA, CHUNK_SIZE, CHUNK_VOLUME, Voxel};

/// One small integer per voxel of a chunk, packed into `u64` words.
///
/// Each row of 62 voxels (one `x, y`) starts on a new word. At `b` bits per voxel a row takes
/// exactly `b` words, with two voxels' worth of bits spare, so rows unpack without straddling
/// words.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct PackedIndices {
    /// log2 of the bits per voxel: 0 to 4, so 1, 2, 4, 8 or 16 bits. Power-of-two widths mean
    /// no index spans two words.
    log_bits: u32,
    words: Vec<u64>,
}

impl PackedIndices {
    /// All zeros, using the narrowest width that can hold `values` different indices.
    pub fn zeroed(values: usize) -> Self {
        let mut log_bits = 0;
        while values > 1 << (1 << log_bits) {
            log_bits += 1;
        }
        Self::with_log_bits(log_bits)
    }

    fn with_log_bits(log_bits: u32) -> Self {
        assert!(log_bits <= 4, "indices can't be wider than 16 bits");
        Self {
            log_bits,
            words: vec![0; CHUNK_AREA << log_bits],
        }
    }

    /// Bits per voxel.
    pub fn bits(&self) -> u32 {
        1 << self.log_bits
    }

    /// How many different indices fit at the current width.
    pub fn capacity(&self) -> usize {
        1 << self.bits()
    }

    /// The packed words.
    pub fn words(&self) -> &[u64] {
        &self.words
    }

    /// Heap bytes owned.
    pub fn heap_bytes(&self) -> usize {
        self.words.capacity() * size_of::<u64>()
    }

    /// The word and bit shift of voxel `i`.
    #[inline]
    fn locate(&self, i: usize) -> (usize, usize) {
        let (row, z) = (i / CHUNK_SIZE, i % CHUNK_SIZE);
        let per_word_shift = 6 - self.log_bits;
        let word = (row << self.log_bits) + (z >> per_word_shift);
        let shift = (z & ((1 << per_word_shift) - 1)) << self.log_bits;
        (word, shift)
    }

    /// The index stored for voxel `i`.
    #[inline]
    pub fn get(&self, i: usize) -> usize {
        let (word, shift) = self.locate(i);
        let mask = (1u64 << self.bits()) - 1;
        ((self.words[word] >> shift) & mask) as usize
    }

    /// Stores `value` for voxel `i`. It must be less than [`Self::capacity`].
    #[inline]
    pub fn set(&mut self, i: usize, value: usize) {
        debug_assert!(value < self.capacity());
        let (word, shift) = self.locate(i);
        let mask = (1u64 << self.bits()) - 1;
        let word = &mut self.words[word];
        *word = (*word & !(mask << shift)) | ((value as u64) << shift);
    }

    /// Doubles the bits per voxel, keeping every index.
    pub fn grow(&mut self) {
        let mut grown = Self::with_log_bits(self.log_bits + 1);
        for i in 0..CHUNK_VOLUME {
            grown.set(i, self.get(i));
        }
        *self = grown;
    }

    /// Looks up each index of a row in `palette` and writes the results to `out`.
    #[inline]
    pub fn unpack_row(&self, row: usize, palette: &[Voxel], out: &mut [Voxel; CHUNK_SIZE]) {
        match self.log_bits {
            0 => self.unpack_row_at::<0>(row, palette, out),
            1 => self.unpack_row_at::<1>(row, palette, out),
            2 => self.unpack_row_at::<2>(row, palette, out),
            3 => self.unpack_row_at::<3>(row, palette, out),
            _ => self.unpack_row_at::<4>(row, palette, out),
        }
    }

    /// [`Self::unpack_row`] with the width fixed at compile time, so the loop unrolls.
    #[inline]
    fn unpack_row_at<const LOG_BITS: u32>(
        &self,
        row: usize,
        palette: &[Voxel],
        out: &mut [Voxel; CHUNK_SIZE],
    ) {
        debug_assert_eq!(LOG_BITS, self.log_bits);
        let per_word = 64 >> LOG_BITS;
        let mask = (1u64 << (1 << LOG_BITS)) - 1;
        let words = &self.words[row << LOG_BITS..(row + 1) << LOG_BITS];
        for (out, &word) in out.chunks_mut(per_word).zip(words) {
            for (j, o) in out.iter_mut().enumerate() {
                *o = palette[((word >> (j << LOG_BITS)) & mask) as usize];
            }
        }
    }

    /// Stores a whole row of indices at once. Each must be less than [`Self::capacity`].
    #[inline]
    pub fn pack_row(&mut self, row: usize, values: &[u16; CHUNK_SIZE]) {
        match self.log_bits {
            0 => self.pack_row_at::<0>(row, values),
            1 => self.pack_row_at::<1>(row, values),
            2 => self.pack_row_at::<2>(row, values),
            3 => self.pack_row_at::<3>(row, values),
            _ => self.pack_row_at::<4>(row, values),
        }
    }

    /// [`Self::pack_row`] with the width fixed at compile time.
    #[inline]
    fn pack_row_at<const LOG_BITS: u32>(&mut self, row: usize, values: &[u16; CHUNK_SIZE]) {
        debug_assert_eq!(LOG_BITS, self.log_bits);
        let per_word = 64 >> LOG_BITS;
        let words = &mut self.words[row << LOG_BITS..(row + 1) << LOG_BITS];
        for (word, values) in words.iter_mut().zip(values.chunks(per_word)) {
            *word = values
                .iter()
                .enumerate()
                .fold(0, |w, (j, &v)| w | u64::from(v) << (j << LOG_BITS));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::AIR;

    #[test]
    fn picks_the_narrowest_width() {
        for (values, bits) in [(1, 1), (2, 1), (3, 2), (5, 4), (16, 4), (17, 8), (257, 16)] {
            assert_eq!(PackedIndices::zeroed(values).bits(), bits);
        }
    }

    #[test]
    fn keeps_indices_through_every_width() {
        let mut packed = PackedIndices::zeroed(2);
        for i in 0..CHUNK_VOLUME {
            packed.set(i, i % 2);
        }
        for bits in [1, 2, 4, 8, 16] {
            assert_eq!(packed.bits(), bits);
            assert!((0..CHUNK_VOLUME).all(|i| packed.get(i) == i % 2));
            let palette = [7, 9].map(Voxel::from_number);
            let mut row = [AIR; CHUNK_SIZE];
            packed.unpack_row(CHUNK_AREA - 1, &palette, &mut row);
            assert!(row.iter().enumerate().all(|(z, &v)| v == palette[z % 2]));
            if bits < 16 {
                packed.grow();
            }
        }
    }
}
