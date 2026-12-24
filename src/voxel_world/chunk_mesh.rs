//! Turns the mesher's packed quads into a Bevy mesh.

use std::sync::OnceLock;

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    mesh::{Indices, MeshVertexAttribute, PrimitiveTopology, VertexAttributeValues, VertexFormat},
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
///
/// Normals and colours go in already compressed, in the formats Bevy's `compress_normals` and
/// `quantize_colors` would make, because those passes took more time than the meshing itself.
pub fn build(quads: &[Vec<Quad>; 6]) -> Option<ChunkMesh> {
    let count: usize = quads.iter().map(Vec::len).sum();
    if count == 0 {
        return None;
    }
    let face_normals = face_normals();
    let mut positions = Vec::with_capacity(count * 4);
    let mut normals = Vec::with_capacity(count * 4);
    let mut colors = Vec::with_capacity(count * 4);
    let mut indices = Vec::with_capacity(count * 6);
    // Converting colours to linear is slow, so do it once per material, not per quad.
    let mut colors_by_voxel: Vec<(Voxel, [u8; 4])> = Vec::new();
    for (i, list) in quads.iter().enumerate() {
        let face = Face::from(i as u8);
        for quad in list {
            let first = positions.len() as u32;
            indices.extend([0, 1, 2, 1, 3, 2].map(|i| first + i));
            let corners = face.vertices_packed(*quad);
            positions.extend(corners.map(|v| UVec3::from(v.xyz()).as_vec3()));
            normals.extend([face_normals[i]; 4]);
            let voxel = quad.voxel_id() as Voxel;
            let color = match colors_by_voxel.iter().find(|(v, _)| *v == voxel) {
                Some(&(_, c)) => c,
                None => {
                    colors_by_voxel.push((voxel, color(voxel)));
                    color(voxel)
                }
            };
            colors.extend([color; 4]);
        }
    }
    let (min, max) = positions
        .iter()
        .fold((Vec3::MAX, Vec3::MIN), |(lo, hi), &p| {
            (lo.min(p), hi.max(p))
        });

    let mut mesh = Mesh::new(
        PrimitiveTopology::TriangleList,
        // No CPU copy: a chunk that changes is meshed again from its voxels.
        RenderAssetUsages::RENDER_WORLD,
    )
    // Positions stay exact. Bevy would compress them relative to each mesh's own bounds, so the
    // same point on the border of two chunks could round differently and leave a hairline gap.
    .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
    // A single placeholder normal, compressed only to mark the mesh's normals as compressed. The
    // real ones replace it below.
    .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, vec![[0.0, 1.0, 0.0]]);
    mesh.compress_normals()
        .expect("the normals were just inserted in the expected format");
    mesh.insert_attribute(
        compressed(Mesh::ATTRIBUTE_NORMAL, VertexFormat::Snorm16x2),
        VertexAttributeValues::Snorm16x2(normals),
    );
    mesh.insert_attribute(
        compressed(Mesh::ATTRIBUTE_COLOR, VertexFormat::Unorm8x4),
        VertexAttributeValues::Unorm8x4(colors),
    );
    mesh.insert_indices(Indices::U32(indices));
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

/// An attribute in a compressed format.
fn compressed(attribute: MeshVertexAttribute, format: VertexFormat) -> MeshVertexAttribute {
    MeshVertexAttribute {
        format,
        ..attribute
    }
}

/// The normal of each face direction, encoded by Bevy's own `compress_normals`.
fn face_normals() -> [[i16; 2]; 6] {
    static NORMALS: OnceLock<[[i16; 2]; 6]> = OnceLock::new();
    *NORMALS.get_or_init(|| {
        let normals: Vec<[f32; 3]> = (0..6)
            .map(|i| IVec3::from(Face::from(i as u8).n()).as_vec3().to_array())
            .collect();
        let mut mesh = Mesh::new(PrimitiveTopology::PointList, RenderAssetUsages::MAIN_WORLD)
            .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals);
        mesh.compress_normals()
            .expect("the normals were just inserted in the expected format");
        match mesh.attribute(Mesh::ATTRIBUTE_NORMAL) {
            Some(VertexAttributeValues::Snorm16x2(n)) => n[..].try_into().unwrap(),
            _ => panic!("compressed normals should be Snorm16x2"),
        }
    })
}

/// A material's colour, as linear RGBA bytes.
fn color(voxel: Voxel) -> [u8; 4] {
    let color = match voxel {
        material::STONE => Color::srgb_u8(122, 122, 128),
        material::DIRT => Color::srgb_u8(120, 86, 58),
        material::GRASS => Color::srgb_u8(98, 148, 62),
        material::SNOW => Color::srgb_u8(232, 238, 244),
        material::WOOD => Color::srgb_u8(156, 112, 66),
        material::BRICK => Color::srgb_u8(158, 66, 50),
        material::WHITE => Color::srgb_u8(240, 240, 236),
        material::DARK_GREY => Color::srgb_u8(52, 54, 58),
        // An unmissable colour for materials that haven't been given one.
        _ => Color::srgb_u8(255, 0, 255),
    };
    let c = color.to_linear();
    [c.red, c.green, c.blue, c.alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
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
            let expected = IVec3::from(Face::from((i / 2) as u8).n()).as_vec3();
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

    /// The mesh is exactly what Bevy's own compression would make from uncompressed attributes.
    #[test]
    fn matches_bevys_compression() {
        use bevy::mesh::AttributeQuantization;

        let terrain = Terrain::new(1, 30.0);
        let pos = IVec3::new(0, terrain.height(0, 0).div_euclid(CHUNK_SIZE as i32), 0);
        let mut mesher = ChunkMesher::new();
        let chunk = terrain.chunk(0, pos);
        mesher.mesh_with_borders(&chunk, &border_masks(&terrain, 0, pos, 2));
        let fast = build(mesher.quads()).unwrap().mesh;

        let (mut positions, mut normals, mut colors, mut indices) =
            (vec![], vec![], vec![], vec![]);
        for (i, list) in mesher.quads().iter().enumerate() {
            let face = Face::from(i as u8);
            for quad in list {
                let first = positions.len() as u32;
                indices.extend([0, 1, 2, 1, 3, 2].map(|i| first + i));
                let corners = face.vertices_packed(*quad);
                positions.extend(corners.map(|v| UVec3::from(v.xyz()).as_vec3()));
                normals.extend([IVec3::from(face.n()).as_vec3(); 4]);
                let color = match quad.voxel_id() as Voxel {
                    material::STONE => Color::srgb_u8(122, 122, 128),
                    material::DIRT => Color::srgb_u8(120, 86, 58),
                    material::GRASS => Color::srgb_u8(98, 148, 62),
                    v => panic!("unexpected material {v}"),
                };
                colors.extend([color.to_linear().to_f32_array(); 4]);
            }
        }
        let mut slow = Mesh::new(
            PrimitiveTopology::TriangleList,
            RenderAssetUsages::RENDER_WORLD,
        )
        .with_inserted_attribute(Mesh::ATTRIBUTE_POSITION, positions)
        .with_inserted_attribute(Mesh::ATTRIBUTE_NORMAL, normals)
        .with_inserted_attribute(Mesh::ATTRIBUTE_COLOR, colors)
        .with_inserted_indices(Indices::U32(indices));
        slow.compress_normals()
            .and_then(|mesh| mesh.quantize_colors(AttributeQuantization::Unorm8))
            .unwrap();
        slow.compress_indices();
        assert!(fast == slow);
    }
}
