//! Finding the voxel a ray hits, by stepping through the voxel grid.

use glam::Vec3;

use crate::positions::{Face, VoxelPos};

/// Where a ray hit.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Hit {
    /// The solid voxel hit.
    pub voxel: VoxelPos,
    /// The voxel's face that the ray entered through. `None` if the ray starts inside a solid voxel.
    pub face: Option<Face>,
    /// How far along the ray, in voxels.
    pub distance: f32,
}

/// The first voxel for which `solid` is true along the ray from `origin` in direction `dir`,
/// within `max_distance`. Distances and positions are in voxels.
///
/// Visits voxels in order with the Amanatides–Woo method, calling `solid` once for each. Finds
/// nothing if `dir` is zero.
pub fn raycast(
    origin: Vec3,
    dir: Vec3,
    max_distance: f32,
    mut solid: impl FnMut(VoxelPos) -> bool,
) -> Option<Hit> {
    let dir = dir.try_normalize()?;

    let mut voxel = origin.floor().as_ivec3();
    let step = dir.signum().as_ivec3();

    // On each axis, how far along the ray the next voxel boundary is, and how far apart they are. An
    // axis the ray doesn't move along never reaches one.
    let boundary = (voxel + step.max(VoxelPos::ZERO)).as_vec3();
    let still = dir.cmpeq(Vec3::ZERO);
    let mut next = Vec3::select(still, Vec3::INFINITY, (boundary - origin) / dir);
    let apart = dir.abs().recip();

    let mut face = None;
    let mut distance = 0.0;

    while distance <= max_distance {
        if solid(voxel) {
            return Some(Hit {
                voxel,
                face,
                distance,
            });
        }

        // Cross the nearest boundary.
        let axis = next.min_position();
        distance = next[axis];
        voxel[axis] += step[axis];
        next[axis] += apart[axis];
        face = Face::ALL
            .into_iter()
            .find(|face| face.direction()[axis] == -step[axis]);
    }

    None
}
#[cfg(test)]
mod tests {
    use glam::IVec3;

    use super::*;
    use crate::edited::tests::Random;

    #[test]
    fn hits_the_floor_from_above() {
        let floor = |p: VoxelPos| p.y < 0;
        let hit = raycast(Vec3::new(0.5, 3.5, 0.5), Vec3::NEG_Y, 10.0, floor).unwrap();
        assert_eq!(hit.voxel, IVec3::new(0, -1, 0));
        assert_eq!(hit.face, Some(Face::PosY));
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
        assert_eq!(hit.face, Some(Face::NegX));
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
        assert_eq!((hit.voxel, hit.face), (IVec3::ZERO, None));
    }

    /// Follows random rays step by step, with a solid voxel somewhere along the way.
    #[test]
    fn visits_every_voxel_on_the_way() {
        let mut random = Random(3);
        let mut faces = enumset::EnumSet::empty();

        for _ in 0..2000 {
            let mut vector = |scale: f32| {
                Vec3::from_array(
                    [(); 3].map(|_| (random.next(2001) - 1000) as f32 / 1000.0 * scale),
                )
            };
            let (origin, dir) = (vector(50.0), vector(1.0));
            let last = random.next(30) as usize;

            let mut visited = Vec::new();
            let hit = raycast(origin, dir, 100.0, |voxel| {
                visited.push(voxel);
                visited.len() > last
            });
            let hit = hit.unwrap();

            assert_eq!(visited[0], origin.floor().as_ivec3());
            assert_eq!(visited.last(), Some(&hit.voxel));
            for pair in visited.windows(2) {
                assert_eq!((pair[1] - pair[0]).abs().element_sum(), 1, "{pair:?}");
            }

            // The ray enters the voxel where it says, and through that face.
            let entry = origin + dir.normalize() * hit.distance - hit.voxel.as_vec3();
            assert!(entry.cmpge(Vec3::splat(-1e-3)).all() && entry.cmple(Vec3::splat(1.001)).all());
            assert_eq!(hit.face.is_none(), last == 0);
            if let Some(face) = hit.face {
                let axis = face.axis() as usize;
                let side = face.direction()[axis].max(0) as f32;
                assert!((entry[axis] - side).abs() < 1e-3, "{face:?} at {entry}");
                assert!(face.direction().as_vec3().dot(dir) < 0.0);
                faces |= face;
            }
        }
        assert_eq!(faces.len(), 6);
    }

    #[test]
    fn impossible_rays_end() {
        let nan = Vec3::splat(f32::NAN);
        assert!(raycast(nan, Vec3::ONE, 5.0, |_| false).is_none());
        assert!(raycast(Vec3::ZERO, nan, 5.0, |_| true).is_none());
        assert!(raycast(Vec3::ZERO, Vec3::ZERO, 5.0, |_| true).is_none());
    }
}
