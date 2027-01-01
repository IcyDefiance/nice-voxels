use super::*;
use crate::bumps::Bumps;
use crate::chunk::{CHUNK_VOLUME, index};
use crate::diff::DiffError;
use crate::edit::{EditOp, EditShape};
use crate::material::testing::{BRICK, PLACEABLE, STONE, WHITE, WOOD};
use crate::mesh::ChunkMesher;
use crate::source::border_masks;
use glam::ivec3;
use std::sync::Mutex;

/// Flat ground: stone below `height` full-detail voxels, air above.
pub(crate) struct Flat(pub i32);

impl ChunkSource for Flat {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        let mut dense = vec![AIR; CHUNK_VOLUME];
        for y in 0..CHUNK_SIZE {
            let p = ivec3(0, pos.origin().y + y as i32, 0);
            dense[index(0, y, 0)..][..CHUNK_SIZE * CHUNK_SIZE].fill(self.voxel(level, p));
        }
        Chunk::from_dense(&dense)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        let centre = (p.y << level) + ((1 << level) >> 1);
        if centre < self.0 { STONE } else { AIR }
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        self.0 - 1..self.0 + 1
    }
}

pub(crate) fn place(shape: EditShape, material: Voxel) -> EditCommand {
    EditCommand {
        shape,
        op: EditOp::Place(material),
    }
}

pub(crate) fn remove(shape: EditShape) -> EditCommand {
    EditCommand {
        shape,
        op: EditOp::Remove,
    }
}

fn level0(result: &EditResult) -> Vec<ChunkPos> {
    let nodes = result.changed.iter().map(|c| c.node);
    nodes.filter(|n| n.level == 0).map(|n| n.pos).collect()
}

#[test]
fn place_and_remove_voxels_and_blocks() {
    let world = EditedWorld::new(Flat(0));
    let p = ivec3(5, 0, 7);
    assert_eq!(world.voxel(0, p), AIR);
    world.apply(&place(EditShape::Voxel(p), WOOD));
    assert_eq!(world.voxel(0, p), WOOD);
    world.apply(&remove(EditShape::Voxel(p)));
    assert_eq!(world.voxel(0, p), AIR);

    // Dig a 1 m hole in the ground, then fill it with a block.
    let cell = ivec3(2, -1, 3);
    world.apply(&remove(EditShape::Block(cell)));
    let (min, max) = EditShape::Block(cell).bounds();
    for q in voxels_in(min, max) {
        assert_eq!(world.voxel(0, q), AIR);
    }
    world.apply(&place(EditShape::Block(cell), WHITE));
    for q in voxels_in(min, max) {
        assert_eq!(world.voxel(0, q), WHITE);
    }
    assert_eq!(world.voxel(0, max), AIR);
    assert_eq!(world.voxel(0, min - 1), STONE);
}

#[test]
fn placing_a_block_fills_only_air() {
    // The ground's top is halfway up cell y = 0.
    let world = EditedWorld::new(Flat(2));
    world.apply(&place(EditShape::Block(IVec3::ZERO), WOOD));
    assert_eq!(world.voxel(0, ivec3(1, 1, 1)), STONE);
    assert_eq!(world.voxel(0, ivec3(1, 2, 1)), WOOD);
    assert_eq!(world.voxel(0, ivec3(1, 3, 1)), WOOD);
    // Removing clears the whole cell.
    world.apply(&remove(EditShape::Block(IVec3::ZERO)));
    assert_eq!(world.voxel(0, ivec3(1, 1, 1)), AIR);
}

#[test]
fn edits_that_change_nothing_report_nothing() {
    let world = EditedWorld::new(Flat(0));
    assert!(world.apply(&remove(EditShape::Voxel(IVec3::Y))).is_empty());
    let stone = EditShape::Voxel(IVec3::NEG_Y);
    assert!(world.apply(&place(stone, WOOD)).is_empty());
    assert_eq!(world.edited_count(), 0);
}

#[test]
fn only_touched_chunks_are_stored() {
    let world = EditedWorld::new(Bumps::new(4, 30.0));
    let h = Bumps::new(4, 30.0).height(20, 20);
    let result = world.apply(&place(EditShape::Voxel(ivec3(20, h, 20)), WOOD));
    let edited = world.edited_full_detail();
    assert_eq!(edited.len(), 1);
    assert_eq!(level0(&result), [edited[0].0]);
    // Coarse levels are only stored where the edit changed them.
    assert!(world.edited_count() <= 1 + MAX_LEVEL as usize);
}

