//! The game's `crates/base/src/terrain.rs`, without its tests, plus ways to get at
//! its steps.
//!
//! A mod would fill a buffer with voxels, and leave storing them to the game. `Hills::chunk` does
//! both, so it can't show what each costs. [`Hills::fill`] is only the first part.

include!(concat!(env!("OUT_DIR"), "/terrain.rs"));

/// The heights in a column of chunks, and then the lowest and the highest of them.
pub const COLUMN_LEN: usize = CHUNK_AREA + 2;

impl Hills {
    /// Writes a chunk's voxels to `out`, or returns the material if there's only one.
    pub fn fill(&self, level: u32, pos: ChunkPos, out: &mut [Voxel]) -> Option<Voxel> {
        let map = self.height_map(level, pos.x, pos.z);
        self.fill_with(level, pos.y, &map.heights, map.min, map.max, out)
    }

    /// The same, from the heights of the chunk's column.
    pub fn fill_from(
        &self,
        level: u32,
        chunk_y: i32,
        column: &[i32; COLUMN_LEN],
        out: &mut [Voxel],
    ) -> Option<Voxel> {
        let (heights, limits) = column.split_first_chunk().expect("it's longer");
        let (min, max) = (limits[0], limits[1]);
        self.fill_with(level, chunk_y, heights, min, max, out)
    }

    fn fill_with(
        &self,
        level: u32,
        chunk_y: i32,
        heights: &[i32; CHUNK_AREA],
        min: i32,
        max: i32,
        out: &mut [Voxel],
    ) -> Option<Voxel> {
        let step = 1 << level;
        let bottom = voxel_centre(level, chunk_y, 0);
        let top = voxel_centre(level, chunk_y, CHUNK_SIZE - 1);

        if bottom >= max {
            return Some(AIR);
        }
        if top + step < min && top < min - DIRT_DEPTH {
            return Some(self.materials.stone);
        }

        let materials = self.materials;
        for (y, layer) in out.chunks_exact_mut(CHUNK_AREA).enumerate() {
            let wy = voxel_centre(level, chunk_y, y);
            for (voxel, &height) in layer.iter_mut().zip(heights) {
                *voxel = materials.at(wy, height, step);
            }
        }
        None
    }

    /// Works out the heights of a column of chunks, without the cache.
    pub fn heights(&self, level: u32, x: i32, z: i32) -> [i32; COLUMN_LEN] {
        let mut column = [0; COLUMN_LEN];
        for (i, height) in column[..CHUNK_AREA].iter_mut().enumerate() {
            let x = voxel_centre(level, x, i / CHUNK_SIZE);
            let z = voxel_centre(level, z, i % CHUNK_SIZE);
            *height = self.height_at_level(level, x, z);
        }
        let heights = &column[..CHUNK_AREA];
        let limits = [
            *heights.iter().min().unwrap(),
            *heights.iter().max().unwrap(),
        ];
        column[CHUNK_AREA..].copy_from_slice(&limits);
        column
    }

    /// Like [`ChunkSource::face_mask`], from the heights of the chunk's column.
    pub fn face_mask_from(
        &self,
        level: u32,
        chunk_y: i32,
        face: Face,
        heights: &[i32; COLUMN_LEN],
    ) -> FaceMask {
        FaceMask::from_fn(face, |p| {
            voxel_centre(level, chunk_y, p.y) < heights[p.z + p.x * CHUNK_SIZE]
        })
    }
}
