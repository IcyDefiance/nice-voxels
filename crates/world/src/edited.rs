//! The world as it is played: terrain generated from the seed, plus players' edits.
//!
//! Untouched terrain is never stored: anyone with the seed can generate it. Only chunks an edit
//! has touched are kept, so saving or sending the world means only those, or the commands that
//! made them.

use crate::chunk::{AIR, CHUNK_SIZE, CHUNK_VOLUME, Chunk, Voxel, index, position};
use crate::diff::{ChunkDiff, DiffError};
use crate::edit::EditCommand;
use crate::face_mask::FaceMask;
use crate::lod::coarse_voxel;
use crate::lod_tree::Node;
use crate::positions::{
    ChunkPos, Face, LocalPos, VoxelPos, chunks_in, local_pos, split, voxels_in,
};
use crate::source::ChunkSource;
use enumset::EnumSet;
use fixedbitset::FixedBitSet;
use glam::{IVec3, USizeVec3};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use std::sync::{Arc, RwLock, RwLockReadGuard, RwLockWriteGuard};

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
pub(crate) mod tests;
