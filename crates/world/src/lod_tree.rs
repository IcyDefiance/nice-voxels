//! Chooses which chunks to draw at which LOD level as the camera moves; see [`LodTree`].

use crate::chunk::CHUNK_SIZE;
use crate::edited::MAX_LEVEL;
use crate::positions::{ChunkPos, Face, VoxelPos};
use glam::DVec3;
use rustc_hash::FxHashSet;
use std::cmp::Reverse;
use std::mem;
use std::ops::Range;

/// A chunk at some LOD level.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Node {
    /// The LOD level; 0 is full detail.
    pub level: u32,
    /// The position, in chunks of that level.
    pub pos: ChunkPos,
}

impl Node {
    /// The width in full-detail voxels.
    pub fn size(self) -> i32 {
        (CHUNK_SIZE as i32) << self.level
    }

    /// The lowest corner, in full-detail voxels.
    pub fn origin(self) -> VoxelPos {
        self.pos.origin() << self.level
    }

    /// The chunk one level coarser that contains this one.
    pub fn parent(self) -> Node {
        Node {
            level: self.level + 1,
            pos: self.pos.parent(),
        }
    }

    /// The chunk of a coarser `level` that contains this one, or the chunk itself at its own level.
    pub fn ancestor(self, level: u32) -> Node {
        let pos = ChunkPos(self.pos.0 >> (level - self.level));
        Node { level, pos }
    }

    /// The chunk of the same level that touches this one's `face` side.
    pub fn neighbour(self, face: Face) -> Node {
        Node {
            pos: self.pos + face.direction(),
            ..self
        }
    }

    /// The eight chunks one level finer that cover this one.
    ///
    /// # Panics
    ///
    /// In debug builds, if this is a chunk at level 0, as nothing is finer.
    pub fn children(self) -> [Node; 8] {
        let level = self.level - 1;
        self.pos.children().map(|pos| Node { level, pos })
    }

    /// The distance from a point to the nearest part of the chunk, in full-detail voxels.
    pub fn distance(self, point: DVec3) -> f64 {
        let min = self.origin().as_dvec3();
        point.distance(point.clamp(min, min + f64::from(self.size())))
    }
}

/// How far to draw, and how much of it in full detail. Distances are in voxels.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodSettings {
    /// The radius drawn at full detail. Each coarser level reaches twice as far as the last.
    pub detail_radius: f64,
    /// The radius drawn at all.
    pub view_radius: f64,
}

impl LodSettings {
    /// The smallest detail radius that's used, 64 m, however small
    /// [`detail_radius`](Self::detail_radius) is. Any less and touching chunks could differ by two
    /// levels.
    ///
    /// For that, a chunk of level 1 that's still split would have to touch one of level 2 that
    /// isn't split. The first is at most `MERGE_MARGIN * radius` away and 62√3 × 2 voxels across,
    /// and the second at least `2 * radius` away. So it can't happen if `radius` is more than 253.
    pub const MIN_DETAIL_RADIUS: f64 = 256.0;

    /// The coarsest level needed to reach the view radius, at most `MAX_LEVEL`: 12.
    pub fn top_level(&self) -> u32 {
        let reaches = |level: &u32| self.level_radius(*level) >= self.view_radius;
        (0..MAX_LEVEL).find(reaches).unwrap_or(MAX_LEVEL)
    }

    /// How far a level reaches.
    fn level_radius(&self, level: u32) -> f64 {
        self.detail_radius.max(Self::MIN_DETAIL_RADIUS) * f64::from(1 << level)
    }
}

/// How much further away chunks merge than they split, so that moving back and forth across a
/// boundary doesn't keep reloading them.
const MERGE_MARGIN: f64 = 1.15;

/// A step in what is drawn. Apply steps in order, all in the same frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Change {
    /// Start drawing a loaded chunk.
    Show(Node),
    /// Unload a chunk, whether it was drawn or not.
    Remove(Node),
}

