use glam::{DVec3, IVec3, Vec2, Vec3};

use super::{feel::*, *};
use crate::{
    AIR, ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, VOXEL_SIZE, VoxelPos,
    WORLD_LIMIT, bumps::Bumps, edited::tests::Random, material::testing::WOOD,
    positions::voxels_in,
};

/// A world described by a function, solid below height 0.
struct Shape<F>(F);

impl<F: Fn(VoxelPos) -> bool> Solids for Shape<F> {
    fn blocked(&self, min: VoxelPos, max: VoxelPos) -> bool {
        voxels_in(min, max).any(|p| p.y < 0 || self.0(p))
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

fn sprint(input: WalkInput) -> WalkInput {
    WalkInput {
        sprint: true,
        ..input
    }
}

fn jump(input: WalkInput) -> WalkInput {
    WalkInput {
        jump: true,
        ..input
    }
}

fn crouch(input: WalkInput) -> WalkInput {
    WalkInput {
        crouch: true,
        ..input
    }
}

/// Fills or removes 1 m blocks, from `min` (inclusive) to `max` (exclusive).
fn edit_blocks(world: &EditedWorld, min: IVec3, max: IVec3, op: EditOp) {
    for block in voxels_in(min, max) {
        world.apply(&EditCommand {
            shape: EditShape::Block(block),
            op,
        });
    }
}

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

// What players can be and ask for

#[test]
fn speeds() {
    let world = flat();
    let start = standing(0.0, 0.0, &world);
    for (input, speed) in [
        (towards(1.0, 0.0), WALK_SPEED),
        // Not faster on the diagonal, or for a client that asks for more.
        (towards(1.0, 1.0), WALK_SPEED),
        (towards(1e9, 0.0), WALK_SPEED),
        (sprint(towards(0.0, -1.0)), SPRINT_SPEED),
        (sprint(crouch(towards(0.0, -1.0))), CROUCH_SPEED),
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
fn impossible_states_are_not_valid() {
    let limit = f64::from(WORLD_LIMIT) * VOXEL_SIZE;
    let good = PlayerState::at(DVec3::new(limit, -limit, 0.0));
    assert!(good.is_valid());

    let is_valid = |change: &dyn Fn(&mut PlayerState)| {
        let mut state = good;
        change(&mut state);
        state.is_valid()
    };
    for bad in [f64::NAN, f64::INFINITY, -1e300] {
        for axis in 0..3 {
            assert!(!is_valid(&|state| state.feet[axis] = bad));
            assert!(!is_valid(&|state| state.velocity[axis] = bad));
        }
        assert!(!is_valid(&|state| state.climbed = bad));
    }
}

/// Any input, from any valid state, leads to a valid state.
#[test]
fn states_stay_valid() {
    let mut random = Random(8);
    let world = Shape(|p: VoxelPos| (p.x * 7 + p.y * 13 + p.z * 29).rem_euclid(97) == 0);
    let limit = f64::from(WORLD_LIMIT) * VOXEL_SIZE;

    for round in 0..300 {
        let mut vector = |scale: f64| {
            DVec3::from_array([(); 3].map(|_| f64::from(random.next(2001) - 1000) / 1000.0 * scale))
        };
        let mut state = PlayerState {
            feet: vector([10.0, limit][round % 2]).with_y(5.0),
            velocity: vector([10.0, MAX_FLY_SPEED][round / 2 % 2]),
            ..PlayerState::default()
        };
        for _ in 0..100 {
            let number = [0.0, 1.0, -1.0, 0.7, 1e30, f32::MAX, f32::NAN, f32::INFINITY];
            let mut any = || number[random.next(8) as usize];
            let (x, y, z) = (any(), any(), any());
            let input = if random.next(4) == 0 {
                PlayerInput::Fly(Vec3::new(x, y, z))
            } else {
                PlayerInput::Walk(WalkInput {
                    direction: Vec2::new(x, z),
                    sprint: random.next(2) == 0,
                    jump: random.next(3) == 0,
                    crouch: random.next(4) == 0,
                })
            };
            state = step(state, &input, &world);
            assert!(state.is_valid(), "{state:?} after {input:?}");
        }
    }
}

// Collisions

/// Moves random bodies, many of them right next to a voxel, through scattered voxels.
#[test]
fn sweeps_stop_at_the_first_solid_voxel() {
    let mut random = Random(5);
    let world = Shape(|p: VoxelPos| (p.x * 7 + p.y * 13 + p.z * 29).rem_euclid(97) == 0);
    let (mut stopped, mut unhindered) = (0, 0);

    for _ in 0..20_000 {
        // On a voxel's boundary, give or take a rounding error.
        let mut coordinate = || {
            let error = f64::from(random.next(3) - 1) * 1e-7;
            f64::from(random.next(80)) * VOXEL_SIZE + WIDTH / 2.0 + error
        };
        let feet = DVec3::new(coordinate(), coordinate(), coordinate());
        let body = Body::new(feet, false);
        if !body.is_free(&world) {
            continue;
        }
        let axis = random.next(3) as usize;
        let distance = f64::from(random.next(4001) - 2000) / 1000.0;

        let moved = body.sweep(&world, axis, distance);
        let after = |moved: f64| {
            let mut feet = feet;
            feet[axis] += moved;
            Body::new(feet, false)
        };

        assert!(
            moved * distance >= 0.0,
            "went backwards: {moved} of {distance}"
        );
        assert!(moved.abs() <= distance.abs());
        assert!(after(moved).is_free(&world));
        if moved == distance {
            unhindered += 1;
        } else {
            let further = moved + 1e-4_f64.copysign(distance);
            assert!(!after(further).is_free(&world), "stopped too early");
            stopped += 1;
        }
    }
    assert!(
        stopped > 1000 && unhindered > 1000,
        "{stopped}, {unhindered}"
    );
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
        let end = walk(start, towards(aim.x, aim.z), 3.0, &pillar);

        // The same with x and z swapped.
        let swapped = standing(from.z, from.x, &pillar);
        let swapped = walk(swapped, towards(aim.z, aim.x), 3.0, &pillar);
        assert_near(swapped.feet.x, end.feet.z);
        assert_near(swapped.feet.z, end.feet.x);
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
        let expected = voxels_in(min, max).any(|p| world.voxel(0, p) != AIR);
        assert_eq!(world.any_solid(min, max), expected, "{min} to {max}");
        *(if expected { &mut solid } else { &mut free }) += 1;
    }
    assert!(solid > 1000 && free > 1000);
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

// Steps and slopes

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
fn a_low_ceiling_stops_a_step() {
    // The step fits, but not the head above it.
    let world = Shape(|p: VoxelPos| p.x >= 8 && (p.y < 2 || p.y >= 9));
    let end = walk(standing(0.0, 0.0, &world), towards(1.0, 0.0), 2.0, &world);
    assert_near(end.feet.x, 2.0 - WIDTH / 2.0);
    assert_near(end.feet.y, 0.0);
}

/// What a step does to the speed, and to when the next one can be taken.
#[test]
fn taking_a_step() {
    for voxels in [1, 2] {
        let world = Shape(move |p: VoxelPos| p.z >= 4 || (p.x >= 8 && p.y < voxels));
        let mut state = walk(standing(0.0, 0.0, &world), towards(0.0, 1.0), 1.0, &world);
        while state.feet.y == 0.0 {
            state = walk(state, towards(1.0, 0.5), TICK, &world);
        }
        assert_near(state.climbed, f64::from(voxels) * VOXEL_SIZE);
        assert!(state.velocity.x > 3.0, "slowed down by the step");
        assert_near(state.velocity.z, 0.0);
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
    let sprint = sprint(towards(1.0, 0.0));
    let climb = |run: i32| {
        let world = Shape(move |p: VoxelPos| p.x >= 0 && p.y < 2 * (p.x.div_euclid(run) + 1));
        let start = walk(standing(-3.0, 0.0, &world), sprint, 1.0, &world);
        let end = walk(start, sprint, 2.0, &world);
        // Waiting for the next step doesn't lose any speed.
        assert_near(end.velocity.x, SPRINT_SPEED);
        end.feet - start.feet
    };
    assert!(climb(2).x > SPRINT_SPEED * 2.0 * 0.95, "{}", climb(2));
    let steep = climb(1).y / 2.0;
    assert!(
        (CLIMB_SPEED * 0.7..=CLIMB_SPEED * 1.05).contains(&steep),
        "{steep}"
    );
}

#[test]
fn sprinting_down_steep_slopes_is_falling() {
    // Down 0.5 m every 0.5 m, and every 0.25 m.
    for (run, falls) in [(2, false), (1, true)] {
        let world = Shape(move |p: VoxelPos| p.x < 0 && p.y < 2 * -p.x.div_euclid(run));
        let sprint = sprint(towards(1.0, 0.0));
        let mut state = PlayerState::at(DVec3::new(-10.0, 0.0, 0.0));
        state.feet.y = f64::from(2 * (41 / run + 1)) * VOXEL_SIZE;
        state = walk(state, STILL, 0.5, &world);
        let mut fell = false;
        while state.feet.x < 0.0 {
            state = walk(state, sprint, TICK, &world);
            fell |= !state.grounded;
        }
        assert_eq!(fell, falls);
    }
}

// In the air

#[test]
fn jumping() {
    let world = flat();
    let mut state = standing(0.0, 0.0, &world);
    let mut highest: f64 = 0.0;
    state = walk(state, jump(STILL), TICK, &world);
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
        let input = jump(towards(1.0, 0.0));
        let end = walk(standing(0.0, 0.0, &world), input, 3.0, &world);
        let end = walk(end, STILL, 1.0, &world);
        assert_near(end.feet.y, height);
    }

    // The head hits the ceiling, and the player comes straight down.
    let world = Shape(|p: VoxelPos| p.y >= 8);
    let jump = walk(standing(0.0, 0.0, &world), jump(STILL), TICK, &world);
    let mut state = jump;
    while state.feet.y > 0.0 {
        assert!(!state.grounded, "stands on nothing: {state:?}");
        state = walk(state, STILL, TICK, &world);
    }
    let end = walk(jump, STILL, 0.25, &world);
    assert!(end.grounded);
}

#[test]
fn steering_in_the_air() {
    let world = flat();

    // Letting go keeps the speed.
    let running = walk(standing(0.0, 0.0, &world), towards(1.0, 0.0), 1.0, &world);
    let start = walk(running, jump(towards(1.0, 0.0)), TICK, &world);
    let end = walk(start, STILL, 0.3, &world);
    assert!(!end.grounded);
    assert_near(end.velocity.x, WALK_SPEED);

    // Speeding up takes longer than on the ground.
    let start = walk(standing(0.0, 0.0, &world), jump(STILL), TICK, &world);
    let end = walk(start, towards(1.0, 0.0), 0.1, &world);
    assert!(!end.grounded);
    assert_near(end.velocity.x, AIR_ACCELERATION * 0.1);
}

#[test]
fn falling_has_a_top_speed() {
    let state = PlayerState::at(DVec3::Y * 1000.0);
    assert_near(walk(state, STILL, 5.0, &flat()).velocity.y, -TERMINAL_SPEED);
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
fn stopping_to_fly_stops_the_player() {
    let start = PlayerState::at(DVec3::Y * 10.0);
    let flying = step(
        start,
        &PlayerInput::Fly(Vec3::new(50.0, 50.0, 0.0)),
        &flat(),
    );
    let end = walk(flying, STILL, TICK, &flat());
    assert_near(end.feet.x, flying.feet.x);
    assert!(end.feet.y < flying.feet.y);
}

// Crouching

#[test]
fn crouching() {
    // A tunnel 1.5 m high.
    let tunnel = Shape(|p: VoxelPos| (8..40).contains(&p.x) && p.y >= 6);
    let start = standing(0.0, 0.0, &tunnel);
    let stopped = walk(start, towards(1.0, 0.0), 2.0, &tunnel);
    assert_near(stopped.feet.x, 2.0 - WIDTH / 2.0);
    let inside = walk(stopped, crouch(towards(1.0, 0.0)), 2.0, &tunnel);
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
        let input = towards(angle.cos(), angle.sin());
        let end = walk(start, crouch(input), 10.0, &platform);
        assert!(end.grounded && end.feet.y == 2.0, "{end:?}");
        // Right up to the edges it walks towards, with the body over them.
        for (feet, direction) in [
            (end.feet.x, input.direction.x),
            (end.feet.z, input.direction.y),
        ] {
            assert!(feet.abs() > 2.0 || direction.abs() < 0.1, "{end:?}");
        }
        let end = walk(start, input, 10.0, &platform);
        assert_near(end.feet.y, 0.0);
    }
    // One step down isn't an edge.
    let low = Shape(|p: VoxelPos| p.x < 8 && p.y < 2);
    let start = walk(PlayerState::at(DVec3::Y * 0.5), STILL, 0.1, &low);
    let end = walk(start, crouch(towards(1.0, 0.0)), 3.0, &low);
    assert_near(end.feet.y, 0.0);
}

#[test]
fn crouching_players_stop_at_edges() {
    let platform = Shape(|p: VoxelPos| p.x < 8 && p.y < 8);
    let start = walk(PlayerState::at(DVec3::Y * 2.0), STILL, 0.1, &platform);
    for z in [0.0, 1.0] {
        let input = crouch(towards(1.0, z));
        let end = walk(start, input, 5.0, &platform);
        assert_near(end.velocity.x, 0.0);
        // Along the edge it goes on.
        assert!(end.feet.z >= f64::from(z) * 5.0, "{end:?}");
    }
}

#[test]
fn crouching_players_fall_when_the_ground_is_removed() {
    let block = Shape(|p: VoxelPos| p.y < 8);
    let start = walk(PlayerState::at(DVec3::Y * 2.0), STILL, 0.1, &block);
    for direction in [0.0, 1.0] {
        let input = crouch(towards(direction, 0.0));
        let crouching = walk(start, input, 0.5, &block);
        assert!(crouching.grounded && crouching.crouching);
        let end = walk(crouching, input, 1.0, &flat());
        assert_near(end.feet.y, 0.0);
    }
}

// Finding room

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
    let (low, high) = (
        origin - IVec3::new(10, 30, 10),
        origin + IVec3::new(11, 8, 11),
    );
    edit_blocks(&world, low, high, EditOp::Remove);
    let beside = safe(&world);
    assert!(
        beside.x.abs().max(beside.z.abs()) > 10.0,
        "{beside} {untouched}"
    );
    assert!((beside.y - untouched.y).abs() < 10.0);

    // Everything built over, higher than any ground: on top, at the origin.
    let world = EditedWorld::new(terrain());
    let sky = EditShape::block_of(IVec3::Y * world.surface_range().end).y;
    let (low, high) = (IVec3::new(-67, sky + 4, -67), IVec3::new(68, sky + 5, 68));
    edit_blocks(&world, low, high, EditOp::Place(WOOD));
    let middle = VOXEL_SIZE / 2.0;
    assert_eq!(safe(&world), DVec3::new(middle, f64::from(sky + 5), middle));

    // Also if only one corner of the body stands on it, in another chunk.
    let tower = IVec3::new(-1, sky + 20, -1);
    edit_blocks(&world, tower, tower + 1, EditOp::Place(WOOD));
    assert_eq!(
        safe(&world),
        DVec3::new(middle, f64::from(sky + 21), middle)
    );
}

#[test]
fn a_block_at_head_height_makes_the_player_crouch() {
    let world = Shape(|p: VoxelPos| p.y >= 6 && p.y < 8);
    let end = walk(PlayerState::at(DVec3::ZERO), STILL, 0.1, &world);
    assert_eq!((end.feet, end.crouching), (DVec3::ZERO, true));
}

#[test]
fn stuck_players_go_to_the_nearest_free_spot() {
    // The body reaches 0.1 m into a wall, or into the ground.
    let wall = Shape(|p: VoxelPos| p.x >= 8);
    let inside = 2.0 - WIDTH / 2.0 + 0.1;
    for feet in [DVec3::new(inside, 0.0, 0.0), DVec3::new(0.0, -0.1, 0.0)] {
        let end = free_spot(PlayerState::at(feet), &wall);
        assert!(end.body().is_free(&wall));
        assert!(end.feet.distance(feet) <= 0.125, "{feet} to {}", end.feet);
    }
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
    let mut state = start;
    for y in 0..3 {
        let block = centre + IVec3::Y * y;
        edit_blocks(&world, block, block + 1, EditOp::Place(WOOD));
        state = walk(state, STILL, 0.1, &world);
        assert!(state.feet.distance(start.feet) < 4.0);
    }
    edit_blocks(&world, centre - 4, centre + 5, EditOp::Place(WOOD));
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
fn deeply_buried_players_come_out_above() {
    let world = EditedWorld::new(Bumps::new(7, 300.0));
    for depth in [3.0, 100.0, 1e6] {
        let feet = spawn_point(&world);
        let state = PlayerState::at(feet - DVec3::Y * depth);
        let end = walk(state, STILL, 2.0, &world);
        assert!(end.feet.distance(feet) < 4.0, "{depth}: {end:?}");
    }
}

// Large worlds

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
    for side in [-1.0, 1.0] {
        let state = PlayerState::at(DVec3::splat(limit * 5.0 * side));
        let end = step(state, &PlayerInput::Fly(Vec3::ZERO), &flat());
        assert!(end.feet.abs().max_element() < limit && end.is_valid());
    }
}

/// Random walks over real terrain and edits, across chunk borders, on ground nobody read before.
#[test]
fn random_walks_never_end_inside_anything() {
    let mut random = Random(9);
    let mut next = |n: i32| random.next(n);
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
