use glam::{DVec3, IVec3, Vec2, Vec3};

use super::{feel::*, *};
use crate::{
    AIR, ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, VOXEL_SIZE, VoxelPos,
    WORLD_LIMIT, bumps::Bumps, material::testing::WOOD,
};

/// A world described by a function, solid below height 0.
struct Shape<F>(F);

impl<F: Fn(VoxelPos) -> bool> Solids for Shape<F> {
    fn blocked(&self, min: VoxelPos, max: VoxelPos) -> bool {
        let mut any = false;
        crate::positions::voxels_in(min, max).for_each(|p| any |= p.y < 0 || self.0(p));
        any
    }

    fn solid_below(&self) -> i32 {
        0
    }
}

fn flat() -> Shape<impl Fn(VoxelPos) -> bool> {
    Shape(|_| false)
}

fn towards(x: f32, z: f32) -> WalkInput {
    WalkInput {
        direction: Vec2::new(x, z),
        ..WalkInput::default()
    }
}

const STILL: WalkInput = WalkInput {
    direction: Vec2::ZERO,
    sprint: false,
    jump: false,
    crouch: false,
};

/// Walks for some seconds, checking that the player never ends a tick inside anything.
fn walk(
    mut state: PlayerState,
    input: WalkInput,
    seconds: f64,
    solids: &impl Solids,
) -> PlayerState {
    for _ in 0..(seconds * TICK_RATE).round() as u32 {
        state = step(state, &PlayerInput::Walk(input), solids);
        assert!(state.body().is_free(solids), "inside something: {state:?}");
    }
    state
}

/// Standing on the ground at `(x, z)`.
fn standing(x: f64, z: f64, solids: &impl Solids) -> PlayerState {
    let state = walk(PlayerState::at(DVec3::new(x, 0.0, z)), STILL, 0.1, solids);
    assert!(state.grounded);
    state
}

#[track_caller]
fn assert_near(a: f64, b: f64) {
    assert!((a - b).abs() < 1e-6, "{a} is not {b}");
}

#[test]
fn speeds() {
    let world = flat();
    let start = standing(0.0, 0.0, &world);
    for (input, speed) in [
        (towards(1.0, 0.0), WALK_SPEED),
        // Not faster on the diagonal, or for a client that asks for more.
        (towards(1.0, 1.0), WALK_SPEED),
        (towards(1e9, 0.0), WALK_SPEED),
        (
            WalkInput {
                sprint: true,
                ..towards(0.0, -1.0)
            },
            SPRINT_SPEED,
        ),
        (
            WalkInput {
                sprint: true,
                crouch: true,
                ..towards(0.0, -1.0)
            },
            CROUCH_SPEED,
        ),
    ] {
        let up_to_speed = walk(start, input, 1.0, &world);
        assert_near(up_to_speed.velocity.length(), speed);
        let later = walk(up_to_speed, input, 1.0, &world);
        assert_near(later.feet.distance(up_to_speed.feet), speed);
        assert_near(walk(later, STILL, 0.5, &world).velocity.length(), 0.0);
    }
}

#[test]
fn impossible_input_does_nothing() {
    let world = flat();
    let start = standing(0.0, 0.0, &world);
    for bad in [f32::NAN, f32::INFINITY] {
        assert_eq!(walk(start, towards(bad, 0.0), 0.1, &world).feet, start.feet);
        let flown = step(start, &PlayerInput::Fly(Vec3::splat(bad)), &world);
        assert_eq!(flown.feet, start.feet);
    }
    let fast = step(start, &PlayerInput::Fly(Vec3::X * 1e30), &world);
    assert_near(fast.feet.x, MAX_FLY_SPEED * TICK);
}

#[test]
fn climbs_low_steps_only() {
    for (voxels, climbs) in [(1, true), (2, true), (3, false), (4, false)] {
        let world = Shape(move |p: VoxelPos| p.x >= 8 && p.y < voxels);
        let end = walk(standing(0.0, 0.0, &world), towards(1.0, 0.0), 2.0, &world);
        if climbs {
            assert_near(end.feet.y, f64::from(voxels) * VOXEL_SIZE);
            assert!(end.feet.x > 8.0, "slowed down by a step: {}", end.feet.x);
        } else {
            assert_near(end.feet.y, 0.0);
            assert_near(end.feet.x, 2.0 - WIDTH / 2.0);
        }
    }
}

