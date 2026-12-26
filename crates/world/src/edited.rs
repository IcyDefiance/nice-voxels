//! The world as it is played: terrain generated from the seed, plus players' edits.
//!
//! Untouched terrain is never stored: anyone with the seed can generate it. Only chunks an edit
//! has touched are kept, so saving or sending the world means only those, or the commands that
//! made them.

use std::sync::{Arc, RwLock, RwLockReadGuard};

use glam::IVec3;
use rustc_hash::FxHashMap;

use crate::chunk::{AIR, CHUNK_SIZE, Chunk, Voxel, index, position};
use crate::diff::{ChunkDiff, DiffError};
use crate::edit::{EditCommand, chunk_in_limits};
use crate::face_mask::FaceMask;
use crate::lod::coarse_voxel;
use crate::lod_tree::Node;
use crate::material::MaterialRegistry;
use crate::positions::{ChunkPos, Face, LocalPos, VoxelPos, split};
use crate::source::ChunkSource;

/// The coarsest LOD level edits are carried up to. The game's 16.4 km view needs level 7.
pub const MAX_LEVEL: u32 = 12;

/// Edited chunks, by LOD level and position.
type Edits = FxHashMap<Node, Arc<Chunk>>;

/// Terrain plus edits. A [`ChunkSource`], so the renderer draws it like plain terrain.
///
/// Changes go through [`apply`](Self::apply). It takes `&self` so that background threads
/// can keep reading while the main thread edits; each read holds the lock only long enough to
/// look up a chunk.
pub struct EditedWorld {
    base: Box<dyn ChunkSource>,
    edits: RwLock<Edits>,
}

