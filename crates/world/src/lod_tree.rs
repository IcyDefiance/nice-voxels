//! Chooses which chunks to draw at which LOD level as the camera moves.
//!
//! Chunks nest: a level k+1 chunk covers exactly eight level k chunks. So the drawn chunks are the
//! leaves of octrees whose roots are chunks of the coarsest level. Chunks near the camera are
//! split into finer ones, and merged back as it moves away.
//!
//! [`LodTree`] holds two trees: what the camera position calls for, and what is drawn. Loading
//! takes time, so the drawn tree follows one split or merge at a time, each only once every
//! replacement is loaded. That gives three guarantees:
//!
//! - Drawn chunks never overlap.
//! - Once part of the view is drawn it stays covered until it leaves the view.
//! - Chunks that touch differ by at most one level, which
//!   [`border_masks`](crate::source::border_masks) needs to leave no gaps.

use std::ops::Range;

use glam::{DVec3, IVec3};
use rustc_hash::FxHashSet;

use crate::chunk::CHUNK_SIZE;
use crate::positions::{ChunkPos, Face, VoxelPos};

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

    /// The eight chunks one level finer that cover this one.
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
    /// The smallest allowed detail radius: 64 m. Any less and touching chunks could differ by two
    /// levels.
    pub const MIN_DETAIL_RADIUS: f64 = 256.0;

    /// The coarsest level needed to reach the view radius.
    pub fn top_level(&self) -> u32 {
        let mut level = 0;
        while self.level_radius(level) < self.view_radius {
            level += 1;
        }
        level
    }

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

