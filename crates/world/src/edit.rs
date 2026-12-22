//! Edit commands: the one way the world changes.
//!
//! Player input, and later the server, describe every change as an [`EditCommand`], and
//! [`EditedWorld::apply`](crate::EditedWorld::apply) carries it out. Commands are plain data, so
//! they can be sent over the network or saved as they are.

use std::fmt;

use glam::IVec3;

use crate::chunk::{AIR, Voxel};
use crate::material::PLACEABLE;
use crate::world::{BLOCK, VoxelPos};

/// The voxels an edit changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditShape {
    /// One 0.25 m voxel.
    Voxel(VoxelPos),
    /// The 4×4×4 voxels of a 1 m cell, given in 1 m cells.
    Block(IVec3),
}

impl EditShape {
    /// The 1 m cell holding voxel `p`.
    pub fn block_of(p: VoxelPos) -> IVec3 {
        p.div_euclid(IVec3::splat(BLOCK))
    }

    /// The voxels covered, from `min` (inclusive) to `max` (exclusive).
    pub fn bounds(self) -> (VoxelPos, VoxelPos) {
        match self {
            EditShape::Voxel(p) => (p, p + 1),
            EditShape::Block(cell) => (cell * BLOCK, cell * BLOCK + BLOCK),
        }
    }
}

/// What an edit does to each voxel of its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EditOp {
    /// Fills the air voxels with a material. Solid voxels are left as they are.
    Place(Voxel),
    /// Turns every voxel to air.
    Remove,
}

impl EditOp {
    /// The new value of a voxel that was `old`.
    #[inline]
    pub fn apply(self, old: Voxel) -> Voxel {
        match self {
            EditOp::Place(v) if old == AIR => v,
            EditOp::Place(_) => old,
            EditOp::Remove => AIR,
        }
    }
}

/// A change to the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct EditCommand {
    pub shape: EditShape,
    pub op: EditOp,
}

impl EditCommand {
    /// Checks the parts of a command that don't depend on who sent it. Whether the player can
    /// reach the shape is for the caller to check.
    pub fn validate(&self) -> Result<(), EditError> {
        match self.op {
            EditOp::Place(AIR) => Err(EditError::PlaceAir),
            EditOp::Place(v) if !PLACEABLE.contains(&v) => Err(EditError::UnknownMaterial(v)),
            _ => Ok(()),
        }
    }
}

/// Why a command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// Placing air; use [`EditOp::Remove`].
    PlaceAir,
    /// A material that can't be placed.
    UnknownMaterial(Voxel),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::PlaceAir => write!(f, "can't place air"),
            EditError::UnknownMaterial(v) => write!(f, "material {v} can't be placed"),
        }
    }
}

impl std::error::Error for EditError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::{STONE, WOOD};

    #[test]
    fn place_fills_only_air() {
        assert_eq!(EditOp::Place(WOOD).apply(AIR), WOOD);
        assert_eq!(EditOp::Place(WOOD).apply(STONE), STONE);
        assert_eq!(EditOp::Remove.apply(STONE), AIR);
    }

    #[test]
    fn block_bounds_follow_the_1m_grid() {
        assert_eq!(
            EditShape::block_of(IVec3::new(-1, 4, 7)),
            IVec3::new(-1, 1, 1)
        );
        let (min, max) = EditShape::Block(IVec3::new(-1, 0, 2)).bounds();
        assert_eq!((min, max), (IVec3::new(-4, 0, 8), IVec3::new(0, 4, 12)));
    }

    #[test]
    fn validation() {
        let at = EditShape::Voxel(IVec3::ZERO);
        let cmd = |op| EditCommand { shape: at, op };
        assert_eq!(cmd(EditOp::Place(STONE)).validate(), Ok(()));
        assert_eq!(cmd(EditOp::Remove).validate(), Ok(()));
        assert_eq!(cmd(EditOp::Place(AIR)).validate(), Err(EditError::PlaceAir));
        assert_eq!(
            cmd(EditOp::Place(999)).validate(),
            Err(EditError::UnknownMaterial(999))
        );
    }
}
