//! Bit-packed storage for a chunk's palette indices.
//!
//! A chunk has 238,328 voxels, but usually only a few materials. So it keeps a list of those, its
//! palette, and each voxel only stores a position in that list:
//!
//! ```text
//! palette: [air, stone, dirt]    kept by `Paletted`
//! voxels:  0 0 1 1 1 2 …         kept here, at 2 bits each
//! ```
//!
//! The more materials, the wider the indices:
//!
//! | Bits per voxel | Materials | Memory per chunk |
//! | -------------- | --------- | ---------------- |
//! | 1              | 2         | 31 kB            |
//! | 2              | 4         | 62 kB            |
//! | 4              | 16        | 123 kB           |
//! | 8              | 256       | 246 kB           |
//! | 16             | 65,536    | 492 kB           |
//!
//! These widths all divide 64, so no index spans two words. Five materials would fit in 3 bits, but
//! using 4 keeps reading simple and fast.
//!
//! Each row of 62 voxels (one `x, y`) starts on a new word, as the mesher reads whole rows. At `b`
//! bits per voxel a row takes exactly `b` words, and leaves room for two more voxels, about 3%.

use crate::chunk::{CHUNK_AREA, CHUNK_SIZE, Voxel};

/// Where the index of a voxel is stored.
struct Location {
    /// Which of the `words` it's in.
    word: usize,
    /// How many bits come before it in that word.
    shift: usize,
}

/// One small integer per voxel of a chunk, packed into `u64` words. The [module docs](self) show
/// the layout.
#[derive(Clone, Debug)]
pub(crate) struct PackedIndices {
    /// log2 of the bits per voxel: 0 to 4, so 1, 2, 4, 8 or 16 bits.
    log_bits: u32,
    words: Vec<u64>,
}