/// A small, repeatable random number generator.
pub(crate) struct Random(pub u64);

impl Random {
    pub(crate) fn next(&mut self, n: i32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        ((self.0 >> 33) % n as u64) as i32
    }
}

pub(crate) fn random_commands(seed: u64, count: usize) -> Vec<EditCommand> {
    let mut random = Random(seed);
    let mut command = || {
        let x = random.next(200) - 100;
        let y = random.next(40) - 20;
        let z = random.next(200) - 100;
        let at = ivec3(x, y, z);

        let shape = match random.next(2) {
            0 => EditShape::Voxel(at),
            _ => EditShape::block_at(at),
        };
        if random.next(3) == 0 {
            return remove(shape);
        }

        let material = PLACEABLE.start + random.next(PLACEABLE.len() as i32) as u16;
        place(shape, Voxel::from_number(material))
    };

    (0..count).map(|_| command()).collect()
}

#[test]
fn a_block_at_a_chunk_corner_changes_eight_chunks() {
    let world = EditedWorld::new(Flat(0));
    // Cell 15 spans voxels 60..64, across the borders at 62.
    let result = world.apply(&place(EditShape::Block(IVec3::splat(15)), WOOD));
    let mut chunks = level0(&result);
    chunks.sort_unstable_by_key(|p| p.to_array());
    let expected: Vec<ChunkPos> = (0..8)
        .map(|i| ChunkPos::new(i >> 2 & 1, i >> 1 & 1, i & 1))
        .collect();
    assert_eq!(chunks, expected);
    // Each chunk touches its neighbours on the three faces towards the corner.
    for c in result.changed.iter().filter(|c| c.node.level == 0) {
        assert_eq!(c.faces.len(), 3, "{c:?}");
    }
    assert_eq!(world.voxel(0, IVec3::splat(61)), WOOD);
    assert_eq!(world.voxel(0, IVec3::splat(62)), WOOD);
}

#[test]
fn a_voxel_on_a_face_marks_the_neighbour() {
    let world = EditedWorld::new(Flat(0));
    let result = world.apply(&place(EditShape::Voxel(ivec3(61, 5, 30)), WOOD));
    assert_eq!(level0(&result), [ChunkPos::ZERO]);
    assert_eq!(result.changed[0].faces, Face::PosX);
    let affected = affected_meshes(&result.changed);
    assert!(affected.contains(&Node {
        level: 0,
        pos: ChunkPos(IVec3::X)
    }));
}

#[test]
fn coarse_levels_show_large_edits_and_keep_terrain_elsewhere() {
    let world = EditedWorld::new(Bumps::new(2, 30.0));
    let terrain = Bumps::new(2, 30.0);
    let top = terrain.surface_range().end + 40;
    // An 8 × 8 m plate of 1 m blocks floating above the highest ground.
    for x in 0..8 {
        for z in 0..8 {
            let cell = ivec3(x, top / 4, z);
            world.apply(&place(EditShape::Block(cell), BRICK));
        }
    }
    let at = |level: u32| ivec3(8 >> level, (top / 4 * 4 + 1) >> level, 8 >> level);
    // 1 m blocks survive to level 2 exactly, and a one-block plate is half of a level 3 voxel.
    for level in 0..=3 {
        assert_eq!(world.voxel(level, at(level)), BRICK, "level {level}");
    }
    // Away from the plate, every level is the terrain as generated.
    for level in 0..=4 {
        for p in [ivec3(-300, 0, 40), ivec3(500, -20, 500)] {
            let p = p >> level as i32;
            assert_eq!(world.voxel(level, p), terrain.voxel(level, p));
        }
    }
}

/// The coarse voxel the eight voxels under `p` make, at `level` − 1.
fn from_below(source: &dyn ChunkSource, level: u32, p: VoxelPos) -> Voxel {
    coarse_voxel(std::array::from_fn(|j| {
        let child = ivec3(j as i32 & 1, (j as i32 >> 1) & 1, j as i32 >> 2);
        source.voxel(level - 1, p * 2 + child)
    }))
}

