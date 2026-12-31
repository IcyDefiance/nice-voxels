//! The world as it is played: terrain generated from the seed, plus players' edits.
//!
//! Untouched terrain is never stored: anyone with the seed can generate it. Only chunks an edit
//! has touched are kept, so saving or sending the world means only those, or the commands that
//! made them.

use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

use enumset::EnumSet;
use fixedbitset::FixedBitSet;
use glam::{IVec3, USizeVec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index, position};
use crate::diff::{ChunkDiff, DiffError};
use crate::edit::EditCommand;
use crate::face_mask::FaceMask;
use crate::lod::coarse_voxel;
use crate::lod_tree::Node;
use crate::positions::{
    ChunkPos, Face, LocalPos, VoxelPos, chunks_in, local_pos, split, voxels_in,
};
use crate::source::{ChunkSource, SourceFailed};

/// The coarsest LOD level edits are carried up to.
pub const MAX_LEVEL: u32 = 12;

/// A chunk an edit changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangedChunk {
    pub node: Node,
    /// The sides where voxels changed in the outer layer.
    pub faces: EnumSet<Face>,
}

/// What an edit changed, at every LOD level, finest first.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct EditResult {
    pub changed: Vec<ChangedChunk>,
}

impl EditResult {
    /// Whether nothing changed.
    pub fn is_empty(&self) -> bool {
        self.changed.is_empty()
    }
}

/// The voxels an edit changed, as they were before it.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Overwritten(Vec<(VoxelPos, Voxel)>);

/// Edited chunks, by LOD level and position.
type Edits = FxHashMap<Node, Arc<Chunk>>;

/// Terrain plus edits. A [`ChunkSource`], so the renderer draws it like plain terrain.
///
/// Changes go through [`apply`](Self::apply). It takes `&self` so that background threads
/// can keep reading while the main thread edits; each read holds the lock only long enough to
/// look up a chunk.
pub struct EditedWorld {
    /// The terrain without any edits.
    base: Box<dyn ChunkSource>,
    /// The chunks that edits changed, as they are now, at every level where the edits show.
    edits: RwLock<Edits>,
}

impl EditedWorld {
    /// A world with no edits yet.
    pub fn new(base: impl ChunkSource + 'static) -> Self {
        Self {
            base: Box::new(base),
            edits: RwLock::default(),
        }
    }

    /// The terrain without any edits.
    pub fn generated(&self) -> &dyn ChunkSource {
        &*self.base
    }

