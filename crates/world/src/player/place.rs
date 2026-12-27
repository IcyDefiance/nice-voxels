//! Finding room for a player: where to start, and out of solid voxels.

use std::sync::LazyLock;

use glam::{DVec3, IVec3};
use rustc_hash::FxHashMap;

use super::{
    collision::{Body, Solids, TOUCHING},
    walk::PlayerState,
};
use crate::{CHUNK_SIZE, ChunkSource, EditedWorld, VOXEL_SIZE};

/// [`CHUNK_SIZE`] for calculations with positions.
const SIZE: i32 = CHUNK_SIZE as i32;

/// How far to look for the nearest free spot, in metres.
const SEARCH: f64 = 1.5;
/// Distance between the spots tried sideways, in metres. Less than the room the body has in the
/// narrowest gap it fits in.
const SEARCH_STEP: f64 = VOXEL_SIZE / 2.0;

/// How far from the origin to look for a place to start, in voxels: 64 m.
const SPAWN_RADIUS: i32 = 256;
/// Distance between the places tried, in voxels.
const SPAWN_STEP: i32 = 4;
/// How far a starting place may be from the height of the untouched ground, in voxels: 2 m. Keeps
/// players out of pits and off towers.
const SPAWN_HEIGHT: i32 = 8;

/// Moves a player who is inside something solid to the nearest place with room, crouching if that's
/// enough. A player who is buried deeper comes out above.
pub fn free_spot(state: PlayerState, solids: &impl Solids) -> PlayerState {
    let free = |feet, crouching| Body::new(feet, crouching).is_free(solids);
    let at = |feet, crouching| PlayerState {
        crouching,
        ..PlayerState::at(feet)
    };
    if free(state.feet, true) {
        return at(state.feet, true);
    }

    // Whole voxels up and down, as that's where floors are.
    let bottom = (state.feet.y / VOXEL_SIZE - TOUCHING).ceil();
    let base = state.feet.with_y(bottom * VOXEL_SIZE);
    let mut near = NEAR_SPOTS.iter().map(|offset| base + offset);
    if let Some(feet) = near.find(|&feet| free(feet, false)) {
        return at(feet, false);
    }

    // Straight up, from where there can be room.
    let mut height = bottom.max(f64::from(solids.solid_below()));
    loop {
        let feet = base.with_y(height * VOXEL_SIZE);
        if free(feet, false) {
            return at(feet, false);
        }
        height += 1.0;
    }
}

/// Places to try around a stuck player, nearest first.
static NEAR_SPOTS: LazyLock<Vec<DVec3>> = LazyLock::new(|| {
    let sideways = (SEARCH / SEARCH_STEP) as i32;
    let upwards = (SEARCH / VOXEL_SIZE) as i32;
    let mut spots = Vec::new();
    for y in -upwards..=upwards {
        for x in -sideways..=sideways {
            for z in -sideways..=sideways {
                let across = DVec3::new(f64::from(x), 0.0, f64::from(z)) * SEARCH_STEP;
                spots.push(across + DVec3::Y * f64::from(y) * VOXEL_SIZE);
            }
        }
    }
    spots.sort_by(|a, b| a.length_squared().total_cmp(&b.length_squared()));
    spots
});

/// Where a new player's feet go: on the ground near the origin, under open sky, and neither in a
/// pit nor on a tower. If players have changed everything there, on top of whatever is at the
/// origin.
pub fn spawn_point(world: &EditedWorld) -> DVec3 {
    let sky = world.surface_range().end;
    let edited = edited_tops(world);
    let ground = |x: i32, z: i32| {
        // The body can be in up to four columns of chunks.
        let corners = [(-1, -1), (-1, 1), (1, -1), (1, 1)];
        let tops = corners.iter().filter_map(|(dx, dz)| {
            edited.get(&((x + dx).div_euclid(SIZE), (z + dz).div_euclid(SIZE)))
        });
        top(world, x, z, tops.copied().fold(sky, i32::max))
    };
    let is_good = |x: i32, y: i32, z: i32| {
        let untouched = top(world.generated(), x, z, sky);
        (y - untouched).abs() <= SPAWN_HEIGHT && has_ground_around(world, x, y, z)
    };
    let feet = |x: i32, y: i32, z: i32| {
        (IVec3::new(x, y, z).as_dvec3() + DVec3::new(0.5, 0.0, 0.5)) * VOXEL_SIZE
    };

    for (x, z) in (0..=SPAWN_RADIUS / SPAWN_STEP).flat_map(ring) {
        let (x, z) = (x * SPAWN_STEP, z * SPAWN_STEP);
        let y = ground(x, z);
        if is_good(x, y, z) {
            return feet(x, y, z);
        }
    }
    feet(0, ground(0, 0), 0)
}

/// The top of the highest edited chunk in each column of chunks, in voxels.
fn edited_tops(world: &EditedWorld) -> FxHashMap<(i32, i32), i32> {
    let mut tops = FxHashMap::default();
    for node in world.edited_nodes().iter().filter(|node| node.level == 0) {
        let top = tops.entry((node.pos.x, node.pos.z)).or_insert(i32::MIN);
        *top = (*top).max((node.pos.y + 1) * SIZE);
    }
    tops
}

/// The outline of a square around `(0, 0)`, `radius` away from it on each side.
fn ring(radius: i32) -> impl Iterator<Item = (i32, i32)> {
    let side = -radius..=radius;
    side.clone()
        .flat_map(move |x| side.clone().map(move |z| (x, z)))
        .filter(move |(x, z)| x.abs().max(z.abs()) == radius)
}

/// Whether there's ground a metre away on all sides too, so that nobody starts on the edge of a pit.
fn has_ground_around(world: &EditedWorld, x: i32, y: i32, z: i32) -> bool {
    [(-4, -4), (-4, 4), (4, -4), (4, 4)].iter().all(|(dx, dz)| {
        let column = IVec3::new(x + dx, y - SPAWN_HEIGHT, z + dz);
        world.any_solid(column, column + IVec3::new(1, SPAWN_HEIGHT, 1))
    })
}

/// The first height, in voxels, with nothing solid from there up to `sky`, under a player standing
/// in the middle of voxel column `(x, z)`.
fn top(source: &dyn ChunkSource, x: i32, z: i32, sky: i32) -> i32 {
    let solid =
        |from, to| source.any_solid(IVec3::new(x - 1, from, z - 1), IVec3::new(x + 2, to, z + 2));

    let mut y = sky;
    // Everything far enough down is solid, so this ends.
    while !solid(y - SIZE, y) {
        y -= SIZE;
    }
    while !solid(y - 1, y) {
        y -= 1;
    }
    y
}
