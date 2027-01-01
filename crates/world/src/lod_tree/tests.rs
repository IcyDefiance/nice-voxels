use super::*;
use glam::dvec3;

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

/// The coarser chunks that contain `node`.
fn ancestors(tree: &LodTree, node: Node) -> impl Iterator<Item = Node> {
    (node.level + 1..=tree.top_level).map(move |level| node.ancestor(level))
}

fn check(tree: &LodTree) {
    for &node in &tree.shown {
        // Every ancestor is split, so no two drawn chunks overlap.
        assert!(!tree.shown_split.contains(&node));
        for a in ancestors(tree, node) {
            assert!(tree.shown_split.contains(&a) && !tree.shown.contains(&a));
        }
        for face in Face::ALL {
            let next = node.neighbour(face);
            if let Some(a) = ancestors(tree, next).find(|a| tree.shown.contains(a)) {
                assert!(a.level <= node.level + 1, "{node:?} touches {a:?}");
            }
        }
    }
}

/// Whether something is drawn everywhere in `node` that may have faces.
fn is_covered(tree: &LodTree, node: Node) -> bool {
    tree.shown.contains(&node)
        || ancestors(tree, node).any(|a| tree.shown.contains(&a))
        || tree.shown_split.contains(&node)
            && node
                .children()
                .into_iter()
                .all(|c| !tree.may_have_faces(c) || is_covered(tree, c))
}

fn settle(tree: &mut LodTree) {
    for _ in 0..100 {
        for node in tree.missing() {
            tree.set_ready(node);
        }
        tree.advance();
        if tree.is_settled() {
            for node in &tree.shown_split {
                assert!(is_covered(tree, *node), "hole in {node:?}");
            }
            return;
        }
    }
    let bad: Vec<_> = tree
        .wanted
        .iter()
        .filter(|n| !tree.shown.contains(n) && !tree.shown_split.contains(n))
        .collect();
    let bad_split: Vec<_> = tree
        .shown_split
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
        let mut tree = LodTree::new(settings(2000.0), -60..60);
        let mut camera = dvec3(0.0, 200.0, 0.0);
        let mut speed = DVec3::ZERO;
        // What a renderer would be holding.
        let (mut loaded, mut drawn) = (FxHashSet::default(), FxHashSet::default());
        for step in 0..400 {
            if step % 40 == 0 {
                let axis = |r: &mut Random| (r.unit() - 0.5) * 300.0;
                speed = dvec3(
                    axis(&mut random),
                    axis(&mut random) / 8.0,
                    axis(&mut random),
                );
            }
            camera += speed;
            // Now and then, someone builds in the air near the camera.
            if step % 5 == 0 {
                let [x, y, z] = [9, 8, 9].map(|n| random.next(n) as i32);
                let near = (camera / CHUNK_SIZE as f64).as_ivec3();
                tree.add_content(ChunkPos::new(near.x + x - 4, y + 1, near.z + z - 4));
            }
            tree.set_camera(camera);
            let shown_before = tree.shown.clone();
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
            for node in shown_before {
                let in_view = tree.wanted.contains(&node.ancestor(tree.top_level));
                assert!(!in_view || is_covered(&tree, node), "lost {node:?}");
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
    tree.set_camera(dvec3(0.0, 200.0, 0.0));
    settle(&mut tree);
    // Chunk y = 3 starts at 186 voxels, well above the surface.
    let high = Node {
        level: 0,
        pos: ChunkPos::new(0, 3, 0),
    };
    assert!(!tree.shown.contains(&high));
    assert!(tree.add_content(high.pos));
    assert!(!tree.add_content(high.pos), "nothing new the second time");
    tree.set_camera(dvec3(0.0, 200.0, 0.0));
    settle(&mut tree);
    check(&tree);
    assert!(tree.shown.contains(&high));
    // So is the neighbour above, which shows faces into it.
    assert!(tree.shown.contains(&high.neighbour(Face::PosY)));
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
    assert_eq!(top(512.0, f64::INFINITY), MAX_LEVEL);
}

#[test]
fn chunks_just_below_the_surface_may_have_faces() {
    // The top of this chunk is at 0. A coarser neighbour has voxels of 2, so if one of those
    // holds ground at 1, it can leave the side of this chunk open.
    let chunk = Node {
        level: 0,
        pos: ChunkPos::new(0, -1, 0),
    };
    let may_have_faces = |start| LodTree::new(settings(2000.0), start..60).may_have_faces(chunk);
    assert!(may_have_faces(1));
    assert!(!may_have_faces(2));
}

#[test]
fn chunks_that_load_late_fit_their_neighbours() {
    let mut tree = LodTree::new(settings(2000.0), -60..60);
    tree.set_camera(DVec3::ZERO);
    // Everything is drawn in full detail around one missing chunk of the coarsest level.
    let late = Node {
        level: tree.top_level,
        pos: ChunkPos::ZERO,
    };
    for node in tree.missing() {
        if node.ancestor(tree.top_level) != late {
            tree.set_ready(node);
        }
    }
    tree.advance();
    assert!(tree.shown.iter().any(|node| node.level == 0));

    tree.set_ready(late);
    tree.advance();
    check(&tree);
    settle(&mut tree);
    check(&tree);
}

#[test]
fn building_just_above_the_ground_is_drawn() {
    let mut tree = LodTree::new(settings(2000.0), -60..60);
    tree.set_camera(DVec3::ZERO);
    settle(&mut tree);
    // The chunk around it is split already, but this part of it was left out.
    let above = Node {
        level: 0,
        pos: ChunkPos::new(0, 1, 0),
    };
    assert!(tree.shown_split.contains(&above.parent()));
    assert!(!tree.shown.contains(&above));

    tree.add_content(above.pos);
    tree.set_camera(DVec3::ZERO);
    settle(&mut tree);
    check(&tree);
    assert!(tree.shown.contains(&above));
}