/// A chunk an edit changed.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ChangedChunk {
    pub node: Node,
    /// Bit `face as u8` is set if voxels changed in the outer layer on that [`Face`]'s side.
    pub faces: u8,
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

    fn read(&self) -> RwLockReadGuard<'_, Edits> {
        self.edits.read().unwrap_or_else(|e| e.into_inner())
    }

    /// The edited chunk at `node`, if any edit has touched it.
    pub fn edited(&self, node: Node) -> Option<Arc<Chunk>> {
        self.read().get(&node).cloned()
    }

    /// Edited chunks, at every level.
    pub fn edited_count(&self) -> usize {
        self.read().len()
    }

    /// Every edited chunk, at every level, in no particular order.
    pub fn edited_nodes(&self) -> Vec<Node> {
        self.read().keys().copied().collect()
    }

    /// Edited full-detail chunks, sorted by position. With the seed, these are the whole world.
    pub fn edited_full_detail(&self) -> Vec<(Node, Arc<Chunk>)> {
        let mut out: Vec<_> = self
            .read()
            .iter()
            .filter(|(n, _)| n.level == 0)
            .map(|(n, c)| (*n, c.clone()))
            .collect();
        out.sort_unstable_by_key(|(n, _)| n.pos.to_array());
        out
    }

    /// The world with the edits in `diffs` already made: what a joining client is sent.
    ///
    /// Coarser levels are rebuilt from the voxels that differ, and come out the same as if the
    /// edits had been applied one by one. Uses all of the computer's threads.
    pub fn from_diffs(
        base: impl ChunkSource + 'static,
        diffs: impl IntoIterator<Item = (ChunkPos, ChunkDiff)>,
        materials: &MaterialRegistry,
    ) -> Result<Self, DiffError> {
        let threads = all_threads();
        let world = Self::new(base);
        let mut edits = Edits::default();
        let diffs: Vec<_> = diffs.into_iter().collect();
        let rebuilt = in_parallel(&diffs, threads, |(pos, diff)| {
            if !chunk_in_limits(*pos) {
                return Err(DiffError::OutsideWorld);
            }
            let (chunk, indices) = diff.apply_to(&world.base.chunk(0, *pos), materials)?;
            Ok((*pos, Arc::new(chunk), indices))
        });
        // The voxels of the current level that differ from the generated terrain.
        let mut changed: Vec<VoxelPos> = Vec::new();
        for chunk in rebuilt {
            let (pos, chunk, indices) = chunk?;
            let origin = pos.origin();
            changed.extend(indices.into_iter().map(|i| origin + position(i).as_ivec3()));
            if edits.insert(Node { level: 0, pos }, chunk).is_some() {
                return Err(DiffError::DuplicateChunk);
            }
        }
        for level in 1..=MAX_LEVEL {
            // Sorted by chunk, to rebuild each chunk by itself.
            let mut above: Vec<(ChunkPos, usize)> = changed
                .iter()
                .map(|p| {
                    let (pos, l) = split(p.div_euclid(IVec3::splat(2)));
                    (pos, index(l.x, l.y, l.z))
                })
                .collect();
            above.sort_unstable_by_key(|(pos, i)| (pos.to_array(), *i));
            above.dedup();
            let chunks: Vec<_> = above.chunk_by(|a, b| a.0 == b.0).collect();
            let rebuilt = in_parallel(&chunks, threads, |voxels| {
                let pos = voxels[0].0;
                let mut chunk = None;
                let mut changed = Vec::new();
                for &(_, i) in *voxels {
                    let l = position(i);
                    let p = pos.origin() + l.as_ivec3();
                    let voxel = world.coarse_value(&edits, level, p);
                    if voxel != world.base.voxel(level, p) {
                        let chunk = chunk.get_or_insert_with(|| world.base.chunk(level, pos));
                        chunk.set(l, voxel);
                        changed.push(p);
                    }
                }
                chunk.map(|chunk| (Node { level, pos }, Arc::new(chunk), changed))
            });
            changed.clear();
            for (node, chunk, voxels) in rebuilt.into_iter().flatten() {
                edits.insert(node, chunk);
                changed.extend(voxels);
            }
        }
        *world.edits.write().unwrap_or_else(|e| e.into_inner()) = edits;
        Ok(world)
    }

    /// What edits changed in the full-detail chunk at `pos`, given that chunk as edited.
    pub fn diff(&self, pos: ChunkPos, edited: &Chunk) -> ChunkDiff {
        ChunkDiff::between(&self.base.chunk(0, pos), edited)
    }

    /// Applies a command. Doesn't check [`EditCommand::validate`]; the caller decides what to
    /// accept.
    ///
    /// This is the only way the world changes, apart from a client taking back its own edits with
    /// [`restore`](Self::restore).
    ///
    /// Full-detail voxels change first. Then each coarser level recomputes the voxels above the
    /// edit, and stops at the first level where nothing changes. A coarse voxel takes
    /// [`downsample`](crate::downsample)'s rule of the eight voxels under it, unless that gives the
    /// same as it would for the untouched terrain; then it keeps the terrain as generated at its
    /// level. So every coarse voxel depends only on the voxels under it, whatever the order of the
    /// commands that made them.
    pub fn apply(&self, command: &EditCommand) -> EditResult {
        self.apply_recording(command).0
    }

    /// [`apply`](Self::apply), also returning what [`restore`](Self::restore) needs to undo it.
    pub fn apply_recording(&self, command: &EditCommand) -> (EditResult, Overwritten) {
        let mut edits = self.edits.write().unwrap_or_else(|e| e.into_inner());
        let (min, max) = command.shape.bounds();
        let (mut values, mut overwritten) = (Vec::new(), Vec::new());
        for_each_voxel(min, max, |p| {
            let old = self.lookup(&edits, 0, p);
            let new = command.op.apply(old);
            if new != old {
                values.push((p, new));
                overwritten.push((p, old));
            }
        });
        let result = self.set_voxels(&mut edits, min, max, values);
        (result, Overwritten(overwritten))
    }

    /// Puts back the voxels an edit overwrote. Edits made after it to the same voxels must be
    /// undone first.
    pub fn restore(&self, overwritten: &Overwritten) -> EditResult {
        let Some(&(first, _)) = overwritten.0.first() else {
            return EditResult::default();
        };
        let (mut min, mut max) = (first, first + 1);
        for &(p, _) in &overwritten.0 {
            min = min.min(p);
            max = max.max(p + 1);
        }
        let mut edits = self.edits.write().unwrap_or_else(|e| e.into_inner());
        self.set_voxels(&mut edits, min, max, overwritten.0.clone())
    }

    /// Sets full-detail voxels, all between `min` and `max`, then updates the coarser levels.
    fn set_voxels(
        &self,
        edits: &mut Edits,
        mut min: VoxelPos,
        mut max: VoxelPos,
        mut values: Vec<(VoxelPos, Voxel)>,
    ) -> EditResult {
        let mut result = EditResult::default();
        for level in 0..=MAX_LEVEL {
            if level > 0 {
                min = min.div_euclid(IVec3::splat(2));
                max = (max + 1).div_euclid(IVec3::splat(2));
                values.clear();
                for_each_voxel(min, max, |p| {
                    values.push((p, self.coarse_value(edits, level, p)));
                });
            }
            if !self.write(edits, level, &values, &mut result) {
                break;
            }
        }
        result
    }

    /// The voxel at `p` of `level`, edited or generated.
    fn lookup(&self, edits: &Edits, level: u32, p: VoxelPos) -> Voxel {
        let (pos, l) = split(p);
        match edits.get(&Node { level, pos }) {
            Some(chunk) => chunk.get(l),
            None => self.base.voxel(level, p),
        }
    }

    /// The voxel at `p` of coarse `level`, from the voxels under it.
    ///
    /// [`downsample`](crate::downsample)'s rule makes one voxel of the eight under it. If that
    /// gives the same as it would for the terrain as generated, the voxel is the terrain as
    /// generated at this level; otherwise it is that result. Generating a level directly and
    /// downsampling the level below can differ by a voxel, so using the generated value wherever
    /// edits made no difference leaves no step where edited ground meets untouched ground, and
    /// removing what was placed restores the terrain exactly.
    fn coarse_value(&self, edits: &Edits, level: u32, p: VoxelPos) -> Voxel {
        let children: [VoxelPos; 8] = std::array::from_fn(|j| {
            p * 2 + IVec3::new(j as i32 & 1, (j as i32 >> 1) & 1, j as i32 >> 2)
        });
        let now = coarse_voxel(children.map(|c| self.lookup(edits, level - 1, c)));
        let generated = coarse_voxel(children.map(|c| self.base.voxel(level - 1, c)));
        if now == generated {
            self.base.voxel(level, p)
        } else {
            now
        }
    }

    /// Sets voxels of `level`, storing the chunks they're in on first change. Returns whether any
    /// changed.
    fn write(
        &self,
        edits: &mut Edits,
        level: u32,
        values: &[(VoxelPos, Voxel)],
        result: &mut EditResult,
    ) -> bool {
        // Changed chunks with the bounds of what changed in each.
        let mut touched: Vec<(Node, LocalPos, LocalPos)> = Vec::new();
        for &(p, voxel) in values {
            if self.lookup(edits, level, p) == voxel {
                continue;
            }
            let (pos, l) = split(p);
            let node = Node { level, pos };
            let chunk = edits
                .entry(node)
                .or_insert_with(|| Arc::new(self.base.chunk(level, pos)));
            Arc::make_mut(chunk).set(l, voxel);
            match touched.iter_mut().find(|(n, ..)| *n == node) {
                Some((_, lo, hi)) => {
                    *lo = lo.min(l);
                    *hi = hi.max(l + 1);
                }
                None => touched.push((node, l, l + 1)),
            }
        }
        for &(node, lo, hi) in &touched {
            let mut faces = 0;
            for face in Face::ALL {
                let axis = face.axis() as usize;
                let touched = (lo[axis]..hi[axis]).contains(&face.layer());
                faces |= u8::from(touched) << face as u8;
            }
            result.changed.push(ChangedChunk { node, faces });
        }
        !touched.is_empty()
    }
}