/// Chooses the chunks to load and draw. The docs at the top of `lod_tree.rs` explain how.
pub struct LodTree {
    settings: LodSettings,
    top_level: u32,
    surface: Range<i32>,
    camera: DVec3,
    /// Every chunk in the tree the camera position calls for, and those split in it.
    wanted: FxHashSet<Node>,
    wanted_split: FxHashSet<Node>,
    /// The drawn tree: its leaves, and the chunks split into them.
    shown: FxHashSet<Node>,
    split: FxHashSet<Node>,
    /// Loaded but not drawn yet.
    ready: FxHashSet<Node>,
    /// Chunks that may hold faces outside the surface range, such as edited ones.
    content: FxHashSet<Node>,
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
            split: FxHashSet::default(),
            ready: FxHashSet::default(),
            content: FxHashSet::default(),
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
            .all(|n| self.shown.contains(n) || self.split.contains(n))
            && self.split.iter().all(|n| self.wanted_split.contains(n))
    }

    /// Whether a chunk can hold any faces, judging only by its height.
    fn has_surface(&self, node: Node) -> bool {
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
        let mut added = false;
        let around = Face::ALL.map(Face::direction);
        for d in around.into_iter().chain([IVec3::ZERO]) {
            let mut node = Node {
                level: 0,
                pos: pos + d,
            };
            // Once a chunk is known, so are its coarser ones.
            while self.content.insert(node) {
                added = true;
                if node.level >= self.top_level {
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
        let old = std::mem::take(&mut self.wanted);
        let old_split = std::mem::take(&mut self.wanted_split);
        let margin = |was: bool| if was { MERGE_MARGIN } else { 1.0 };

        let root_size = f64::from((CHUNK_SIZE as i32) << self.top_level);
        let reach = self.settings.view_radius * MERGE_MARGIN;
        let lo = ((camera - reach) / root_size).floor().as_ivec3();
        let hi = ((camera + reach) / root_size).floor().as_ivec3();
        let mut stack = Vec::new();
        for x in lo.x..=hi.x {
            for y in lo.y..=hi.y {
                for z in lo.z..=hi.z {
                    let root = Node {
                        level: self.top_level,
                        pos: ChunkPos::new(x, y, z),
                    };
                    let radius = self.settings.view_radius * margin(old.contains(&root));
                    if self.has_surface(root) && root.distance(camera) < radius {
                        stack.push(root);
                    }
                }
            }
        }
        while let Some(node) = stack.pop() {
            self.wanted.insert(node);
            if node.level == 0 {
                continue;
            }
            let radius =
                self.settings.level_radius(node.level - 1) * margin(old_split.contains(&node));
            if node.distance(camera) < radius {
                self.wanted_split.insert(node);
                stack.extend(node.children().into_iter().filter(|&c| self.has_surface(c)));
            }
        }
    }

    /// Whether loading a chunk would help reach the wanted tree. Drawn chunks don't count.
    pub fn is_useful(&self, node: Node) -> bool {
        if self.split.contains(&node) {
            // Needed to merge its children.
            !self.wanted_split.contains(&node)
        } else {
            self.wanted.contains(&node) && !self.shown.contains(&node)
        }
    }

    /// The chunks to load, most urgent first: coarse ones, so the whole view fills in quickly,
    /// then the nearest.
    pub fn missing(&self) -> Vec<Node> {
        let mut missing: Vec<(Node, f64)> = self
            .wanted
            .iter()
            .chain(&self.split)
            .filter(|&&n| self.is_useful(n) && !self.ready.contains(&n))
            .map(|&n| (n, n.distance(self.camera)))
            .collect();
        missing.sort_unstable_by(|(a, da), (b, db)| {
            // The position makes the order the same every time.
            (b.level.cmp(&a.level))
                .then(da.total_cmp(db))
                .then_with(|| a.pos.to_array().cmp(&b.pos.to_array()))
        });
        // A chunk being merged can be in both trees.
        missing.dedup_by_key(|(n, _)| *n);
        missing.into_iter().map(|(n, _)| n).collect()
    }

    /// Records that a chunk has loaded and can be drawn at once, even if it has no faces.
    pub fn set_ready(&mut self, node: Node) {
        self.ready.insert(node);
    }

    /// Moves the drawn tree as close to the wanted one as the loaded chunks allow.
    pub fn advance(&mut self) -> Vec<Change> {
        let mut changes = Vec::new();

        // Drop what has left the view.
        let gone = |n: &Node, wanted: &FxHashSet<Node>, top: u32| {
            let mut root = *n;
            while root.level < top {
                root = root.parent();
            }
            !wanted.contains(&root)
        };
        self.shown.retain(|n| {
            let gone = gone(n, &self.wanted, self.top_level);
            if gone {
                changes.push(Change::Remove(*n));
            }
            !gone
        });
        self.split
            .retain(|n| !gone(n, &self.wanted, self.top_level));

        loop {
            let before = changes.len();
            let new_roots: Vec<Node> = self
                .ready
                .iter()
                .filter(|n| n.level == self.top_level && self.wanted.contains(n))
                .filter(|n| !self.split.contains(n))
                .copied()
                .collect();
            for root in new_roots {
                self.show(root, &mut changes);
            }

            // Chunks that gained content after their parent was split, such as edited ones.
            let late_children: Vec<Node> = self
                .ready
                .iter()
                .filter(|n| n.level < self.top_level && self.wanted.contains(n))
                .filter(|n| self.split.contains(&n.parent()) && !self.split.contains(n))
                .copied()
                .collect();
            for node in late_children {
                self.show(node, &mut changes);
            }

            // Coarse to fine, so that one split can make room for the next.
            let mut splits: Vec<Node> = self
                .shown
                .iter()
                .filter(|n| self.wanted_split.contains(n))
                .copied()
                .collect();
            splits.sort_unstable_by_key(|n| std::cmp::Reverse(n.level));
            for node in splits {
                self.try_split(node, &mut changes);
            }

            // Fine to coarse, for the same reason.
            let mut merges: Vec<Node> = self
                .split
                .iter()
                .filter(|n| !self.wanted_split.contains(n))
                .copied()
                .collect();
            merges.sort_unstable_by_key(|n| n.level);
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
            .filter(|&&n| !self.is_useful(n))
            .copied()
            .collect();
        for node in useless {
            self.ready.remove(&node);
            changes.push(Change::Remove(node));
        }
        changes
    }

    fn show(&mut self, node: Node, changes: &mut Vec<Change>) {
        self.ready.remove(&node);
        self.shown.insert(node);
        changes.push(Change::Show(node));
    }

    fn try_split(&mut self, node: Node, changes: &mut Vec<Change>) {
        let children = node.children().into_iter().filter(|&c| self.has_surface(c));
        let children: Vec<Node> = children.collect();
        if !children.iter().all(|c| self.ready.contains(c)) || self.touches_coarser(node) {
            return;
        }
        self.shown.remove(&node);
        self.split.insert(node);
        changes.push(Change::Remove(node));
        for child in children {
            self.show(child, changes);
        }
    }

    fn try_merge(&mut self, node: Node, changes: &mut Vec<Change>) {
        let children = node.children();
        if !self.ready.contains(&node)
            || children.iter().any(|c| self.split.contains(c))
            || self.touches_much_finer(node)
        {
            return;
        }
        for child in children {
            if self.shown.remove(&child) {
                changes.push(Change::Remove(child));
            }
        }
        self.split.remove(&node);
        self.show(node, changes);
    }

    /// Whether a chunk drawn next to `node` is coarser than it.
    fn touches_coarser(&self, node: Node) -> bool {
        Face::ALL.into_iter().any(|face| {
            let mut next = Node {
                pos: node.pos + face.direction(),
                ..node
            };
            while next.level < self.top_level {
                next = next.parent();
                if self.shown.contains(&next) {
                    return true;
                }
            }
            false
        })
    }

    /// Whether a chunk drawn next to `node` is two or more levels finer.
    fn touches_much_finer(&self, node: Node) -> bool {
        Face::ALL.into_iter().any(|face| {
            let next = Node {
                pos: node.pos + face.direction(),
                ..node
            };
            // Only the children on the side facing `node`.
            let facing = |c: &Node| (c.pos - face.direction()).parent() == node.pos;
            next.children()
                .iter()
                .any(|c| facing(c) && self.split.contains(c))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A small, repeatable random number generator.
    struct Random(u64);

    impl Random {
        fn next(&mut self, n: usize) -> usize {
            self.0 = self.0.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
            ((self.0 >> 33) % n as u64) as usize
        }

        fn unit(&mut self) -> f64 {
            self.next(1 << 20) as f64 / f64::from(1 << 20)
        }
    }

    fn settings(view: f64) -> LodSettings {
        LodSettings {
            detail_radius: LodSettings::MIN_DETAIL_RADIUS,
            view_radius: view,
        }
    }

    fn ancestors(tree: &LodTree, node: Node) -> impl Iterator<Item = Node> {
        let top = tree.top_level;
        std::iter::successors(Some(node), move |n| (n.level < top).then(|| n.parent())).skip(1)
    }

    fn check(tree: &LodTree) {
        for &node in &tree.shown {
            // Every ancestor is split, so no two drawn chunks overlap.
            assert!(!tree.split.contains(&node));
            for a in ancestors(tree, node) {
                assert!(tree.split.contains(&a) && !tree.shown.contains(&a));
            }
            for face in Face::ALL {
                let next = Node {
                    pos: node.pos + face.direction(),
                    ..node
                };
                if let Some(a) = ancestors(tree, next).find(|a| tree.shown.contains(a)) {
                    assert!(a.level <= node.level + 1, "{node:?} touches {a:?}");
                }
            }
        }
        // Split chunks are fully covered by their children.
        for node in &tree.split {
            for child in node.children() {
                assert!(
                    tree.shown.contains(&child)
                        || tree.split.contains(&child)
                        || !tree.has_surface(child),
                    "hole at {child:?}"
                );
            }
        }
    }

    fn covered(tree: &LodTree) -> FxHashSet<Node> {
        let both = tree.shown.iter().chain(&tree.split);
        both.filter(|n| n.level == tree.top_level)
            .copied()
            .collect()
    }

    fn settle(tree: &mut LodTree) {
        for _ in 0..100 {
            for node in tree.missing() {
                tree.set_ready(node);
            }
            tree.advance();
            if tree.is_settled() {
                return;
            }
        }
        let bad: Vec<_> = tree
            .wanted
            .iter()
            .filter(|n| !tree.shown.contains(n) && !tree.split.contains(n))
            .collect();
        let bad_split: Vec<_> = tree
            .split
            .iter()
            .filter(|n| !tree.wanted_split.contains(n))
            .collect();
        panic!(
            "never settled: {bad:?} {bad_split:?} missing {:?}",
            tree.missing()
        );
    }

    #[test]
    fn stays_covered_and_balanced_while_flying() {
        for seed in 0..12 {
            let mut random = Random(seed);
            let mut tree = LodTree::new(settings(2000.0), -300..300);
            let mut camera = DVec3::new(0.0, 200.0, 0.0);
            let mut speed = DVec3::ZERO;
            // What a renderer would be holding.
            let (mut loaded, mut drawn) = (FxHashSet::default(), FxHashSet::default());
            for step in 0..400 {
                if step % 40 == 0 {
                    let axis = |r: &mut Random| (r.unit() - 0.5) * 300.0;
                    speed = DVec3::new(
                        axis(&mut random),
                        axis(&mut random) / 8.0,
                        axis(&mut random),
                    );
                }
                camera += speed;
                tree.set_camera(camera);
                let covered_before = covered(&tree);
                let mut missing = tree.missing();
                for _ in 0..random.next(60) {
                    if missing.is_empty() {
                        break;
                    }
                    let node = missing.swap_remove(random.next(missing.len()));
                    tree.set_ready(node);
                    assert!(loaded.insert(node), "{node:?} loaded twice");
                }
                for change in tree.advance() {
                    match change {
                        Change::Show(n) => assert!(loaded.contains(&n) && drawn.insert(n)),
                        Change::Remove(n) => {
                            assert!(loaded.remove(&n));
                            drawn.remove(&n);
                        }
                    }
                }
                assert_eq!(drawn, tree.shown);
                check(&tree);
                for root in covered_before {
                    let still = tree.shown.contains(&root) || tree.split.contains(&root);
                    assert!(still || !tree.wanted.contains(&root), "lost {root:?}");
                }
            }
            settle(&mut tree);
            check(&tree);
        }
    }

    #[test]
    fn detail_falls_off_with_distance() {
        let mut tree = LodTree::new(settings(4000.0), -60..60);
        tree.set_camera(DVec3::ZERO);
        assert_eq!(tree.missing()[0].level, tree.top_level());
        settle(&mut tree);
        assert!(tree.missing().is_empty());
        for node in &tree.shown {
            let distance = node.distance(DVec3::ZERO);
            if node.level > 0 {
                assert!(distance >= tree.settings.level_radius(node.level - 1));
            }
            assert!(node.parent().distance(DVec3::ZERO) < tree.settings.level_radius(node.level));
        }
    }

    #[test]
    fn small_moves_across_a_boundary_reload_nothing() {
        let mut tree = LodTree::new(settings(2000.0), -60..60);
        tree.set_camera(DVec3::ZERO);
        settle(&mut tree);
        tree.set_camera(DVec3::X * 20.0);
        settle(&mut tree);
        for x in [0.0, 20.0, 5.0, 20.0] {
            tree.set_camera(DVec3::X * x);
            assert!(tree.missing().is_empty());
        }
    }

    #[test]
    fn edited_chunks_outside_the_surface_are_drawn() {
        let mut tree = LodTree::new(settings(2000.0), -60..60);
        tree.set_camera(DVec3::new(0.0, 200.0, 0.0));
        settle(&mut tree);
        // Chunk y = 3 starts at 186 voxels, well above the surface.
        let high = Node {
            level: 0,
            pos: ChunkPos::new(0, 3, 0),
        };
        assert!(!tree.shown.contains(&high));
        assert!(tree.add_content(high.pos));
        assert!(!tree.add_content(high.pos), "nothing new the second time");
        tree.set_camera(DVec3::new(0.0, 200.0, 0.0));
        settle(&mut tree);
        check(&tree);
        assert!(tree.shown.contains(&high));
        // So is the neighbour above, which shows faces into it.
        assert!(tree.shown.contains(&Node {
            pos: high.pos + IVec3::Y,
            ..high
        }));
    }

    #[test]
    fn top_level_reaches_the_view_radius() {
        let top = |detail, view| {
            LodSettings {
                detail_radius: detail,
                view_radius: view,
            }
            .top_level()
        };
        assert_eq!(top(512.0, 512.0), 0);
        assert_eq!(top(512.0, 2048.0), 2);
        assert_eq!(top(512.0, 65536.0), 7);
    }
}
