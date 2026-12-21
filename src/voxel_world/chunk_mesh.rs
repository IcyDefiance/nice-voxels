//! Turns the mesher's packed quads into a Bevy mesh.

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    mesh::{AttributeQuantization, Indices, PrimitiveTopology},
    prelude::*,
};
use binary_greedy_meshing::Face;
use nice_voxels_world::{Quad, Voxel, terrain::material};

/// A mesh ready to spawn. Positions are in voxels from the chunk's lowest corner.
pub struct ChunkMesh {
    pub mesh: Mesh,
    pub aabb: Aabb,
    pub quads: usize,
    /// Size on the GPU.
    pub bytes: usize,
}

/// Builds a chunk's mesh from its quads, one list per face direction. `None` if there are none.
pub fn build(quads: &[Vec<Quad>; 6]) -> Option<ChunkMesh> {
    let count: usize = quads.iter().map(Vec::len).sum();
    if count == 0 {
        return None;
    }
    let mut positions = Vec::with_capacity(count * 4);
    let mut normals = Vec::with_capacity(count * 4);
    let mut colors = Vec::with_capacity(count * 4);
    let mut indices = Vec::with_capacity(count * 6);
    for (i, list) in quads.iter().enumerate() {
        let face = Face::from(i as u8);
        let normal = face.n().map(|c| c as f32);
        for quad in list {
            let first = positions.len() as u32;
            indices.extend([0, 1, 2, 1, 3, 2].map(|i| first + i));
            let corners = face.vertices_packed(*quad);
            positions.extend(corners.map(|v| v.xyz().map(|c| c as f32)));
            normals.extend([normal; 4]);
            colors.extend([color(quad.voxel_id() as Voxel); 4]);
        }
    }
    let (min, max) = positions
        .iter()
        .map(|&p| Vec3::from(p))
        .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), p| (lo.min(p), hi.max(p)));

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        // No CPU copy: a chunk that changes is meshed again from its voxels.
        RenderAssetUsages::RENDER_WORLD,
    )
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
    .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
    .with_inserted_indices(Indices::U32(indices));
    // Positions stay exact. Bevy would compress them relative to each mesh's own bounds, so the
    // same point on the border of two chunks could round differently and leave a hairline gap.
    mesh.compress_normals()
        .and_then(|mesh| mesh.quantize_colors(AttributeQuantization::Unorm8))
        .expect("the attributes were just inserted in the expected formats");
    mesh.compress_indices();

    let index_bytes = match mesh.indices() {
        Some(Indices::U16(i)) => i.len() * 2,
        Some(Indices::U32(i)) => i.len() * 4,
        None => 0,
    };
    Some(ChunkMesh {
        aabb: Aabb::from_min_max(min, max),
        quads: count,
        bytes: mesh.get_vertex_buffer_size() + index_bytes,
        mesh,
    })
}

/// A material's colour, as linear RGBA.
fn color(voxel: Voxel) -> [f32; 4] {
    let color = match voxel {
        material::STONE => Color::srgb_u8(122, 122, 128),
        material::DIRT => Color::srgb_u8(120, 86, 58),
        material::GRASS => Color::srgb_u8(98, 148, 62),
        material::SNOW => Color::srgb_u8(232, 238, 244),
        // An unmissable colour for materials that haven't been given one.
        _ => Color::srgb_u8(255, 0, 255),
    };
    color.to_linear().to_f32_array()
}

#[cfg(test)]
mod tests {
    use bevy::mesh::VertexAttributeValues;
    use nice_voxels_world::{CHUNK_SIZE, Chunk, ChunkMesher, ChunkSource, Terrain, border_masks};

    use super::*;

    fn mesh(chunk: &Chunk, borders: &[[u64; CHUNK_SIZE]; 6]) -> Option<ChunkMesh> {
        let mut mesher = ChunkMesher::new();
        mesher.mesh_with_borders(chunk, borders);
        build(mesher.quads())
    }

    #[test]
    fn empty_chunk_has_no_mesh() {
        assert!(mesh(&Chunk::AIR, &[[0; CHUNK_SIZE]; 6]).is_none());
    }

    #[test]
    fn triangles_face_along_their_normals() {
        // A solid chunk with air all round: one quad on each side.
        let mesh = mesh(&Chunk::Uniform(1), &[[0; CHUNK_SIZE]; 6]).unwrap();
        assert_eq!(mesh.quads, 6);
        let Some(VertexAttributeValues::Float32x3(positions)) =
            mesh.mesh.attribute(Mesh::ATTRIBUTE_POSITION)
        else {
            panic!("positions should be floats");
        };
        let indices: Vec<usize> = mesh.mesh.indices().unwrap().iter().collect();
        assert_eq!(indices.len(), 36);
        for (i, triangle) in indices.chunks(3).enumerate() {
            let [a, b, c] = [0, 1, 2].map(|j| Vec3::from(positions[triangle[j]]));
            let expected = Vec3::from(Face::from((i / 2) as u8).n().map(|c| c as f32));
            assert_eq!((b - a).cross(c - a).normalize(), expected, "face {}", i / 2);
        }
    }

    #[test]
    fn terrain_mesh_fits_its_chunk() {
        let terrain = Terrain::new(1, 30.0);
        let pos = IVec3::new(0, terrain.height(0, 0).div_euclid(CHUNK_SIZE as i32), 0);
        let borders = border_masks(&terrain, 0, pos, 2);
        let mesh = mesh(&terrain.chunk(0, pos), &borders).unwrap();
        assert!(Vec3::from(mesh.aabb.min()).min_element() >= 0.0);
        assert!(Vec3::from(mesh.aabb.max()).max_element() <= CHUNK_SIZE as f32);
        // 4 vertices of 20 bytes and 6 two-byte indices.
        assert_eq!(mesh.bytes, mesh.quads * 92);
    }
}