#[test]
fn coarse_ground_beside_edits_stays_as_generated() {
    let terrain = Bumps::new(5, 30.0);
    let world = EditedWorld::new(Bumps::new(5, 30.0));
    // 1 m blocks on the ground, all of one material, along a line across hills.
    let shapes: Vec<EditShape> = (0..48)
        .map(|i| {
            let (x, z) = (i * 9, 37 + i * 3);
            EditShape::block_at(ivec3(x, terrain.height(x, z), z))
        })
        .collect();
    for &shape in &shapes {
        world.apply(&place(shape, WOOD));
    }
    // Near every edit, a coarse voxel may differ from the generated terrain only where the
    // edits changed what the voxels under it make. Anywhere else a difference would be a step.
    let (mut checked, mut mismatches) = (0, 0);
    for shape in &shapes {
        let (min, max) = shape.bounds();
        for level in 1..=4 {
            let lo = (min >> level as i32) - 1;
            let hi = ((max - 1) >> level as i32) + 2;
            for p in voxels_in(lo, hi) {
                let generated = terrain.voxel(level, p);
                let generated_below = from_below(&terrain, level, p);
                // Places where generating and downsampling disagree: where a step could show.
                mismatches += usize::from(generated != generated_below);
                if world.voxel(level, p) != generated {
                    assert_ne!(
                        from_below(&world, level, p),
                        generated_below,
                        "level {level}, voxel {p}: changed although the edit didn't change it"
                    );
                }
                checked += 1;
            }
        }
    }
    assert!(checked > 1000 && mismatches > 20, "{checked} {mismatches}");
}

/// Every voxel at levels 0 to 4 around `shapes` is the same in both sources.
fn same_around(a: &dyn ChunkSource, b: &dyn ChunkSource, shapes: &[EditShape]) {
    for shape in shapes {
        let (min, max) = shape.bounds();
        for level in 0..=4 {
            let lo = (min >> level as i32) - 1;
            let hi = ((max - 1) >> level as i32) + 2;
            for p in voxels_in(lo, hi) {
                assert_eq!(
                    a.voxel(level, p),
                    b.voxel(level, p),
                    "level {level}, voxel {p}"
                );
            }
        }
    }
}

fn blocks_on_the_ground(terrain: &Bumps) -> Vec<EditShape> {
    (0..40)
        .map(|i| {
            let (x, z) = (i * 7 - 100, i * 5 - 60);
            EditShape::block_at(ivec3(x, terrain.height(x, z), z))
        })
        .collect()
}

#[test]
fn removing_what_was_placed_restores_the_terrain() {
    let terrain = Bumps::new(9, 30.0);
    let world = EditedWorld::new(Bumps::new(9, 30.0));
    let shapes = blocks_on_the_ground(&terrain);
    // Place on the ground, then dig out what's there and fill it back.
    for &shape in &shapes {
        world.apply(&place(shape, WOOD));
    }
    for &shape in &shapes {
        let (min, max) = shape.bounds();
        world.apply(&remove(shape));

        for p in voxels_in(min, max) {
            let voxel = terrain.voxel(0, p);
            if voxel != AIR {
                world.apply(&place(EditShape::Voxel(p), voxel));
            }
        }
    }

    same_around(&world, &terrain, &shapes);
}

#[test]
fn coarse_levels_dont_depend_on_the_order_of_edits() {
    let terrain = Bumps::new(3, 30.0);
    let shapes = blocks_on_the_ground(&terrain);
    let materials = [WOOD, WHITE, STONE];
    let commands: Vec<EditCommand> = shapes
        .iter()
        .enumerate()
        .map(|(i, &s)| place(s, materials[i % 3]))
        .collect();
    let forwards = EditedWorld::new(Bumps::new(3, 30.0));
    for c in &commands {
        forwards.apply(c);
    }
    // Build and remove a block in the air above every other one first, then apply the rest
    // backwards. The full-detail voxels end up the same.
    let shuffled = EditedWorld::new(Bumps::new(3, 30.0));
    for c in commands.iter().step_by(2) {
        let EditShape::Block(cell) = c.shape else {
            unreachable!()
        };
        let above = EditShape::Block(cell + IVec3::Y * 2);
        shuffled.apply(&place(above, BRICK));
        shuffled.apply(&remove(above));
    }
    for c in commands.iter().rev() {
        shuffled.apply(c);
    }
    same_around(&forwards, &shuffled, &shapes);
}

/// Every voxel of every chunk stored in either world is the same in both. Which chunks are
/// stored may differ: one that was changed and changed back may be kept or not.
fn assert_same_voxels(a: &EditedWorld, b: &EditedWorld) {
    let nodes = [a.edited_nodes(), b.edited_nodes()].concat();
    for node in nodes {
        let [mut x, mut y] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
        a.chunk(node.level, node.pos).unpack(&mut x);
        b.chunk(node.level, node.pos).unpack(&mut y);
        assert!(x == y, "{node:?} differs");
    }
}