#[test]
fn stairs_up_and_down_stay_grounded() {
    // Up 0.5 m every 0.5 m, then down again.
    let world = Shape(|p: VoxelPos| p.y < 2 * (20 - (p.x.div_euclid(2) - 20).abs()).max(0));
    let mut state = standing(-1.0, 0.0, &world);
    let mut highest: f64 = 0.0;
    for _ in 0..400 {
        state = walk(state, towards(1.0, 0.0), TICK, &world);
        assert!(state.grounded, "{state:?}");
        highest = highest.max(state.feet.y);
    }
    assert_near(highest, 10.0);
    assert_near(state.feet.y, 0.0);
}

#[test]
fn steep_slopes_are_slower() {
    // Up 0.5 m every 0.5 m, and every 0.25 m.
    let sprint = WalkInput {
        sprint: true,
        ..towards(1.0, 0.0)
    };
    let climb = |run: i32| {
        let world = Shape(move |p: VoxelPos| p.x >= 0 && p.y < 2 * (p.x.div_euclid(run) + 1));
        let start = walk(standing(-3.0, 0.0, &world), sprint, 1.0, &world);
        walk(start, sprint, 2.0, &world).feet - start.feet
    };
    assert!(climb(2).x > SPRINT_SPEED * 2.0 * 0.95, "{}", climb(2));
    let steep = climb(1).y / 2.0;
    assert!(
        (CLIMB_SPEED * 0.7..=CLIMB_SPEED * 1.05).contains(&steep),
        "{steep}"
    );
}

#[test]
fn a_low_ceiling_stops_a_step() {
    // The step fits, but not the head above it.
    let world = Shape(|p: VoxelPos| p.x >= 8 && (p.y < 2 || p.y >= 9));
    let end = walk(standing(0.0, 0.0, &world), towards(1.0, 0.0), 2.0, &world);
    assert_near(end.feet.x, 2.0 - WIDTH / 2.0);
    assert_near(end.feet.y, 0.0);
}

#[test]
fn jumping() {
    let world = flat();
    let mut state = standing(0.0, 0.0, &world);
    let mut highest: f64 = 0.0;
    state = walk(
        state,
        WalkInput {
            jump: true,
            ..STILL
        },
        TICK,
        &world,
    );
    while !state.grounded {
        highest = highest.max(state.feet.y);
        state = walk(state, STILL, TICK, &world);
    }
    assert!(
        (JUMP_HEIGHT - 0.01..=JUMP_HEIGHT).contains(&highest),
        "{highest}"
    );
    assert_near(state.feet.y, 0.0);

    // Onto a 1 m block, but not one of 1.5 m.
    for (voxels, height) in [(4, 1.0), (6, 0.0)] {
        let world = Shape(move |p: VoxelPos| p.x >= 8 && p.y < voxels);
        let input = WalkInput {
            jump: true,
            ..towards(1.0, 0.0)
        };
        let end = walk(standing(0.0, 0.0, &world), input, 3.0, &world);
        let end = walk(end, STILL, 1.0, &world);
        assert_near(end.feet.y, height);
    }

    // The head hits the ceiling, and the player comes straight down.
    let world = Shape(|p: VoxelPos| p.y >= 8);
    let jump = walk(
        standing(0.0, 0.0, &world),
        WalkInput {
            jump: true,
            ..STILL
        },
        TICK,
        &world,
    );
    let end = walk(jump, STILL, 0.25, &world);
    assert!(end.grounded);
}

#[test]
fn slides_along_walls_and_stops_in_corners() {
    let wall = Shape(|p: VoxelPos| p.x >= 8);
    let end = walk(standing(0.0, 0.0, &wall), towards(1.0, 1.0), 3.0, &wall);
    assert_near(end.feet.x, 2.0 - WIDTH / 2.0);
    // As fast along the wall as the input points that way.
    assert!(end.feet.z > 9.0, "{}", end.feet.z);

    let corner = Shape(|p: VoxelPos| p.x >= 8 || p.z >= 8);
    let end = walk(standing(0.0, 0.0, &corner), towards(1.0, 0.9), 3.0, &corner);
    assert_near(end.feet.x, 2.0 - WIDTH / 2.0);
    assert_near(end.feet.z, 2.0 - WIDTH / 2.0);
    assert_near(end.velocity.length(), 0.0);

    // Round the outside of one, from every side.
    let pillar = Shape(|p: VoxelPos| p.x.abs() < 4 && p.z.abs() < 4);
    for i in 0..64 {
        let angle = f64::from(i) / 64.0 * std::f64::consts::TAU;
        let from = DVec3::new(angle.cos(), 0.0, angle.sin()) * 3.0;
        let start = standing(from.x, from.z, &pillar);
        let aim = (DVec3::new(0.9, 0.0, -0.8) - from).as_vec3();
        walk(
            start,
            WalkInput {
                sprint: true,
                ..towards(aim.x, aim.z)
            },
            3.0,
            &pillar,
        );
    }
}