impl PackedIndices {
    /// All zeros, using the narrowest width that can hold `values` different indices.
    pub fn zeroed(values: usize) -> Self {
        let bits = [1u32, 2, 4, 8, 16]
            .into_iter()
            .find(|bits| values <= 1 << bits)
            .expect("indices can't be wider than 16 bits");

        Self::with_log_bits(bits.ilog2())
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

    /// Where the index of voxel `z` of a row is.
    #[inline]
    fn locate(&self, row: usize, z: usize) -> Location {
        let bit = z << self.log_bits;

        Location {
            word: (row << self.log_bits) + bit / 64,
            shift: bit % 64,
        }
    }

    /// The index stored for voxel `z` of a row.
    #[inline]
    pub fn get(&self, row: usize, z: usize) -> usize {
        let Location { word, shift } = self.locate(row, z);
        let mask = (1u64 << self.bits()) - 1;
        ((self.words[word] >> shift) & mask) as usize
    }

    /// Stores `value` for voxel `z` of a row. It must be less than [`Self::capacity`].
    #[inline]
    pub fn set(&mut self, row: usize, z: usize, value: usize) {
        debug_assert!(value < self.capacity());

        let Location { word, shift } = self.locate(row, z);
        let mask = (1u64 << self.bits()) - 1;
        let word = &mut self.words[word];
        *word = (*word & !(mask << shift)) | ((value as u64) << shift);
    }

    /// Doubles the bits per voxel, keeping every index.
    pub fn grow(&mut self) {
        let mut grown = Self::with_log_bits(self.log_bits + 1);
        for row in 0..CHUNK_AREA {
            for z in 0..CHUNK_SIZE {
                grown.set(row, z, self.get(row, z));
            }
        }
        *self = grown;
    }

    /// Looks up each index of a row in `palette` and writes the results to `out`.
    #[inline]
    pub fn unpack_row(&self, row: usize, palette: &[Voxel], out: &mut [Voxel; CHUNK_SIZE]) {
        match self.bits() {
            1 => self.unpack_row_at::<1>(row, palette, out),
            2 => self.unpack_row_at::<2>(row, palette, out),
            4 => self.unpack_row_at::<4>(row, palette, out),
            8 => self.unpack_row_at::<8>(row, palette, out),
            _ => self.unpack_row_at::<16>(row, palette, out),
        }
    }

    /// [`Self::unpack_row`] with the width fixed at compile time, which makes it about twice as fast.
    #[inline]
    fn unpack_row_at<const BITS: usize>(
        &self,
        row: usize,
        palette: &[Voxel],
        out: &mut [Voxel; CHUNK_SIZE],
    ) {
        debug_assert_eq!(BITS, self.bits() as usize);

        let mask = (1 << BITS) - 1;
        let words = &self.words[row * BITS..][..BITS];

        for (out, &word) in out.chunks_mut(64 / BITS).zip(words) {
            for (j, o) in out.iter_mut().enumerate() {
                *o = palette[(word >> (j * BITS) & mask) as usize];
            }
        }
    }

    /// Stores a whole row of indices at once. Each must be less than [`Self::capacity`].
    #[inline]
    pub fn pack_row(&mut self, row: usize, values: &[u16; CHUNK_SIZE]) {
        debug_assert!(values.iter().all(|&v| usize::from(v) < self.capacity()));

        match self.bits() {
            1 => self.pack_row_at::<1>(row, values),
            2 => self.pack_row_at::<2>(row, values),
            4 => self.pack_row_at::<4>(row, values),
            8 => self.pack_row_at::<8>(row, values),
            _ => self.pack_row_at::<16>(row, values),
        }
    }

    /// [`Self::pack_row`] with the width fixed at compile time, which makes it at least twice as
    /// fast.
    #[inline]
    fn pack_row_at<const BITS: usize>(&mut self, row: usize, values: &[u16; CHUNK_SIZE]) {
        debug_assert_eq!(BITS, self.bits() as usize);

        let words = &mut self.words[row * BITS..][..BITS];

        for (word, values) in words.iter_mut().zip(values.chunks(64 / BITS)) {
            // From the last voxel to the first, as each step moves the ones before it up.
            *word = values
                .iter()
                .rev()
                .fold(0, |word, &v| word << BITS | u64::from(v));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::chunk::{AIR, CHUNK_VOLUME};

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
            packed.set(i / CHUNK_SIZE, i % CHUNK_SIZE, i % 2);
        }
        for bits in [1, 2, 4, 8, 16] {
            assert_eq!(packed.bits(), bits);
            assert!((0..CHUNK_VOLUME).all(|i| packed.get(i / CHUNK_SIZE, i % CHUNK_SIZE) == i % 2));
            let palette = [7, 9].map(Voxel::from_number);
            let mut row = [AIR; CHUNK_SIZE];
            packed.unpack_row(CHUNK_AREA - 1, &palette, &mut row);
            assert!(row.iter().enumerate().all(|(z, &v)| v == palette[z % 2]));
            if bits < 16 {
                packed.grow();
            }
        }
    }

    #[test]
    fn packs_whole_rows_at_every_width() {
        for bits in [1, 2, 4, 8, 16] {
            let max = (1 << bits) - 1;
            let palette: Vec<Voxel> = (0..=max as u16).map(Voxel::from_number).collect();
            // Varied values, up to the largest that fits.
            let mut values = std::array::from_fn(|z| ((z * 40_503) & max) as u16);
            values[40] = max as u16;

            let mut packed = PackedIndices::zeroed(palette.len());
            assert_eq!(packed.bits(), bits);
            packed.pack_row(5, &values);

            let mut row = [AIR; CHUNK_SIZE];
            packed.unpack_row(5, &palette, &mut row);
            assert_eq!(row.map(Voxel::number), values);

            // The other rows are still empty.
            let expected = |i| match i / CHUNK_SIZE {
                5 => usize::from(values[i % CHUNK_SIZE]),
                _ => 0,
            };
            assert!(
                (0..CHUNK_VOLUME)
                    .all(|i| packed.get(i / CHUNK_SIZE, i % CHUNK_SIZE) == expected(i))
            );
        }
    }
}