    /// Locks the edits for reading. If another thread panicked while changing them, this carries on
    /// with the edits as they are, rather than making every other thread panic too. At worst, the
    /// edit it was making is half done.
    fn read_edits(&self) -> RwLockReadGuard<'_, Edits> {
        self.edits.read().unwrap_or_else(|e| e.into_inner())
    }

    /// Locks the edits for writing, and treats panics like [`read_edits`](Self::read_edits).
    fn write_edits(&self) -> RwLockWriteGuard<'_, Edits> {
        self.edits.write().unwrap_or_else(|e| e.into_inner())
    }

    /// The edited chunk at `node`, if any edit has touched it.
    pub fn edited(&self, node: Node) -> Option<Arc<Chunk>> {
        self.read_edits().get(&node).cloned()
    }

    /// How many chunks are edited, over all levels.
    pub fn edited_count(&self) -> usize {
        self.read_edits().len()
    }

    /// Whether at most `max` full-detail chunks are edited after `command`. Always true if it only
    /// touches chunks that are edited already.
    pub fn has_room_for(&self, command: &EditCommand, max: usize) -> bool {
        let edits = self.read_edits();
        let (first, end) = command.shape.bounds();
        let is_new = |&pos: &ChunkPos| !edits.contains_key(&Node { level: 0, pos });
        let new = chunks_in(first, end).filter(is_new).count();

        // Counting takes a while, so only do it once that many are edited over all levels.
        if new == 0 || edits.len() + new <= max {
            return true;
        }
        edits.keys().filter(|node| node.level == 0).count() + new <= max
    }

    /// Every edited chunk, at every level, in no particular order.
    pub fn edited_nodes(&self) -> Vec<Node> {
        self.read_edits().keys().copied().collect()
    }

    /// Edited full-detail chunks, sorted by position. With the seed, these are the whole world.
    pub fn edited_full_detail(&self) -> Vec<(ChunkPos, Arc<Chunk>)> {
        let mut chunks: Vec<_> = self
            .read_edits()
            .iter()
            .filter(|(node, _)| node.level == 0)
            .map(|(node, chunk)| (node.pos, chunk.clone()))
            .collect();

        chunks.sort_unstable_by_key(|(pos, _)| pos.to_array());
        chunks
    }

    /// The world with the edits in `diffs` already made.
    ///
    /// Coarser levels are rebuilt from the voxels that differ, and come out the same as if the
    /// edits had been applied one by one. Runs on the threads of the current rayon pool.
    ///
    /// The diffs must have passed [`ChunkDiff::validate`].
    pub fn from_diffs(
        base: impl ChunkSource + 'static,
        diffs: impl IntoIterator<Item = (ChunkPos, ChunkDiff)>,
    ) -> Result<Self, DiffError> {
        let diffs: Vec<_> = diffs.into_iter().collect();
        let positions: FxHashSet<_> = diffs.iter().map(|(pos, _)| pos).collect();
        if positions.len() < diffs.len() {
            return Err(DiffError::DuplicateChunk);
        }

        let rebuilt: Vec<_> = diffs
            .par_iter()
            .map(|(pos, diff)| {
                if !pos.is_in_world() {
                    return Err(DiffError::OutsideWorld);
                }

                Ok(rebuild(&base, 0, *pos, diff.changes()?))
            })
            .collect::<Result<_, _>>()?;

        let mut edits = Edits::default();
        let mut above = store(&mut edits, 0, rebuilt);

        for level in 1..=MAX_LEVEL {
            // Brings the changes to the same chunk together, to rebuild each chunk once.
            above.sort_unstable_by_key(|(pos, _)| pos.to_array());

            let rebuilt: Vec<_> = above
                .par_chunk_by(|a, b| a.0 == b.0)
                .map(|group| {
                    let changes = group.iter().flat_map(|(_, changes)| changes);
                    rebuild(&base, level, group[0].0, changes.copied())
                })
                .collect();

            above = store(&mut edits, level, rebuilt);
        }

        let world = Self::new(base);
        *world.write_edits() = edits;
        Ok(world)
    }

    /// What edits changed in the full-detail chunk at `pos`, given that chunk as edited.
    pub fn diff(&self, pos: ChunkPos, edited: &Chunk) -> ChunkDiff {
        ChunkDiff::between(&self.base.chunk(0, pos), edited)
    }

    /// Applies a command. Doesn't check [`EditCommand::validate`]; the caller decides what to
    /// accept.
    ///
    /// Full-detail voxels change first. Then each coarser level recomputes the voxels above the
    /// edit, up to the first level where nothing changes.
    ///
    /// A coarse voxel is solid if at least half of the eight voxels under it are, and takes their
    /// most common material. If that gives the same as it would for the untouched terrain, it keeps
    /// the terrain as generated at its level instead. So every coarse voxel depends only on the
    /// voxels under it, whatever the order of the commands that made them.
    pub fn apply(&self, command: &EditCommand) -> EditResult {
        self.apply_recording(command).0
    }

    /// [`apply`](Self::apply), also returning what [`restore`](Self::restore) needs to undo it.
    pub fn apply_recording(&self, command: &EditCommand) -> (EditResult, Overwritten) {
        let mut edits = self.write_edits();
        let (min, max) = command.shape.bounds();
        let (mut values, mut overwritten) = (Vec::new(), Vec::new());

        for voxel_pos in voxels_in(min, max) {
            let old = self.lookup(&edits, 0, voxel_pos);
            let new = command.op.apply(old);

            if new != old {
                values.push((voxel_pos, new));
                overwritten.push((voxel_pos, old));
            }
        }

        let result = self.set_voxels(&mut edits, values);
        (result, Overwritten(overwritten))
    }

    /// Puts back the voxels an edit overwrote. Edits made after it to the same voxels must be
    /// undone first.
    pub fn restore(&self, overwritten: &Overwritten) -> EditResult {
        self.set_voxels(&mut self.write_edits(), overwritten.0.clone())
    }

    /// Sets full-detail voxels, then updates the coarser levels.
    fn set_voxels(&self, edits: &mut Edits, mut values: Vec<(VoxelPos, Voxel)>) -> EditResult {
        let mut result = EditResult::default();

        let positions = || values.iter().map(|(voxel_pos, _)| *voxel_pos);
        let (Some(mut min), Some(mut last)) = (
            positions().reduce(IVec3::min),
            positions().reduce(IVec3::max),
        ) else {
            return result;
        };

        let mut level = 0;
        while self.write(edits, level, &values, &mut result) && level < MAX_LEVEL {
            level += 1;
            min = min.div_euclid(IVec3::splat(2));
            last = last.div_euclid(IVec3::splat(2));

            values.clear();
            for voxel_pos in voxels_in(min, last + 1) {
                values.push((voxel_pos, self.coarse_value(edits, level, voxel_pos)));
            }
        }

        result
    }

    /// The voxel at `voxel_pos` of `level`, edited or generated.
    fn lookup(&self, edits: &Edits, level: u32, voxel_pos: VoxelPos) -> Voxel {
        let (pos, local) = split(voxel_pos);

        match edits.get(&Node { level, pos }) {
            Some(chunk) => chunk.get(local),
            None => self.base.voxel(level, voxel_pos),
        }
    }

    /// The voxel at `voxel_pos` of coarse `level`, from the voxels under it.
    ///
    /// Follows the rule in [`apply`](Self::apply). Generating a level directly and downsampling the
    /// level below can differ by a voxel. Using the generated value wherever edits made no difference
    /// leaves no step where edited ground meets untouched ground, and removing what was placed
    /// restores the terrain exactly.
    fn coarse_value(&self, edits: &Edits, level: u32, voxel_pos: VoxelPos) -> Voxel {
        let below = level - 1;
        let first = voxel_pos * 2;
        let (pos, local) = split(first);

        // If nothing was edited in the chunk below, nothing under this voxel was.
        if let Some(chunk) = edits.get(&Node { level: below, pos }) {
            let edited = coarse_voxel_in(chunk, local);
            let generated = coarse_voxel(
                offsets_under().map(|offset| self.base.voxel(below, first + offset.as_ivec3())),
            );

            if edited != generated {
                return edited;
            }
        }

        self.base.voxel(level, voxel_pos)
    }

    /// Sets voxels of `level`, storing the chunks they're in on first change. Adds the chunks that
    /// changed to `result`, and returns whether any did.
    fn write(
        &self,
        edits: &mut Edits,
        level: u32,
        values: &[(VoxelPos, Voxel)],
        result: &mut EditResult,
    ) -> bool {
        let mut any_changed = false;

        for &(voxel_pos, voxel) in values {
            if self.lookup(edits, level, voxel_pos) == voxel {
                continue;
            }

            let (pos, local) = split(voxel_pos);
            let node = Node { level, pos };
            let chunk = edits
                .entry(node)
                .or_insert_with(|| Arc::new(self.base.chunk(level, pos)));
            Arc::make_mut(chunk).set(local, voxel);

            let touched = |face: &Face| local[face.axis() as usize] == face.layer();
            let faces = Face::ALL.into_iter().filter(touched).collect();

            any_changed = true;
            match result.changed.iter_mut().find(|chunk| chunk.node == node) {
                Some(chunk) => chunk.faces |= faces,
                None => result.changed.push(ChangedChunk { node, faces }),
            }
        }

        any_changed
    }
}

