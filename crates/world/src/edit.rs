//! Edit commands: the one way the world changes.
//!
//! Player input, and later the server, describe every change as an [`EditCommand`], and
//! [`EditedWorld::apply`](crate::EditedWorld::apply) carries it out. Commands are plain data, so
//! they can be sent over the network or saved as they are.

use std::fmt;

use glam::{DVec3, IVec3};
use serde::{Deserialize, Serialize};

use crate::chunk::{AIR, CHUNK_SIZE, Voxel};
use crate::material::MaterialRegistry;
use crate::positions::{BLOCK, ChunkPos, VoxelPos};

/// How far a player can reach, in voxels from their eye: 4.5 m.
pub const REACH: f32 = 18.0;
/// How far from the origin edits may be along each axis, in voxels: about 1,000 km. It keeps
/// position arithmetic far from overflowing.
pub const WORLD_LIMIT: i32 = 1 << 22;

/// Whether every voxel of the full-detail chunk at `pos` is within [`WORLD_LIMIT`], or nearly.
pub(crate) fn chunk_in_limits(pos: ChunkPos) -> bool {
    let limit = IVec3::splat(WORLD_LIMIT / CHUNK_SIZE as i32 + 1);
    pos.cmpge(-limit).all() && pos.cmple(limit).all()
}

/// The voxels an edit changes.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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

    /// Whether it's within [`WORLD_LIMIT`]. Must hold before calling [`bounds`](Self::bounds) on a
    /// shape from an untrusted peer.
    fn in_limits(self) -> bool {
        let (p, limit) = match self {
            EditShape::Voxel(p) => (p, WORLD_LIMIT),
            EditShape::Block(cell) => (cell, WORLD_LIMIT / BLOCK),
        };
        p.cmpge(IVec3::splat(-limit)).all() && p.cmplt(IVec3::splat(limit)).all()
    }

    /// Whether a player whose eye is at `eye`, in voxels, can reach any part of it. The shape must
    /// have passed [`EditCommand::validate`].
    pub fn within_reach(self, eye: DVec3) -> bool {
        let (min, max) = self.bounds();
        let nearest = eye.max(min.as_dvec3()).min(max.as_dvec3());
        // False if `eye` isn't a number.
        eye.distance(nearest) <= f64::from(REACH)
    }
}

/// What an edit does to each voxel of its shape.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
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
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditCommand {
    pub shape: EditShape,
    pub op: EditOp,
}

impl EditCommand {
    /// Checks what must hold for any edit, including those already made. For what a
    /// player asks for, use [`validate_request`](Self::validate_request).
    pub fn validate(&self, materials: &MaterialRegistry) -> Result<(), EditError> {
        if !self.shape.in_limits() {
            return Err(EditError::OutsideWorld);
        }
        match self.op {
            EditOp::Place(AIR) => Err(EditError::PlaceAir),
            EditOp::Place(v) if materials.get(v).is_none() => Err(EditError::UnknownMaterial(v)),
            _ => Ok(()),
        }
    }

    /// [`validate`](Self::validate), and that players can place the material. Whether the player can
    /// reach the shape is for the caller to check.
    pub fn validate_request(&self, materials: &MaterialRegistry) -> Result<(), EditError> {
        self.validate(materials)?;
        match self.op {
            EditOp::Place(v) if !materials.get(v).is_some_and(|m| m.placeable) => {
                Err(EditError::NotPlaceable(v))
            }
            _ => Ok(()),
        }
    }
}

/// Why a command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EditError {
    /// Beyond [`WORLD_LIMIT`].
    OutsideWorld,
    /// Placing air; use [`EditOp::Remove`].
    PlaceAir,
    /// A number without a material.
    UnknownMaterial(Voxel),
    /// A material that players can't place.
    NotPlaceable(Voxel),
}

impl fmt::Display for EditError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            EditError::OutsideWorld => write!(f, "outside the world"),
            EditError::PlaceAir => write!(f, "can't place air"),
            EditError::UnknownMaterial(v) => write!(f, "unknown material {}", v.number()),
            EditError::NotPlaceable(v) => write!(f, "players can't place material {}", v.number()),
        }
    }
}

impl std::error::Error for EditError {}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::material::testing::{LOCKED, STONE, WOOD, materials};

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
    fn reach() {
        let reach = f64::from(REACH);
        let voxel = EditShape::Voxel(IVec3::ZERO);
        let block = EditShape::Block(IVec3::ZERO);
        // The nearest point counts, not the centre.
        assert!(voxel.within_reach(DVec3::new(0.99 + reach, 0.5, 0.5)));
        assert!(!voxel.within_reach(DVec3::new(1.01 + reach, 0.5, 0.5)));
        assert!(block.within_reach(DVec3::new(3.99 + reach, 2.0, 2.0)));
        assert!(block.within_reach(DVec3::splat(2.0)));
        for bad in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
            assert!(!block.within_reach(DVec3::new(0.0, bad, 0.0)));
        }
    }

    #[test]
    fn far_edits_are_refused() {
        let check = |shape| {
            let op = EditOp::Remove;
            EditCommand { shape, op }.validate(&materials())
        };
        for far in [IVec3::MAX, IVec3::MIN, IVec3::Y * WORLD_LIMIT] {
            assert_eq!(check(EditShape::Voxel(far)), Err(EditError::OutsideWorld));
            assert_eq!(check(EditShape::Block(far)), Err(EditError::OutsideWorld));
        }
        assert_eq!(check(EditShape::Voxel(IVec3::splat(-WORLD_LIMIT))), Ok(()));
    }

    #[test]
    fn validation() {
        let materials = materials();
        let at = EditShape::Voxel(IVec3::ZERO);
        let cmd = |op| EditCommand { shape: at, op };
        assert_eq!(cmd(EditOp::Place(STONE)).validate(&materials), Ok(()));
        assert_eq!(cmd(EditOp::Remove).validate(&materials), Ok(()));
        assert_eq!(
            cmd(EditOp::Place(AIR)).validate(&materials),
            Err(EditError::PlaceAir)
        );
        assert_eq!(
            cmd(EditOp::Place(Voxel::from_number(999))).validate(&materials),
            Err(EditError::UnknownMaterial(Voxel::from_number(999)))
        );
        let locked = cmd(EditOp::Place(LOCKED));
        assert_eq!(locked.validate(&materials), Ok(()));
        assert_eq!(
            locked.validate_request(&materials),
            Err(EditError::NotPlaceable(LOCKED))
        );
        for op in [EditOp::Place(STONE), EditOp::Remove] {
            assert_eq!(cmd(op).validate_request(&materials), Ok(()));
        }
    }
}
