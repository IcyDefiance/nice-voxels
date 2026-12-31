//! Turns the mesher's packed quads into a Bevy mesh.

use std::sync::OnceLock;

use bevy::{
    asset::RenderAssetUsages,
    camera::primitives::Aabb,
    mesh::{Indices, MeshVertexAttribute, PrimitiveTopology, VertexAttributeValues, VertexFormat},
    prelude::*,
};
use binary_greedy_meshing::Face;
use nice_voxels_world::{MISSING, MaterialRegistry, Quad, Voxel};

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
pub fn build(quads: &[Vec<Quad>; 6], material_colors: &MaterialColors) -> Option<ChunkMesh> {
    let count: usize = quads.iter().map(Vec::len).sum();
    if count == 0 {
        return None;
    }

    let face_normals = face_normals();
    let mut positions = Vec::with_capacity(count * 4);
    let mut normals = Vec::with_capacity(count * 4);
    let mut colors = Vec::with_capacity(count * 4);
    let mut indices = Vec::with_capacity(count * 6);
    for ((side, quads), normal) in quads.iter().enumerate().zip(face_normals) {
        let face = Face::from(side as u8);
        for quad in quads {
            let first = positions.len() as u32;
            indices.extend([0, 1, 2, 1, 3, 2].map(|corner| first + corner));
            let corners = face.vertices_packed(*quad);
            positions.extend(corners.map(|corner| UVec3::from(corner.xyz()).as_vec3()));
            normals.extend([normal; 4]);
            let material = Voxel::from_number(quad.voxel_id() as u16);
            colors.extend([material_colors.get(material); 4]);
        }
    }
    // `Aabb::enclosing` would do the same, but makes this function 28% slower.
    let (min, max) = positions
        .iter()
        .fold((Vec3::MAX, Vec3::MIN), |(min, max), &position| {
            (min.min(position), max.max(position))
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
            Some(VertexAttributeValues::Snorm16x2(n)) => {
                n[..].try_into().expect("there's a normal for each face")
            }
            _ => panic!("compressed normals should be Snorm16x2"),
        }
    })
}

/// The colour of each material, as linear RGBA bytes. Converting them is slow, so it's done once.
pub struct MaterialColors(Vec<[u8; 4]>);

impl MaterialColors {
    pub fn new(materials: &MaterialRegistry) -> Self {
        // Air has no colour, but numbers start with it.
        let colors = materials.iter().map(|(_, material)| linear(material.color));
        Self([[0; 4]].into_iter().chain(colors).collect())
    }

    fn get(&self, voxel: Voxel) -> [u8; 4] {
        // A number without a material would be a bug, so it should stand out.
        let missing = self.0[usize::from(MISSING.number())];
        self.0
            .get(usize::from(voxel.number()))
            .copied()
            .unwrap_or(missing)
    }
}

fn linear([r, g, b]: [u8; 3]) -> [u8; 4] {
    let c = Color::srgb_u8(r, g, b).to_linear();
    [c.red, c.green, c.blue, c.alpha].map(|v| (v.clamp(0.0, 1.0) * 255.0).round() as u8)
}

#[cfg(test)]
mod tests {
    use bevy::mesh::VertexAttributeValues;
    use nice_voxels_base::terrain::Hills;
    use nice_voxels_modding::registered_by;
    use nice_voxels_world::{
        CHUNK_SIZE, Chunk, ChunkMesher, ChunkPos, ChunkSource, FaceMask, border_masks,
    };

    use super::*;

    /// A chunk on the ground, and what's around it.
    fn ground() -> (Chunk, [FaceMask; 6]) {
        let terrain = Hills::new(1, 30.0, [2, 3, 4, 5].map(Voxel::from_number));
        let y = terrain.height(0, 0).div_euclid(CHUNK_SIZE as i32);
        let pos = ChunkPos::new(0, y, 0);
        (terrain.chunk(0, pos), border_masks(&terrain, 0, pos, 2))
    }

    fn materials() -> MaterialRegistry {
        registered_by(nice_voxels_mods::plugin).materials().clone()
    }

    #[test]
    fn colors_are_at_their_numbers() {
        let materials = materials();
        let colors = MaterialColors::new(&materials);
        for (number, material) in materials.iter() {
            assert_eq!(colors.get(number), linear(material.color));
        }
        assert_eq!(
            colors.get(Voxel::from_number(u16::MAX)),
            colors.get(MISSING)
        );
    }

    fn mesh(chunk: &Chunk, borders: &[FaceMask; 6]) -> Option<ChunkMesh> {
        let mut mesher = ChunkMesher::new();
        mesher.mesh(chunk, borders);
        build(mesher.quads(), &MaterialColors::new(&materials()))
    }

    #[test]
    fn empty_chunk_has_no_mesh() {
        assert!(mesh(&Chunk::AIR, &[FaceMask::EMPTY; 6]).is_none());
    }

    #[test]
    fn triangles_face_along_their_normals() {
        // A solid chunk with air all round: one quad on each side.
        let mesh = mesh(
            &Chunk::Uniform(Voxel::from_number(1)),
            &[FaceMask::EMPTY; 6],
        )
        .unwrap();
        assert_eq!(mesh.quads, 6);
        // Too small, and the chunk would vanish while part of it is still in view.
        let size = Vec3::splat(CHUNK_SIZE as f32);
        assert_eq!(mesh.aabb, Aabb::from_min_max(Vec3::ZERO, size));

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
        let (chunk, borders) = ground();
        let mesh = mesh(&chunk, &borders).unwrap();
        assert!(Vec3::from(mesh.aabb.min()).min_element() >= 0.0);
        assert!(Vec3::from(mesh.aabb.max()).max_element() <= CHUNK_SIZE as f32);
        // 4 vertices of 20 bytes and 6 two-byte indices.
        assert_eq!(mesh.bytes, mesh.quads * 92);
    }

    /// The mesh is exactly what Bevy's own compression would make from uncompressed attributes.
    #[test]
    fn matches_bevys_compression() {
        use bevy::mesh::AttributeQuantization;

        let materials = materials();
        let (chunk, borders) = ground();
        let mut mesher = ChunkMesher::new();
        mesher.mesh(&chunk, &borders);
        let fast = build(mesher.quads(), &MaterialColors::new(&materials))
            .unwrap()
            .mesh;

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
                let [r, g, b] = materials
                    .get(Voxel::from_number(quad.voxel_id() as u16))
                    .unwrap()
                    .color;
                let color = Color::srgb_u8(r, g, b);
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