/// What changes in a chunk: the indices of voxels, and what they become.
type Changes = Vec<(usize, Voxel)>;

/// A chunk with edits made to it.
struct Rebuilt {
    pos: ChunkPos,
    chunk: Chunk,
    /// What the edits change in the chunk's parent.
    above: Changes,
}

/// The chunk at `pos` as generated, with `changes` made to it. `None` if they change nothing.
fn rebuild(
    base: &impl ChunkSource,
    level: u32,
    pos: ChunkPos,
    changes: impl Iterator<Item = (usize, Voxel)>,
) -> Option<Rebuilt> {
    let mut changes = changes.peekable();
    // Before generating the chunk, which takes much longer.
    changes.peek()?;

    let generated = base.chunk(level, pos);
    let mut chunk = generated.clone();
    let mut changed = Vec::new();

    for (i, voxel) in changes {
        if chunk.set(position(i), voxel) {
            changed.push(i);
        }
    }

    if changed.is_empty() {
        return None;
    }

    let above = changes_above(pos, &generated, &chunk, changed.into_iter());
    Some(Rebuilt { pos, chunk, above })
}

/// Stores the chunks of one level in `edits`. Returns what changes in the chunks above them, with the
/// positions of those.
fn store(edits: &mut Edits, level: u32, rebuilt: Vec<Option<Rebuilt>>) -> Vec<(ChunkPos, Changes)> {
    let mut changes = Vec::new();

    for Rebuilt { pos, chunk, above } in rebuilt.into_iter().flatten() {
        edits.insert(Node { level, pos }, Arc::new(chunk));
        changes.push((pos.parent(), above));
    }

    changes
}