/// How many threads the computer can run at once.
pub fn all_threads() -> usize {
    std::thread::available_parallelism().map_or(1, |n| n.get())
}

/// Calls `f` for each item on up to `threads` threads. The results are in the items' order.
pub(crate) fn in_parallel<T: Sync, R: Send>(
    items: &[T],
    threads: usize,
    f: impl Fn(&T) -> R + Sync,
) -> Vec<R> {
    // Starting a thread isn't worth it for a few items.
    let share = items.len().div_ceil(threads).max(8);
    if items.len() <= share {
        return items.iter().map(f).collect();
    }
    std::thread::scope(|scope| {
        let f = &f;
        let threads: Vec<_> = items
            .chunks(share)
            .map(|items| scope.spawn(move || items.iter().map(f).collect::<Vec<_>>()))
            .collect();
        let results = threads.into_iter().map(|t| match t.join() {
            Ok(results) => results,
            Err(panic) => std::panic::resume_unwind(panic),
        });
        results.flatten().collect()
    })
}

/// Calls `f` for each voxel from `min` (inclusive) to `max` (exclusive).
pub(crate) fn for_each_voxel(min: VoxelPos, max: VoxelPos, mut f: impl FnMut(VoxelPos)) {
    for y in min.y..max.y {
        for x in min.x..max.x {
            for z in min.z..max.z {
                f(IVec3::new(x, y, z));
            }
        }
    }
}

