//! Finding the voxel a ray hits, by stepping through the voxel grid.

use glam::{IVec3, Vec3};

use crate::positions::VoxelPos;

/// Where a ray hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// The solid voxel hit.
    pub voxel: VoxelPos,
    /// The face it entered through, pointing out of the voxel towards the ray's start. Zero if
    /// the ray starts inside a solid voxel.
    pub normal: IVec3,
    /// How far along the ray, in voxels.
    pub distance: f32,
}

/// The first voxel for which `solid` is true along the ray from `origin` in direction `dir`,
/// within `max_distance`. Distances and positions are in voxels.
///
/// Visits voxels in order with the Amanatides–Woo method, calling `solid` once for each.
pub fn raycast(
    origin: Vec3,
    dir: Vec3,
    max_distance: f32,
    mut solid: impl FnMut(VoxelPos) -> bool,
) -> Option<Hit> {
    let dir = dir.normalize_or_zero();
    if dir == Vec3::ZERO {
        return None;
    }
    let mut voxel = origin.floor().as_ivec3();
    let step = IVec3::from_array(dir.to_array().map(|d| (d > 0.0) as i32 - (d < 0.0) as i32));
    let delta = dir.abs().recip();
    // How far along the ray the next voxel boundary on each axis is.
    let mut next = Vec3::from_array(std::array::from_fn(|axis| {
        let (o, d, v) = (origin[axis], dir[axis], voxel[axis] as f32);
        if d > 0.0 {
            (v + 1.0 - o) / d
        } else if d < 0.0 {
            (o - v) / -d
        } else {
            f32::INFINITY
        }
    }));
    let mut normal = IVec3::ZERO;
    let mut distance = 0.0;
    loop {
        if solid(voxel) {
            return Some(Hit {
                voxel,
                normal,
                distance,
            });
        }
        let axis = if next.x <= next.y && next.x <= next.z {
            0
        } else if next.y <= next.z {
            1
        } else {
            2
        };
        distance = next[axis];
        if distance > max_distance {
            return None;
        }
        voxel[axis] += step[axis];
        next[axis] += delta[axis];
        normal = IVec3::ZERO;
        normal[axis] = -step[axis];
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hits_the_floor_from_above() {
        let floor = |p: VoxelPos| p.y < 0;
        let hit = raycast(Vec3::new(0.5, 3.5, 0.5), Vec3::NEG_Y, 10.0, floor).unwrap();
        assert_eq!(hit.voxel, IVec3::new(0, -1, 0));
        assert_eq!(hit.normal, IVec3::Y);
        assert!((hit.distance - 3.5).abs() < 1e-5);
    }

    #[test]
    fn diagonal_ray_enters_through_the_right_face() {
        // A wall at x = 5, approached from the low side at a shallow angle.
        let wall = |p: VoxelPos| p.x == 5;
        let hit = raycast(
            Vec3::new(0.5, 0.5, -0.5),
            Vec3::new(1.0, 0.2, -0.3),
            20.0,
            wall,
        );
        let hit = hit.unwrap();
        assert_eq!(hit.voxel.x, 5);
        assert_eq!(hit.normal, IVec3::NEG_X);
    }

    #[test]
    fn negative_directions_and_coordinates() {
        let target = IVec3::new(-7, -3, -2);
        let origin = Vec3::new(-0.2, -0.4, -0.1);
        let dir = target.as_vec3() + 0.5 - origin;
        let hit = raycast(origin, dir, 20.0, |p| p == target).unwrap();
        assert_eq!(hit.voxel, target);
    }

    #[test]
    fn misses_beyond_reach() {
        let floor = |p: VoxelPos| p.y < 0;
        assert!(raycast(Vec3::new(0.5, 30.5, 0.5), Vec3::NEG_Y, 18.0, floor).is_none());
        assert!(raycast(Vec3::new(0.5, 3.5, 0.5), Vec3::Y, 100.0, floor).is_none());
    }

    #[test]
    fn starting_inside_solid() {
        let hit = raycast(Vec3::splat(0.5), Vec3::X, 5.0, |_| true).unwrap();
        assert_eq!((hit.voxel, hit.normal), (IVec3::ZERO, IVec3::ZERO));
    }
}