#[test]
fn fits_through_a_gap_as_wide_as_the_body() {
    // 0.75 m wide and 2 m high, in a wall.
    let door = Shape(|p: VoxelPos| (8..12).contains(&p.x) && !((0..3).contains(&p.z) && p.y < 8));
    let end = walk(standing(0.0, 0.375, &door), towards(1.0, 0.0), 2.0, &door);
    assert!(end.feet.x > 4.0);
}

#[test]
fn thin_floors_and_walls_hold_at_any_speed() {
    let floor = Shape(|p: VoxelPos| p.y == 400);
    for speed in [TERMINAL_SPEED, 1e4] {
        for offset in 0..20 {
            let mut state = PlayerState::at(DVec3::new(0.0, 160.0 + f64::from(offset) * 0.13, 0.0));
            state.velocity.y = -speed;
            let end = walk(state, STILL, 3.0, &floor);
            assert_near(end.feet.y, 100.25);
        }
    }
    let wall = Shape(|p: VoxelPos| p.x == 40);
    let mut state = PlayerState::at(DVec3::new(0.0, 1.0, 0.0));
    state.velocity.x = 1e4;
    let end = walk(state, STILL, 1.0, &wall);
    assert_near(end.feet.x, 10.0 - WIDTH / 2.0);
}

#[test]
fn falling_has_a_top_speed() {
    let state = PlayerState::at(DVec3::Y * 1000.0);
    assert_near(walk(state, STILL, 5.0, &flat()).velocity.y, -TERMINAL_SPEED);
}

#[test]
fn crouching() {
    // A tunnel 1.5 m high.
    let tunnel = Shape(|p: VoxelPos| (8..40).contains(&p.x) && p.y >= 6);
    let start = standing(0.0, 0.0, &tunnel);
    let stopped = walk(start, towards(1.0, 0.0), 2.0, &tunnel);
    assert_near(stopped.feet.x, 2.0 - WIDTH / 2.0);
    let inside = walk(
        stopped,
        WalkInput {
            crouch: true,
            ..towards(1.0, 0.0)
        },
        2.0,
        &tunnel,
    );
    assert!(inside.feet.x > 4.0);
    // No room to stand up until the end.
    let still_inside = walk(inside, STILL, 0.5, &tunnel);
    assert!(still_inside.crouching);
    let out = walk(still_inside, towards(1.0, 0.0), 5.0, &tunnel);
    assert!(out.feet.x > 10.5 && !out.crouching, "{out:?}");
}

#[test]
fn crouching_players_stay_on_edges() {
    // A platform 2 m high, reaching 1.75 m or 2 m from the middle.
    let platform = Shape(|p: VoxelPos| p.x.abs() < 8 && p.z.abs() < 8 && p.y < 8);
    let start = standing(0.0, 0.0, &Shape(|_| false));
    let start = PlayerState {
        feet: start.feet + DVec3::Y * 2.0,
        ..start
    };
    for i in 0..32 {
        let angle = i as f32 / 32.0 * std::f32::consts::TAU;
        let input = WalkInput {
            crouch: true,
            ..towards(angle.cos(), angle.sin())
        };
        let end = walk(start, input, 10.0, &platform);
        assert!(end.grounded && end.feet.y == 2.0, "{end:?}");
        // Right up to the edge, with the body over it.
        assert!(end.feet.with_y(0.0).abs().max_element() > 2.0, "{end:?}");
        let end = walk(
            start,
            WalkInput {
                crouch: false,
                ..input
            },
            10.0,
            &platform,
        );
        assert_near(end.feet.y, 0.0);
    }
    // One step down isn't an edge.
    let low = Shape(|p: VoxelPos| p.x < 8 && p.y < 2);
    let start = walk(PlayerState::at(DVec3::Y * 0.5), STILL, 0.1, &low);
    let end = walk(
        start,
        WalkInput {
            crouch: true,
            ..towards(1.0, 0.0)
        },
        3.0,
        &low,
    );
    assert_near(end.feet.y, 0.0);
}