/// Calls `f` for each chunk with voxels from `min` (inclusive) to `max` (exclusive).
pub(crate) fn for_each_chunk(min: VoxelPos, max: VoxelPos, mut f: impl FnMut(ChunkPos)) {
    let (first, last) = (split(min).0, split(max - 1).0);
    for_each_voxel(*first, *last + 1, |pos| f(ChunkPos(pos)));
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

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        self.lookup(&self.read(), level, p)
    }

    fn any_solid(&self, min: VoxelPos, max: VoxelPos) -> bool {
        if min.cmpge(max).any() {
            return false;
        }
        let size = IVec3::splat(CHUNK_SIZE as i32);
        let edits = self.read();
        let mut found = false;
        for_each_chunk(min, max, |pos| {
            if found {
                return;
            }
            let origin = pos.origin();
            let (min, max) = (min.max(origin), max.min(origin + size));
            found = match edits.get(&Node { level: 0, pos }) {
                None => self.base.any_solid(min, max),
                Some(chunk) => {
                    let (min, max) = ((min - origin).as_usizevec3(), (max - origin).as_usizevec3());
                    let mut columns =
                        (min.y..max.y).flat_map(|y| (min.x..max.x).map(move |x| (x, y)));
                    columns.any(|(x, y)| {
                        (min.z..max.z).any(|z| chunk.get(LocalPos::new(x, y, z)) != AIR)
                    })
                }
            };
        });
        found
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        self.base.surface_range()
    }
}

