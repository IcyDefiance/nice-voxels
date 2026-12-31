//! The hills as a wasm component, whose interface is in `wit/terrain.wit`.

use std::sync::OnceLock;

use hills::Hills;
use nice_voxels_world::{CHUNK_VOLUME, ChunkPos, Voxel};

wit_bindgen::generate!({ path: "wit", world: "terrain" });

static HILLS: OnceLock<Hills> = OnceLock::new();

struct Component;

impl Guest for Component {
    fn start(seed: u64, relief: f32) {
        HILLS.get_or_init(|| Hills::new(seed, relief, [1, 2, 3, 4].map(Voxel::from_number)));
    }

    fn nothing() {}

    fn chunk_dense(level: u32, x: i32, y: i32, z: i32) -> Vec<u16> {
        let hills = HILLS.get().expect("the host calls `start` first");
        // The interface takes numbers, and `Voxel` is one.
        let mut numbers = vec![0; CHUNK_VOLUME];
        let voxels = bytemuck::TransparentWrapper::wrap_slice_mut(&mut numbers);

        match hills.fill(level, ChunkPos::new(x, y, z), voxels) {
            Some(voxel) => vec![voxel.number()],
            None => numbers,
        }
    }
}

export!(Component);