/// The same walk at the origin and far away gives the same result.
#[test]
fn far_from_the_origin() {
    let shape = |p: VoxelPos| {
        let q = p.rem_euclid(IVec3::splat(32));
        (q.x == 20 && p.y < 2) || (q.z == 24 && q.x < 28 && p.y < 9)
    };
    let world = Shape(shape);
    // 1,000 km, the furthest that voxels can be placed.
    let far = f64::from((WORLD_LIMIT - 1024) / 32 * 32) * VOXEL_SIZE;
    let route = [
        towards(1.0, 0.3),
        towards(-0.2, 1.0),
        towards(-1.0, -0.4),
        STILL,
    ];
    let run = |offset: DVec3| {
        let mut state = PlayerState::at(offset + DVec3::new(0.5, 0.0, 0.5));
        for (i, &input) in route.iter().cycle().take(20).enumerate() {
            let input = WalkInput {
                sprint: i % 2 == 0,
                jump: i % 3 == 0,
                ..input
            };
            state = walk(state, input, 0.7, &world);
        }
        state.feet - offset
    };
    let near = run(DVec3::ZERO);
    for offset in [DVec3::new(far, 0.0, -far), DVec3::new(-far, 0.0, far)] {
        assert!(run(offset).distance(near) < 1e-6);
    }
}

#[test]
fn the_world_ends() {
    let limit = f64::from(WORLD_LIMIT) * VOXEL_SIZE;
    let state = PlayerState::at(DVec3::splat(limit * 5.0));
    let end = step(state, &PlayerInput::Fly(Vec3::splat(100.0)), &flat());
    assert!(end.feet.max_element() < limit);
}

#[test]
fn flying_passes_through_everything_and_ends_free() {
    let world = Shape(|p: VoxelPos| p.y < 40);
    let mut state = PlayerState::at(DVec3::Y * 12.0);
    for _ in 0..60 {
        state = step(state, &PlayerInput::Fly(Vec3::NEG_Y * 5.0), &world);
    }
    assert_near(state.feet.y, 7.0);
    let end = walk(state, STILL, 1.0, &world);
    assert!(!end.flying);
    assert_near(end.feet.y, 10.0);
}

#[test]
fn voxels_placed_on_a_player_free_them() {
    let terrain = Bumps::new(7, 30.0);
    let ground = terrain.height(0, 0);
    let world = EditedWorld::new(terrain);
    let feet = spawn_point(&world);
    let start = walk(PlayerState::at(feet), STILL, 0.2, &world);
    // One block at a time, then a solid cube 9 m wide around them.
    let centre = EditShape::block_of(IVec3::new(0, ground, 0));
    let place = |cell| {
        world.apply(&EditCommand {
            shape: EditShape::Block(cell),
            op: EditOp::Place(WOOD),
        });
    };
    let mut state = start;
    for y in 0..3 {
        place(centre + IVec3::Y * y);
        state = walk(state, STILL, 0.1, &world);
        assert!(state.feet.distance(start.feet) < 4.0);
    }
    crate::positions::voxels_in(centre - 4, centre + 5).for_each(place);
    let end = walk(state, STILL, 0.5, &world);
    assert!(
        end.grounded && end.feet.y >= f64::from(centre.y + 5),
        "{end:?}"
    );
    // They can walk away.
    let away = walk(end, towards(1.0, 0.0), 1.0, &world);
    assert!(away.feet.x > end.feet.x + 3.0);
}

#[test]
fn a_block_at_head_height_makes_the_player_crouch() {
    let world = Shape(|p: VoxelPos| p.y >= 6 && p.y < 8);
    let end = walk(PlayerState::at(DVec3::ZERO), STILL, 0.1, &world);
    assert_eq!((end.feet, end.crouching), (DVec3::ZERO, true));
}

#[test]
fn deeply_buried_players_come_out_above() {
    let world = EditedWorld::new(Bumps::new(7, 300.0));
    for depth in [3.0, 100.0, 1e6] {
        let feet = spawn_point(&world);
        let state = PlayerState::at(feet - DVec3::Y * depth);
        let end = walk(state, STILL, 2.0, &world);
        assert!(end.feet.distance(feet) < 4.0, "{depth}: {end:?}");
    }
}