#[test]
fn diffs_rebuild_every_level() {
    let terrain = || Bumps::new(8, 30.0);
    for seed in [11, 12] {
        let world = EditedWorld::new(terrain());
        for c in random_commands(seed, 600) {
            world.apply(&c);
        }
        for shape in blocks_on_the_ground(&terrain()) {
            world.apply(&place(shape, WOOD));
        }
        let diffs: Vec<_> = world
            .edited_full_detail()
            .into_iter()
            .map(|(pos, chunk)| (pos, world.diff(pos, &chunk)))
            .collect();
        let bytes = postcard::to_stdvec(&diffs).unwrap();
        let diffs: Vec<(ChunkPos, ChunkDiff)> = postcard::from_bytes(&bytes).unwrap();
        let rebuilt = EditedWorld::from_diffs(terrain(), diffs).unwrap();
        assert!(rebuilt.edited_count() > rebuilt.edited_full_detail().len());
        assert_same_voxels(&world, &rebuilt);
    }
}

#[test]
fn bad_diffs_are_refused() {
    let from = |diffs: Vec<ChunkPos>| {
        let diffs = diffs.into_iter().map(|pos| (pos, ChunkDiff::default()));
        EditedWorld::from_diffs(Flat(0), diffs).err()
    };
    assert_eq!(from(vec![ChunkPos::ZERO]), None);
    assert_eq!(
        from(vec![ChunkPos::ZERO, ChunkPos::ZERO]),
        Some(DiffError::DuplicateChunk)
    );
    for far in [IVec3::MAX, IVec3::MIN, IVec3::X * i32::MAX] {
        assert_eq!(from(vec![ChunkPos(far)]), Some(DiffError::OutsideWorld));
    }
}

#[test]
fn restoring_undoes_edits() {
    let commands = random_commands(5, 300);
    let [world, before] = [(); 2].map(|_| {
        let world = EditedWorld::new(Bumps::new(8, 30.0));
        for c in &commands[..150] {
            world.apply(c);
        }
        world
    });
    let undo: Vec<Overwritten> = commands[150..]
        .iter()
        .map(|c| world.apply_recording(c).1)
        .collect();
    for overwritten in undo.iter().rev() {
        world.restore(overwritten);
    }
    assert_same_voxels(&world, &before);
    assert!(world.restore(&Overwritten::default()).is_empty());
}

#[test]
fn face_masks_show_edits() {
    let world = EditedWorld::new(Bumps::new(8, 30.0));
    for command in random_commands(11, 200) {
        world.apply(&command);
    }

    let mut differ = 0;
    for Node { level, pos } in world.edited_nodes() {
        for face in Face::ALL {
            let mask = world.face_mask(level, pos, face);
            assert!(mask == world.chunk(level, pos).face_mask(face));
            differ += usize::from(mask != world.generated().face_mask(level, pos, face));
        }
    }
    // Make sure that some edits reached an outer layer.
    assert!(differ > 5, "{differ}");
}

#[test]
fn diffs_that_change_nothing_arent_stored() {
    let pos = ChunkPos::new(0, -1, 0);
    let ground = Flat(0).chunk(0, pos);
    let diff = ChunkDiff::between(&Chunk::Uniform(AIR), &ground);

    let world = EditedWorld::from_diffs(Flat(0), [(pos, diff)]).unwrap();
    assert_eq!(world.edited_count(), 0);
}

/// Every chunk's quads at `level` within one chunk of `around`.
fn meshes(
    world: &EditedWorld,
    level: u32,
    around: ChunkPos,
    top_level: u32,
) -> Vec<(Node, Vec<Vec<crate::Quad>>)> {
    let mut mesher = ChunkMesher::new();
    let mut out = Vec::new();
    for dx in -1..=1 {
        for dy in -1..=1 {
            for dz in -1..=1 {
                let node = Node {
                    level,
                    pos: around + ivec3(dx, dy, dz),
                };
                let borders = border_masks(world, level, node.pos, top_level);
                mesher.mesh(&world.chunk(level, node.pos), &borders);
                out.push((node, mesher.quads().to_vec()));
            }
        }
    }
    out
}

/// After each edit, every chunk whose mesh changed must be among [`affected_meshes`].
/// Returns how many meshes changed at each level.
fn check_affected(world: &EditedWorld, commands: &[EditCommand]) -> [usize; 4] {
    const TOP: u32 = 4;
    let mut counts = [0; 4];
    for command in commands {
        let (min, _) = command.shape.bounds();
        let before: Vec<_> = (0..=3)
            .map(|level| meshes(world, level, split(min >> level as i32).0, TOP))
            .collect();
        let result = world.apply(command);
        assert!(!result.is_empty(), "{command:?} changed nothing");
        let affected = affected_meshes(&result.changed);
        for (level, before) in before.into_iter().enumerate() {
            let level = level as u32;
            let after = meshes(world, level, split(min >> level as i32).0, TOP);
            for ((node, a), (_, b)) in before.iter().zip(&after) {
                if a != b {
                    counts[level as usize] += 1;
                    assert!(
                        affected.contains(node),
                        "{command:?} changed {node:?} but didn't list it"
                    );
                }
            }
        }
    }
    counts
}