/// Chooses which chunks to load and draw, at which LOD level, as the camera moves.
///
/// Chunks nest: a level k+1 chunk covers exactly eight level k chunks. So the drawn chunks are the
/// leaves of octrees whose roots are chunks of the coarsest level. Chunks near the camera are
/// split into finer ones, and merged back as it moves away.
///
/// There are two trees: the wanted one, which the camera position calls for, and the drawn one.
/// Loading takes time, so the drawn tree follows one split or merge at a time, each only once every
/// replacement is loaded. That gives three guarantees:
///
/// - Drawn chunks never overlap.
/// - Once part of the view is drawn it stays covered until it leaves the view.
/// - Chunks that touch differ by at most one level, which [`border_masks`](crate::border_masks)
///   needs to leave no gaps.
pub struct LodTree {
    settings: LodSettings,
    top_level: u32,
    /// The heights the ground can be at, in full-detail voxels.
    surface: Range<i32>,
    /// The camera position, in full-detail voxels.
    camera: DVec3,
    /// Every chunk in the wanted tree, split or not.
    wanted: FxHashSet<Node>,
    /// The chunks in the wanted tree that are split.
    wanted_split: FxHashSet<Node>,
    /// The chunks in the drawn tree that aren't split, so the visible ones.
    shown: FxHashSet<Node>,
    /// The chunks in the drawn tree that are split.
    shown_split: FxHashSet<Node>,
    /// Loaded but not drawn yet.
    ready: FxHashSet<Node>,
    /// Chunks that may hold faces outside the surface range, such as edited ones.
    content: FxHashSet<Node>,
    /// Whether anything changed since the last [`advance`](Self::advance).
    outdated: bool,
}

impl LodTree {
    /// An empty tree. `surface` is [`ChunkSource::surface_range`](crate::ChunkSource::surface_range).
    pub fn new(settings: LodSettings, surface: Range<i32>) -> Self {
        Self {
            settings,
            top_level: settings.top_level(),
            surface,
            camera: DVec3::ZERO,
            wanted: FxHashSet::default(),
            wanted_split: FxHashSet::default(),
            shown: FxHashSet::default(),
            shown_split: FxHashSet::default(),
            ready: FxHashSet::default(),
            content: FxHashSet::default(),
            outdated: false,
        }
    }

    /// The coarsest level in use.
    pub fn top_level(&self) -> u32 {
        self.top_level
    }

    /// The drawn chunks.
    pub fn shown(&self) -> &FxHashSet<Node> {
        &self.shown
    }

    /// Whether everything the camera position calls for is drawn.
    pub fn is_settled(&self) -> bool {
        self.wanted
            .iter()
            .all(|n| self.shown.contains(n) || self.shown_split.contains(n))
            && self
                .shown_split
                .iter()
                .all(|n| self.wanted_split.contains(n))
    }

    /// Whether a chunk may have faces to draw: it's at the height of the ground, or was edited.
    fn may_have_faces(&self, node: Node) -> bool {
        let bottom = node.origin().y;
        // Above the surface is all air. Below it, leave room for the coarser voxels of a neighbour.
        let margin = 2 << node.level;

        (bottom < self.surface.end && bottom + node.size() + margin > self.surface.start)
            || self.content.contains(&node)
    }

    /// Records that the full-detail chunk at `pos` may hold faces whatever its height, because it
    /// was edited. Its face neighbours, which may now show faces into it, and all their coarser
    /// chunks count too. Returns whether anything is new; if so, call [`set_camera`](Self::set_camera)
    /// again.
    pub fn add_content(&mut self, pos: ChunkPos) -> bool {
        let chunk = Node { level: 0, pos };
        let around = Face::ALL.map(|face| chunk.neighbour(face));
        let mut added = false;

        for mut node in around.into_iter().chain([chunk]) {
            // Once a chunk is known, so are its coarser ones.
            while self.content.insert(node) {
                added = true;
                if node.level == self.top_level {
                    break;
                }
                node = node.parent();
            }
        }

        added
    }