/// Random walks over real terrain and edits, across chunk borders, on ground nobody read before.
#[test]
fn random_walks_never_end_inside_anything() {
    let mut random = 9_u64;
    let mut next = |n: i32| {
        random = random.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        ((random >> 33) % n as u64) as i32
    };
    for round in 0..6 {
        let terrain = Bumps::new(round, if round % 2 == 0 { 30.0 } else { 300.0 });
        let (x, z) = (next(100_000) - 50_000, next(100_000) - 50_000);
        let ground = terrain.height(x, z);
        let world = EditedWorld::new(terrain);
        for _ in 0..600 {
            let at = IVec3::new(x + next(80) - 40, ground + next(24) - 10, z + next(80) - 40);
            let shape = match next(2) {
                0 => EditShape::Voxel(at),
                _ => EditShape::block_at(at),
            };
            let op = if next(3) == 0 {
                EditOp::Remove
            } else {
                EditOp::Place(WOOD)
            };
            world.apply(&EditCommand { shape, op });
        }
        let start = IVec3::new(x, ground + 20, z).as_dvec3() * VOXEL_SIZE;
        let mut state = PlayerState::at(start);
        for _ in 0..200 {
            let input = WalkInput {
                direction: Vec2::new(next(21) as f32 - 10.0, next(21) as f32 - 10.0) / 10.0,
                sprint: next(2) == 0,
                jump: next(3) == 0,
                crouch: next(4) == 0,
            };
            state = walk(state, input, 0.4, &world);
        }
        assert!(state.feet.is_finite());
    }
}

#[test]
fn box_queries_match_single_voxels() {
    let terrain = Bumps::new(3, 300.0);
    let ground = terrain.height(60, 60);
    let world = EditedWorld::new(terrain);
    for i in 0..60 {
        let cell = EditShape::block_of(IVec3::new(40 + i, ground + i % 7 * 4, 62 + i % 9));
        world.apply(&EditCommand {
            shape: EditShape::Block(cell),
            op: EditOp::Place(WOOD),
        });
        let below = EditShape::Voxel(IVec3::new(55 + i % 13, ground - i % 5, 57 + i % 11));
        world.apply(&EditCommand {
            shape: below,
            op: EditOp::Remove,
        });
    }
    let (mut solid, mut free) = (0, 0);
    for i in 0..20_000 {
        let min = IVec3::new(50 + i % 17, ground - 8 + i % 23, 50 + i % 19);
        let max = min + IVec3::new(i % 4, i % 5, i % 6);
        let mut expected = false;
        crate::positions::voxels_in(min, max).for_each(|p| expected |= world.voxel(0, p) != AIR);
        assert_eq!(world.any_solid(min, max), expected, "{min} to {max}");
        *(if expected { &mut solid } else { &mut free }) += 1;
    }
    assert!(solid > 1000 && free > 1000);
}

#[test]
fn spawning() {
    let terrain = || Bumps::new(7, 30.0);
    let safe = |world: &EditedWorld| {
        let feet = spawn_point(world);
        let end = walk(PlayerState::at(feet), STILL, 0.2, world);
        assert_eq!(end.feet, feet);
        feet
    };
    let world = EditedWorld::new(terrain());
    let untouched = safe(&world);
    assert!(untouched.length() < 10.0);

    // A pit and a tower near the origin are avoided.
    let origin = EditShape::block_of(IVec3::new(0, terrain().height(0, 0), 0));
    let edit = |world: &EditedWorld, cell, op| {
        world.apply(&EditCommand {
            shape: EditShape::Block(cell),
            op,
        });
    };
    let (low, high) = (
        origin - IVec3::new(10, 30, 10),
        origin + IVec3::new(11, 8, 11),
    );
    crate::positions::voxels_in(low, high).for_each(|cell| edit(&world, cell, EditOp::Remove));
    let beside = safe(&world);
    assert!(
        beside.x.abs().max(beside.z.abs()) > 10.0,
        "{beside} {untouched}"
    );
    assert!((beside.y - untouched.y).abs() < 10.0);

    // Everything built over: on top.
    let world = EditedWorld::new(terrain());
    let (low, high) = (
        origin + IVec3::new(-67, 12, -67),
        origin + IVec3::new(68, 13, 68),
    );
    crate::positions::voxels_in(low, high).for_each(|cell| edit(&world, cell, EditOp::Place(WOOD)));
    assert_near(safe(&world).y, f64::from(origin.y + 13));
}

#[test]
fn placing_into_a_body() {
    let body = Body::new(DVec3::new(0.5, 1.0, 0.5), false);
    let fills = |shape, op| body.is_filled_by(&EditCommand { shape, op });
    let place = EditOp::Place(WOOD);
    assert!(fills(EditShape::Block(IVec3::new(0, 1, 0)), place));
    assert!(fills(EditShape::Voxel(IVec3::new(2, 11, 2)), place));
    // Right under the feet, over the head and beside.
    assert!(!fills(EditShape::Block(IVec3::ZERO), place));
    assert!(!fills(EditShape::Voxel(IVec3::new(2, 12, 2)), place));
    assert!(!fills(EditShape::Block(IVec3::new(1, 1, 0)), place));
    assert!(!fills(
        EditShape::Block(IVec3::new(0, 1, 0)),
        EditOp::Remove
    ));
}