/// Notes which outer layers are read.
#[derive(Default)]
struct Reads(Mutex<Vec<(Node, EnumSet<Face>)>>);

impl ChunkSource for Reads {
    fn chunk(&self, _: u32, _: ChunkPos) -> Chunk {
        unreachable!("border masks only need outer layers")
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        self.0
            .lock()
            .unwrap()
            .push((Node { level, pos }, face.into()));
        FaceMask::from_fn(face, |_| false)
    }

    fn voxel(&self, _: u32, _: VoxelPos) -> Voxel {
        AIR
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        0..0
    }
}

#[test]
fn affected_meshes_are_those_that_read_the_changed_layer() {
    let mut readers: FxHashMap<(Node, EnumSet<Face>), FxHashSet<Node>> = FxHashMap::default();
    for level in 0..=2 {
        for pos in voxels_in(IVec3::splat(-6), IVec3::splat(6)).map(ChunkPos) {
            let reads = Reads::default();
            border_masks(&reads, level, pos, MAX_LEVEL);
            for read in reads.0.into_inner().unwrap() {
                readers.entry(read).or_default().insert(Node { level, pos });
            }
        }
    }

    for pos in voxels_in(IVec3::splat(-2), IVec3::splat(2)).map(ChunkPos) {
        for face in Face::ALL {
            let node = Node { level: 1, pos };
            let faces = face.into();
            let affected = affected_meshes(&[ChangedChunk { node, faces }]);

            let mut expected = readers[&(node, faces)].clone();
            expected.insert(node);
            assert_eq!(affected, expected, "{node:?} {face:?}");
        }
    }
}

#[test]
fn affected_meshes_cover_every_changed_mesh() {
    // Ground level with the chunk border at 62, so edits cross it in every direction.
    let world = EditedWorld::new(Flat(62));
    let corner = EditShape::Block(IVec3::splat(15));
    let counts = check_affected(
        &world,
        &[
            place(corner, WOOD),
            place(EditShape::Block(ivec3(15, 16, 15)), WOOD),
            remove(EditShape::Block(ivec3(15, 14, 16))),
            place(EditShape::Voxel(ivec3(59, 62, 61)), WHITE),
            remove(EditShape::Voxel(ivec3(62, 61, 30))),
            remove(corner),
            place(EditShape::Voxel(ivec3(30, 62, 30)), WOOD),
        ],
    );
    // Make sure coarse meshes changed too, not just full-detail ones.
    assert!(counts.iter().all(|&n| n > 0), "{counts:?}");
}

#[test]
fn affected_meshes_cover_edits_on_real_terrain() {
    let terrain = Bumps::new(6, 30.0);
    let mut commands = Vec::new();
    for (x, z) in [(61, 61), (62, 123), (124, 62), (-1, -1)] {
        let h = terrain.height(x, z);
        commands.push(remove(EditShape::block_at(ivec3(x, h - 1, z))));
        commands.push(place(EditShape::block_at(ivec3(x, h + 4, z)), WOOD));
    }
    let counts = check_affected(&EditedWorld::new(terrain), &commands);
    assert!(counts[1] > 0, "{counts:?}");
}

#[test]
fn room_is_counted_in_full_detail_chunks() {
    let world = EditedWorld::new(Flat(0));
    let block = |x| place(EditShape::Block(ivec3(x, 100, 0)), STONE);
    assert!(!world.has_room_for(&block(0), 0));
    assert!(world.has_room_for(&block(0), 1));
    world.apply(&block(0));
    assert!(world.edited_count() > 2, "coarser ones too");

    // The same chunk, another one, and two at once.
    let voxel = |x| place(EditShape::Voxel(ivec3(x, 400, 0)), STONE);
    assert!(world.has_room_for(&voxel(5), 1));
    assert!(!world.has_room_for(&voxel(62), 1));
    assert!(world.has_room_for(&voxel(62), 2));
    assert!(!world.has_room_for(&block(46), 2), "from 184 to 187");
    assert!(world.has_room_for(&block(46), 3));
}