/// Where the eight voxels under a coarse one are, counted from the first of them.
fn offsets_under() -> [LocalPos; 8] {
    std::array::from_fn(|i| local_pos(i & 1, i >> 1 & 1, i >> 2))
}

/// The coarse voxel that eight voxels of `chunk` make. `first` is the one nearest the chunk's origin.
fn coarse_voxel_in(chunk: &Chunk, first: LocalPos) -> Voxel {
    coarse_voxel(offsets_under().map(|offset| chunk.get(first + offset)))
}

/// What edits to the chunk at `pos` change in its parent: the indices of coarse voxels there, and what
/// they become. Each comes once, in order.
///
/// A coarse voxel is only listed if [`coarse_voxel`] makes something else of the edited voxels than of
/// the generated ones. `changed` has the indices of the voxels that differ.
fn changes_above(
    pos: ChunkPos,
    generated: &Chunk,
    edited: &Chunk,
    changed: impl Iterator<Item = usize>,
) -> Changes {
    // The parent is twice as wide, so the chunk covers one half of it along each axis.
    let corner = USizeVec3::select(
        pos.half(),
        USizeVec3::splat(CHUNK_SIZE / 2),
        USizeVec3::ZERO,
    );
    let mut above = FixedBitSet::with_capacity(CHUNK_VOLUME);

    for i in changed {
        let coarse = corner + position(i) / 2;
        above.insert(index(coarse.x, coarse.y, coarse.z));
    }

    let change = |i| {
        // The first of the eight voxels under it, in this chunk.
        let first = (position(i) - corner) * 2;
        let voxel = coarse_voxel_in(edited, first);
        let before = coarse_voxel_in(generated, first);

        (voxel != before).then_some((i, voxel))
    };
    above.ones().filter_map(change).collect()
}

impl ChunkSource for EditedWorld {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        match self.edited(Node { level, pos }) {
            Some(chunk) => (*chunk).clone(),
            None => self.base.chunk(level, pos),
        }
    }

    fn face_mask(&self, level: u32, pos: ChunkPos, face: Face) -> FaceMask {
        match self.edited(Node { level, pos }) {
            Some(chunk) => chunk.face_mask(face),
            None => self.base.face_mask(level, pos, face),
        }
    }

    fn voxel(&self, level: u32, voxel_pos: VoxelPos) -> Voxel {
        self.lookup(&self.read_edits(), level, voxel_pos)
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        let edits = self.read_edits();

        chunks_in(min, max).any(|pos| {
            let origin = pos.origin();
            let min = min.max(origin);
            let max = max.min(origin + CHUNK_SIZE as i32);

            match edits.get(&Node { level: 0, pos }) {
                Some(chunk) => voxels_in(min - origin, max - origin)
                    .any(|local| chunk.get(local.as_usizevec3()) != AIR),
                None => self.base.any_solid(min, max),
            }
        })
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        self.base.surface_range()
    }

    fn failure(&self) -> Option<SourceFailed> {
        self.base.failure()
    }
}

/// The chunks whose meshes may need rebuilding after `changed`: each changed chunk, and every
/// chunk whose [`border_masks`](crate::border_masks) read a changed outer layer. That is the
/// neighbour across the face at the same level, the one coarser chunk over it, and the four finer
/// chunks along it.
pub fn affected_meshes(changed: &[ChangedChunk]) -> FxHashSet<Node> {
    let mut affected = FxHashSet::default();

    for &ChangedChunk { node, faces } in changed {
        affected.insert(node);

        for face in faces {
            let neighbour = node.neighbour(face);
            affected.insert(neighbour);

            // Otherwise it's the changed chunk's own parent.
            if neighbour.parent() != node.parent() {
                affected.insert(neighbour.parent());
            }

            if node.level > 0 {
                for child in neighbour.children() {
                    // Only the four that touch the changed chunk.
                    if (child.pos - face.direction()).parent() == node.pos {
                        affected.insert(child);
                    }
                }
            }
        }
    }

    affected
}

#[cfg(test)]
pub(crate) mod tests {
    use std::sync::Mutex;

    use glam::ivec3;

    use super::*;
    use crate::bumps::Bumps;
    use crate::chunk::{AIR, CHUNK_VOLUME};
    use crate::edit::{EditOp, EditShape};
    use crate::material::testing::{BRICK, PLACEABLE, STONE, WHITE, WOOD};
    use crate::mesh::ChunkMesher;
    use crate::source::border_masks;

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
}