    /// Works out the wanted tree for a camera position, in full-detail voxels.
    pub fn set_camera(&mut self, camera: DVec3) {
        self.camera = camera;
        self.outdated = true;

        let old = mem::take(&mut self.wanted);
        let old_split = mem::take(&mut self.wanted_split);
        let is_near = |node: Node, radius: f64, was_near: bool| {
            let margin = if was_near { MERGE_MARGIN } else { 1.0 };
            node.distance(camera) < radius * margin
        };

        let mut stack: Vec<Node> = self
            .roots()
            .filter(|&root| self.may_have_faces(root))
            .filter(|root| is_near(*root, self.settings.view_radius, old.contains(root)))
            .collect();

        while let Some(node) = stack.pop() {
            self.wanted.insert(node);
            if node.level == 0 {
                continue;
            }

            let radius = self.settings.level_radius(node.level - 1);
            if is_near(node, radius, old_split.contains(&node)) {
                self.wanted_split.insert(node);
                let children = node.children().into_iter();
                stack.extend(children.filter(|&child| self.may_have_faces(child)));
            }
        }
    }

    /// The chunks of the coarsest level that may be in view.
    fn roots(&self) -> impl Iterator<Item = Node> {
        let level = self.top_level;
        let size = f64::from((CHUNK_SIZE as i32) << level);
        let reach = self.settings.view_radius * MERGE_MARGIN;
        let min = ((self.camera - reach) / size).floor().as_ivec3();
        let max = ((self.camera + reach) / size).floor().as_ivec3();

        (min.x..=max.x).flat_map(move |x| {
            (min.y..=max.y).flat_map(move |y| {
                (min.z..=max.z).map(move |z| Node {
                    level,
                    pos: ChunkPos::new(x, y, z),
                })
            })
        })
    }

    /// Whether loading a chunk would help reach the wanted tree. Drawn chunks don't count.
    pub fn is_useful(&self, node: Node) -> bool {
        if self.shown_split.contains(&node) {
            // Needed to merge its children.
            !self.wanted_split.contains(&node)
        } else {
            self.wanted.contains(&node) && !self.shown.contains(&node)
        }
    }

    /// The chunks to load, most urgent first: coarse ones, so the whole view fills in quickly,
    /// then the nearest.
    pub fn missing(&self) -> Vec<Node> {
        // A chunk being merged can be in both trees.
        let merging = self.shown_split.difference(&self.wanted);
        let mut missing: Vec<(Node, f64)> = self
            .wanted
            .iter()
            .chain(merging)
            .filter(|&&node| self.is_useful(node) && !self.ready.contains(&node))
            .map(|&node| (node, node.distance(self.camera)))
            .collect();

        missing.sort_unstable_by(|(a, a_distance), (b, b_distance)| {
            // The position makes the order the same every time.
            (b.level.cmp(&a.level))
                .then(a_distance.total_cmp(b_distance))
                .then_with(|| a.pos.to_array().cmp(&b.pos.to_array()))
        });

        missing.into_iter().map(|(node, _)| node).collect()
    }

    /// Records that one of the [`missing`](Self::missing) chunks has loaded and can be drawn at once,
    /// even if it has no faces.
    pub fn set_ready(&mut self, node: Node) {
        self.ready.insert(node);
        self.outdated = true;
    }

