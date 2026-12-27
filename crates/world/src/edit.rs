//! Edit commands: the one way the world changes.
//!
//! Every change is described by an [`EditCommand`], and
//! [`EditedWorld::apply`](crate::EditedWorld::apply) carries it out. Commands are plain data, so
//! they can be sent over the network or saved as they are.

use glam::{DVec3, IVec3};
use serde::{Deserialize, Serialize};
use thiserror::Error;

use crate::chunk::{AIR, Voxel};
use crate::material::MaterialRegistry;
use crate::positions::{BLOCK, VOXEL_SIZE_F32, VoxelPos, WORLD_LIMIT};

/// How far a player can reach, in voxels from their eye: 4.5 m.
pub const REACH: f32 = 4.5 / VOXEL_SIZE_F32;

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

    /// The 1 m block holding voxel `p`.
    pub fn block_at(p: VoxelPos) -> Self {
        EditShape::Block(Self::block_of(p))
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
        let nearest = eye.clamp(min.as_dvec3(), max.as_dvec3());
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
            EditOp::Place(voxel) if old == AIR => voxel,
            EditOp::Place(_) => old,
            EditOp::Remove => AIR,
        }
    }
}

/// A change to the world.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct EditCommand {
    /// The voxels it changes.
    pub shape: EditShape,
    /// What it does to each of them.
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
            EditOp::Place(voxel) if materials.get(voxel).is_none() => {
                Err(EditError::UnknownMaterial(voxel))
            }
            _ => Ok(()),
        }
    }

    /// [`validate`](Self::validate), and that players can place the material. Whether the player can
    /// reach the shape is for the caller to check.
    pub fn validate_request(&self, materials: &MaterialRegistry) -> Result<(), EditError> {
        self.validate(materials)?;

        let is_placeable = |voxel| materials.get(voxel).is_some_and(|found| found.placeable);
        match self.op {
            EditOp::Place(voxel) if !is_placeable(voxel) => Err(EditError::NotPlaceable(voxel)),
            _ => Ok(()),
        }
    }
}

/// Why a command was refused.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Error)]
pub enum EditError {
    /// Beyond [`WORLD_LIMIT`].
    #[error("outside the world")]
    OutsideWorld,
    /// Placing air; use [`EditOp::Remove`].
    #[error("can't place air")]
    PlaceAir,
    /// A number without a material.
    #[error("unknown material {}", .0.number())]
    UnknownMaterial(Voxel),
    /// A material that players can't place.
    #[error("players can't place material {}", .0.number())]
    NotPlaceable(Voxel),
}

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
            assert_eq!(
                check(EditShape::block_at(far)),
                Err(EditError::OutsideWorld)
            );
        }
        for last in [-WORLD_LIMIT, WORLD_LIMIT - 1].map(IVec3::splat) {
            assert_eq!(check(EditShape::Voxel(last)), Ok(()));
            assert_eq!(check(EditShape::block_at(last)), Ok(()));
        }
    }

    #[test]
    fn only_known_materials_can_be_placed() {
        let unknown = Voxel::from_number(999);
        let check = |op| {
            let shape = EditShape::Voxel(IVec3::ZERO);
            EditCommand { shape, op }.validate(&materials())
        };

        assert_eq!(check(EditOp::Place(STONE)), Ok(()));
        assert_eq!(check(EditOp::Place(LOCKED)), Ok(()));
        assert_eq!(check(EditOp::Remove), Ok(()));
        assert_eq!(check(EditOp::Place(AIR)), Err(EditError::PlaceAir));
        assert_eq!(
            check(EditOp::Place(unknown)),
            Err(EditError::UnknownMaterial(unknown))
        );
    }

    #[test]
    fn players_can_place_only_placeable_materials() {
        let check = |op| {
            let shape = EditShape::Voxel(IVec3::ZERO);
            EditCommand { shape, op }.validate_request(&materials())
        };

        assert_eq!(check(EditOp::Place(STONE)), Ok(()));
        assert_eq!(check(EditOp::Remove), Ok(()));
        assert_eq!(check(EditOp::Place(AIR)), Err(EditError::PlaceAir));
        assert_eq!(
            check(EditOp::Place(LOCKED)),
            Err(EditError::NotPlaceable(LOCKED))
        );
    }
}