/// The chunks whose meshes may need rebuilding after `changed`: each changed chunk, and every
/// chunk whose [`border_masks`](crate::border_masks) read a changed outer layer. That is the
/// neighbour across the face at the same level, the one coarser chunk over it, and the four finer
/// chunks along it.
pub fn affected_meshes(changed: &[ChangedChunk]) -> Vec<Node> {
    let mut out = Vec::new();
    let mut push = |n: Node| {
        if !out.contains(&n) {
            out.push(n);
        }
    };
    for c in changed {
        let node = c.node;
        push(node);
        for face in Face::ALL {
            if c.faces >> face as u8 & 1 == 0 {
                continue;
            }
            let next = Node {
                pos: node.pos + face.direction(),
                ..node
            };
            push(next);
            if next.parent() != node.parent() {
                push(next.parent());
            }
            if node.level > 0 {
                for child in next.children() {
                    if (child.pos - face.direction()).parent() == node.pos {
                        push(child);
                    }
                }
            }
        }
    }
    out
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::bumps::Bumps;
    use crate::chunk::{AIR, CHUNK_VOLUME};
    use crate::edit::{EditOp, EditShape};
    use crate::material::testing::{self, PLACEABLE, STONE, WHITE, WOOD, materials};
    use crate::mesh::ChunkMesher;
    use crate::source::border_masks;

    /// Flat ground: stone below `height` full-detail voxels, air above.
    pub(crate) struct Flat(pub i32);

    impl ChunkSource for Flat {
        fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
            let mut dense = vec![AIR; CHUNK_VOLUME];
            for y in 0..CHUNK_SIZE {
                let p = IVec3::new(0, pos.origin().y + y as i32, 0);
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
        let p = IVec3::new(5, 0, 7);
        assert_eq!(world.voxel(0, p), AIR);
        world.apply(&place(EditShape::Voxel(p), WOOD));
        assert_eq!(world.voxel(0, p), WOOD);
        world.apply(&remove(EditShape::Voxel(p)));
        assert_eq!(world.voxel(0, p), AIR);

        // Dig a 1 m hole in the ground, then fill it with a block.
        let cell = IVec3::new(2, -1, 3);
        world.apply(&remove(EditShape::Block(cell)));
        let (min, max) = EditShape::Block(cell).bounds();
        for_each_voxel(min, max, |q| assert_eq!(world.voxel(0, q), AIR));
        world.apply(&place(EditShape::Block(cell), WHITE));
        for_each_voxel(min, max, |q| assert_eq!(world.voxel(0, q), WHITE));
        assert_eq!(world.voxel(0, max), AIR);
        assert_eq!(world.voxel(0, min - 1), STONE);
    }

    #[test]
    fn placing_a_block_fills_only_air() {
        // The ground's top is halfway up cell y = 0.
        let world = EditedWorld::new(Flat(2));
        world.apply(&place(EditShape::Block(IVec3::ZERO), WOOD));
        assert_eq!(world.voxel(0, IVec3::new(1, 1, 1)), STONE);
        assert_eq!(world.voxel(0, IVec3::new(1, 2, 1)), WOOD);
        assert_eq!(world.voxel(0, IVec3::new(1, 3, 1)), WOOD);
        // Removing clears the whole cell.
        world.apply(&remove(EditShape::Block(IVec3::ZERO)));
        assert_eq!(world.voxel(0, IVec3::new(1, 1, 1)), AIR);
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
        let result = world.apply(&place(EditShape::Voxel(IVec3::new(20, h, 20)), WOOD));
        let edited = world.edited_full_detail();
        assert_eq!(edited.len(), 1);
        assert_eq!(level0(&result), [edited[0].0.pos]);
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
        (0..count)
            .map(|_| {
                let mut p = || IVec3::new(random.next(200) - 100, 0, 0);
                let mut at = p();
                at.y = random.next(40) - 20;
                at.z = random.next(200) - 100;
                let shape = if random.next(2) == 0 {
                    EditShape::Voxel(at)
                } else {
                    EditShape::Block(EditShape::block_of(at))
                };
                if random.next(3) == 0 {
                    remove(shape)
                } else {
                    place(
                        shape,
                        Voxel::from_number(
                            PLACEABLE.start + random.next(PLACEABLE.len() as i32) as u16,
                        ),
                    )
                }
            })
            .collect()
    }

    #[test]
    fn replaying_commands_gives_the_same_world() {
        let commands = random_commands(11, 400);
        let worlds = [0, 1].map(|_| {
            let world = EditedWorld::new(Bumps::new(8, 30.0));
            for c in &commands {
                world.apply(c);
            }
            world
        });
        let [a, b] = &worlds;
        assert!(a.edited_count() > 20);
        assert_eq!(a.edited_count(), b.edited_count());
        for (node, chunk) in a.read().iter() {
            let b = b.read();
            let other = b.get(node).unwrap();
            assert!(chunk.voxels() == other.voxels(), "{node:?}");
        }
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
            assert_eq!(c.faces.count_ones(), 3, "{c:?}");
        }
        assert_eq!(world.voxel(0, IVec3::splat(61)), WOOD);
        assert_eq!(world.voxel(0, IVec3::splat(62)), WOOD);
    }

    #[test]
    fn a_voxel_on_a_face_marks_the_neighbour() {
        let world = EditedWorld::new(Flat(0));
        let result = world.apply(&place(EditShape::Voxel(IVec3::new(61, 5, 30)), WOOD));
        assert_eq!(level0(&result), [ChunkPos::ZERO]);
        assert_eq!(result.changed[0].faces, 1 << Face::PosX as u8);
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
                let cell = IVec3::new(x, top / 4, z);
                world.apply(&place(EditShape::Block(cell), BRICK_FOR_TEST));
            }
        }
        let at = |level: u32| IVec3::new(8 >> level, (top / 4 * 4 + 1) >> level, 8 >> level);
        // 1 m blocks survive to level 2 exactly, and a one-block plate is half of a level 3 voxel.
        for level in 0..=3 {
            assert_eq!(
                world.voxel(level, at(level)),
                BRICK_FOR_TEST,
                "level {level}"
            );
        }
        // Away from the plate, every level is the terrain as generated.
        for level in 0..=4 {
            for p in [IVec3::new(-300, 0, 40), IVec3::new(500, -20, 500)] {
                let p = p >> level as i32;
                assert_eq!(world.voxel(level, p), terrain.voxel(level, p));
            }
        }
    }

    const BRICK_FOR_TEST: Voxel = testing::BRICK;

    /// The coarse voxel the eight voxels under `p` make, at `level` − 1.
    fn from_below(source: &dyn ChunkSource, level: u32, p: VoxelPos) -> Voxel {
        coarse_voxel(std::array::from_fn(|j| {
            let child = IVec3::new(j as i32 & 1, (j as i32 >> 1) & 1, j as i32 >> 2);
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
                EditShape::Block(EditShape::block_of(IVec3::new(x, terrain.height(x, z), z)))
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
                for_each_voxel(lo, hi, |p| {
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
                });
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
                for_each_voxel(lo, hi, |p| {
                    assert_eq!(
                        a.voxel(level, p),
                        b.voxel(level, p),
                        "level {level}, voxel {p}"
                    );
                });
            }
        }
    }

    fn blocks_on_the_ground(terrain: &Bumps) -> Vec<EditShape> {
        (0..40)
            .map(|i| {
                let (x, z) = (i * 7 - 100, i * 5 - 60);
                EditShape::Block(EditShape::block_of(IVec3::new(x, terrain.height(x, z), z)))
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
        let before: Vec<Vec<Voxel>> = shapes
            .iter()
            .map(|s| {
                let (min, max) = s.bounds();
                let mut v = Vec::new();
                for_each_voxel(min, max, |p| v.push(terrain.voxel(0, p)));
                v
            })
            .collect();
        for (shape, before) in shapes.iter().zip(&before) {
            world.apply(&remove(*shape));
            let (min, max) = shape.bounds();
            let mut i = 0;
            for_each_voxel(min, max, |p| {
                if before[i] != AIR {
                    world.apply(&place(EditShape::Voxel(p), before[i]));
                }
                i += 1;
            });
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
            shuffled.apply(&place(above, BRICK_FOR_TEST));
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
                .map(|(node, chunk)| (node.pos, world.diff(node.pos, &chunk)))
                .collect();
            let bytes = postcard::to_stdvec(&diffs).unwrap();
            let diffs: Vec<(ChunkPos, ChunkDiff)> = postcard::from_bytes(&bytes).unwrap();
            let rebuilt = EditedWorld::from_diffs(terrain(), diffs, &materials()).unwrap();
            assert!(rebuilt.edited_count() > rebuilt.edited_full_detail().len());
            assert_same_voxels(&world, &rebuilt);
        }
    }

    #[test]
    fn bad_diffs_are_refused() {
        let from = |diffs: Vec<ChunkPos>| {
            let diffs = diffs.into_iter().map(|pos| (pos, ChunkDiff::default()));
            EditedWorld::from_diffs(Flat(0), diffs, &materials()).err()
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
                        pos: around + IVec3::new(dx, dy, dz),
                    };
                    let borders = border_masks(world, level, node.pos, top_level);
                    mesher.mesh_with_borders(&world.chunk(level, node.pos), &borders);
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

    #[test]
    fn affected_meshes_cover_every_changed_mesh() {
        // Ground level with the chunk border at 62, so edits cross it in every direction.
        let world = EditedWorld::new(Flat(62));
        let corner = EditShape::Block(IVec3::splat(15));
        let counts = check_affected(
            &world,
            &[
                place(corner, WOOD),
                place(EditShape::Block(IVec3::new(15, 16, 15)), WOOD),
                remove(EditShape::Block(IVec3::new(15, 14, 16))),
                place(EditShape::Voxel(IVec3::new(59, 62, 61)), WHITE),
                remove(EditShape::Voxel(IVec3::new(62, 61, 30))),
                remove(corner),
                place(EditShape::Voxel(IVec3::new(30, 62, 30)), WOOD),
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
            commands.push(remove(EditShape::Block(EditShape::block_of(IVec3::new(
                x,
                h - 1,
                z,
            )))));
            commands.push(place(
                EditShape::Block(EditShape::block_of(IVec3::new(x, h + 4, z))),
                WOOD,
            ));
        }
        let counts = check_affected(&EditedWorld::new(terrain), &commands);
        assert!(counts[1] > 0, "{counts:?}");
    }
}