    /// Moves the drawn tree as close to the wanted one as the loaded chunks allow.
    pub fn advance(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();
        if !mem::take(&mut self.outdated) {
            return changes;
        }

        // Drop what has left the view.
        let in_view = |node: &Node| self.wanted.contains(&node.ancestor(self.top_level));
        let gone = self.shown.extract_if(|node| !in_view(node));
        changes.extend(gone.map(Change::Remove));
        self.shown_split.retain(in_view);

        // Each step can make room for the next, so repeat until nothing changes.
        loop {
            let before = changes.len();

            // Loaded chunks where nothing is drawn yet.
            let is_new = |node: &&Node| {
                let is_next =
                    node.level == self.top_level || self.shown_split.contains(&node.parent());
                is_next && self.wanted.contains(node) && !self.shown_split.contains(node)
            };
            let new: Vec<Node> = self.ready.iter().filter(is_new).copied().collect();
            for node in new {
                self.try_show(node, &mut changes);
            }

            // Coarse to fine, so that one split can make room for the next.
            let mut splits: Vec<Node> = self
                .shown
                .intersection(&self.wanted_split)
                .copied()
                .collect();
            splits.sort_unstable_by_key(|node| Reverse(node.level));
            for node in splits {
                self.try_split(node, &mut changes);
            }

            // Fine to coarse, for the same reason.
            let mut merges: Vec<Node> = self
                .shown_split
                .difference(&self.wanted_split)
                .copied()
                .collect();
            merges.sort_unstable_by_key(|node| node.level);
            for node in merges {
                self.try_merge(node, &mut changes);
            }

            if changes.len() == before {
                break;
            }
        }

        let useless: Vec<Node> = self
            .ready
            .iter()
            .filter(|&&node| !self.is_useful(node))
            .copied()
            .collect();
        for node in useless {
            self.ready.remove(&node);
            changes.push(Change::Remove(node));
        }

        changes
    }

    /// Draws a loaded chunk where nothing is drawn yet. If the chunks next to it are too fine for
    /// that, it counts as split right away, and its children are drawn as they load.
    fn try_show(&mut self, node: Node, changes: &mut Vec<Change>) {
        if !self.touches_much_finer(node) {
            self.show(node, changes);
        } else if self.wanted_split.contains(&node) && !self.touches_coarser(node) {
            self.ready.remove(&node);
            self.shown_split.insert(node);
            changes.push(Change::Remove(node));
        }
    }

    fn show(&mut self, node: Node, changes: &mut Vec<Change>) {
        self.ready.remove(&node);
        self.shown.insert(node);
        changes.push(Change::Show(node));
    }

    /// Replaces a drawn chunk by its children, if they're all loaded and fit the chunks around it.
    fn try_split(&mut self, node: Node, changes: &mut Vec<Change>) {
        let mut children = node.children().to_vec();
        children.retain(|&child| self.may_have_faces(child));

        let is_loaded = children.iter().all(|child| self.ready.contains(child));
        if !is_loaded || self.touches_coarser(node) {
            return;
        }

        self.shown.remove(&node);
        self.shown_split.insert(node);
        changes.push(Change::Remove(node));
        for child in children {
            self.show(child, changes);
        }
    }

    /// Replaces the drawn children of a chunk by the chunk itself, if it's loaded and fits the
    /// chunks around it.
    fn try_merge(&mut self, node: Node, changes: &mut Vec<Change>) {
        let children = node.children();

        let is_child_split = children
            .iter()
            .any(|child| self.shown_split.contains(child));
        if !self.ready.contains(&node) || is_child_split || self.touches_much_finer(node) {
            return;
        }

        for child in children {
            if self.shown.remove(&child) {
                changes.push(Change::Remove(child));
            }
        }
        self.shown_split.remove(&node);
        self.show(node, changes);
    }

    /// Whether a chunk drawn next to `node` is coarser than it.
    fn touches_coarser(&self, node: Node) -> bool {
        Face::ALL.into_iter().any(|face| {
            let next = node.neighbour(face);
            (node.level + 1..=self.top_level)
                .any(|level| self.shown.contains(&next.ancestor(level)))
        })
    }

    /// Whether a chunk drawn next to `node` is two or more levels finer.
    fn touches_much_finer(&self, node: Node) -> bool {
        // Full detail is only one level finer.
        if node.level < 2 {
            return false;
        }

        Face::ALL.into_iter().any(|face| {
            let next = node.neighbour(face);
            let touches = |child: &Node| child.neighbour(face.opposite()).parent() == node;
            let mut touching = next.children().into_iter().filter(touches);
            touching.any(|child| self.shown_split.contains(&child))
        })
    }
}

#[cfg(test)]
mod tests;
