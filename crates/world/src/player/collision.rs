//! Boxes that move through the voxel grid until they touch something.

use glam::DVec3;

use super::feel::{CROUCHED_HEIGHT, HEIGHT, WIDTH};
use crate::{ChunkSource, EditCommand, EditOp, VOXEL_SIZE, VoxelPos};

/// How far, in voxels, a box may reach into a voxel and still count as only touching it. Covers
/// rounding, even at the edge of the world.
pub(super) const TOUCHING: f64 = 1e-5;

/// What bodies collide with. Machines and the like can be added to the world's voxels with an
/// implementation that also checks their boxes.
pub trait Solids {
    /// Whether anything is solid from voxel `min` (inclusive) to `max` (exclusive).
    fn blocked(&self, min: VoxelPos, max: VoxelPos) -> bool;

    /// The height, in voxels, below which all untouched ground is solid.
    fn solid_below(&self) -> i32;
}

impl<T: ChunkSource + ?Sized> Solids for T {
    fn blocked(&self, min: VoxelPos, max: VoxelPos) -> bool {
        self.any_solid(min, max)
    }

    fn solid_below(&self) -> i32 {
        self.surface_range().start
    }
}

/// The box a player takes up, in metres.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Body {
    pub min: DVec3,
    pub max: DVec3,
}

impl Body {
    /// The body of a player whose feet are at `feet`, in the middle of its underside.
    pub fn new(feet: DVec3, crouching: bool) -> Self {
        let height = if crouching { CROUCHED_HEIGHT } else { HEIGHT };
        let half = WIDTH / 2.0;
        Self {
            min: feet - DVec3::new(half, 0.0, half),
            max: feet + DVec3::new(half, height, half),
        }
    }

    /// The voxels it reaches into, from the first (inclusive) to the second (exclusive).
    pub fn voxels(&self) -> (VoxelPos, VoxelPos) {
        let min = (self.min / VOXEL_SIZE + TOUCHING).floor().as_ivec3();
        let max = (self.max / VOXEL_SIZE - TOUCHING).ceil().as_ivec3();
        (min, max)
    }

    /// Whether nothing solid is inside it. Touching something is fine.
    pub fn is_free(&self, solids: &impl Solids) -> bool {
        let (min, max) = self.voxels();
        !solids.blocked(min, max)
    }

    /// Whether `command` would put voxels into this body.
    pub fn is_filled_by(&self, command: &EditCommand) -> bool {
        let (min, max) = self.voxels();
        let (from, to) = command.shape.bounds();
        matches!(command.op, EditOp::Place(_)) && from.cmplt(max).all() && min.cmplt(to).all()
    }

    /// How far the body gets along `axis` when it tries to move by `distance`: less if something
    /// solid is in the way. It checks every layer of voxels it crosses, so it can't skip over a
    /// thin wall at any speed.
    pub(super) fn sweep(&self, solids: &impl Solids, axis: usize, distance: f64) -> f64 {
        let (mut min, mut max) = self.voxels();
        let forward = distance > 0.0;

        // The voxels between the leading side and where it wants to go.
        let side = if forward {
            self.max[axis]
        } else {
            self.min[axis]
        };
        let target = (side + distance) / VOXEL_SIZE;
        if forward {
            min[axis] = max[axis];
            max[axis] = (target - TOUCHING).ceil() as i32;
        } else {
            max[axis] = min[axis];
            min[axis] = (target + TOUCHING).floor() as i32;
        }
        if min[axis] >= max[axis] || !solids.blocked(min, max) {
            return distance;
        }

        // Something is in the way, so find the nearest layer that has it.
        let mut layers = min[axis]..max[axis];
        let blocked = |&layer: &i32| {
            let (mut min, mut max) = (min, max);
            (min[axis], max[axis]) = (layer, layer + 1);
            solids.blocked(min, max)
        };
        let boundary = if forward {
            layers.find(blocked)
        } else {
            layers.rfind(blocked).map(|layer| layer + 1)
        };
        let Some(boundary) = boundary else {
            return distance;
        };

        // Never backwards, however the numbers round.
        let gap = f64::from(boundary) * VOXEL_SIZE - side;
        if forward { gap.max(0.0) } else { gap.min(0.0) }
    }
}
