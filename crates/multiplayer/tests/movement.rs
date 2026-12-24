//! Players who walk: the client and the server agree, also over a bad connection, and cheating
//! doesn't get anyone anywhere.

mod common;

use std::time::Duration;

use bevy::{math::DVec3, prelude::*};
use common::*;
use nice_voxels_multiplayer::{
    client::{MovementSystems, PlayerControl},
    link::{LocalEnd, local_link},
    movement::PredictedPlayer,
    protocol::{ActionMessage, Hello, MoveMessage, PlayerPose, WorldMessage},
    server::{self, EditLimits, ServerConfig},
};
use nice_voxels_world::{
    ChunkSource, EditCommand, EditOp, EditShape, material,
    player::{PlayerInput, PlayerState, VOXEL_METRES, WalkInput, feel},
};

const FRAME: Duration = Duration::from_micros(16_667);
/// Channel numbers; see `untrusted.rs`.
const HELLO: usize = 1;
const ACTION: usize = 2;
const WORLD: usize = 3;

fn walking(x: f32, z: f32) -> WalkInput {
    WalkInput {
        direction: Vec2::new(x, z),
        ..default()
    }
}

/// A walk with everything in it, by tick.
fn route(tick: usize) -> PlayerInput {
    let directions = [(1.0, 0.2), (0.0, 1.0), (-0.7, 0.7), (0.0, 0.0), (0.3, -1.0)];
    let (x, z) = directions[tick / 45 % 5];
    PlayerInput::Walk(WalkInput {
        sprint: (tick / 60).is_multiple_of(2),
        jump: tick % 50 < 10,
        crouch: tick % 170 > 140,
        ..walking(x, z)
    })
}

/// Where the player was after each tick.
#[derive(Resource, Default)]
struct Track(Vec<DVec3>);

/// Makes the player follow [`route`].
fn follow_route(app: &mut App) {
    app.init_resource::<Track>().add_systems(
        FixedUpdate,
        (
            (|track: Res<Track>, mut control: ResMut<PlayerControl>| {
                control.input = route(track.0.len());
            })
            .before(MovementSystems),
            (|mut track: ResMut<Track>, player: Res<PredictedPlayer>| {
                track.0.push(player.state().feet);
            })
            .after(MovementSystems),
        )
            .run_if(resource_exists::<PredictedPlayer>),
    );
}

fn player(app: &App) -> &PredictedPlayer {
    app.world().resource::<PredictedPlayer>()
}

/// Where the server has every player.
fn poses(server: &mut App) -> Vec<PlayerPose> {
    let world = server.world_mut();
    world.query::<&PlayerPose>().iter(world).copied().collect()
}

fn walk(app: &mut App, input: WalkInput) {
    let mut control = app.world_mut().resource_mut::<PlayerControl>();
    control.input = PlayerInput::Walk(input);
}

fn block(cell: IVec3) -> EditCommand {
    EditCommand {
        shape: EditShape::Block(cell),
        op: EditOp::Place(material::WOOD),
    }
}

#[test]
fn the_frame_rate_makes_no_difference() {
    let tracks = [20, 60, 240].map(|rate| {
        let (end, server_end) = local_link();
        let mut server = server::build(&closed_config(), [server_end]).unwrap();
        let mut app = join_local(end);
        run_until("joining", &mut [&mut server, &mut app], |apps| {
            is_playing(apps[1])
        });
        follow_route(&mut app);
        fixed_time(&mut app, Duration::from_secs(1) / rate);
        while app
            .world()
            .get_resource::<Track>()
            .is_none_or(|t| t.0.len() < 600)
        {
            app.update();
        }
        let track = &app.world().resource::<Track>().0;
        // The first ticks may have come before the route.
        track[..600].to_vec()
    });
    assert!(tracks[0][0].distance(tracks[0][599]) > 2.0);
    assert_eq!(tracks[0], tracks[1]);
    assert_eq!(tracks[0], tracks[2]);
}

/// Up to 0.15 s of delay each way, different for every message.
#[test]
fn a_bad_connection_alone_never_corrects_anyone() {
    for seed in 0..5 {
        let (mut link, end, server_end) = SlowLink::new(seed);
        let mut server = server::build(&closed_config(), [server_end]).unwrap();
        let mut app = join_local(end);
        run_until("joining", &mut [&mut server, &mut app], |apps| {
            link.step();
            is_playing(apps[1])
        });
        follow_route(&mut app);
        for app in [&mut server, &mut app] {
            fixed_time(app, FRAME);
        }
        for _ in 0..1000 {
            app.update();
            link.step();
            server.update();
        }
        assert_eq!(player(&app).corrections(), 0);
        app.world_mut().remove_resource::<Track>();
    }
}

#[test]
fn blocks_in_someones_way_leave_everyone_agreeing() {
    for seed in 0..5 {
        let (mut link, end, server_end) = SlowLink::new(seed);
        let (builder, builder_end) = local_link();
        let mut server = server::build(&closed_config(), [server_end, builder_end]).unwrap();
        let (mut app, mut builder) = (join_local(end), join_local(builder));
        run_until(
            "joining",
            &mut [&mut server, &mut app, &mut builder],
            |apps| {
                link.step();
                is_playing(apps[1]) && is_playing(apps[2])
            },
        );
        for app in [&mut server, &mut app, &mut builder] {
            fixed_time(app, FRAME);
        }
        let sprint = WalkInput {
            sprint: true,
            ..walking(1.0, 0.0)
        };
        walk(&mut app, sprint);
        for frame in 0..400 {
            if frame == 60 {
                // Right where the player is on their own screen, across their path. The server
                // still has them further back.
                let feet = player(&app).state().feet.floor().as_ivec3();
                for y in -1..4 {
                    for z in -3..4 {
                        edit(&mut builder, block(feet + IVec3::new(0, y, z)));
                    }
                }
            }
            if frame == 200 {
                walk(&mut app, WalkInput::default());
            }
            app.update();
            builder.update();
            link.step();
            server.update();
        }
        let state = *player(&app).state();
        assert!(player(&app).corrections() > 0);
        assert!(state.body().is_free(&*client_world(&app)), "{state:?}");
        let near = |pose: &PlayerPose| pose.feet.distance(state.feet) < 1e-4;
        assert!(poses(&mut server).iter().any(near), "{state:?}");
        assert!(same_worlds(&server_world(&server), &client_world(&app)));
    }
}

/// A client that sends whatever it likes.
struct Cheater {
    server: App,
    end: LocalEnd,
}

impl Cheater {
    fn join(config: ServerConfig) -> Self {
        let (end, server_end) = local_link();
        let mut server = server::build(&config, [server_end]).unwrap();
        fixed_time(&mut server, FRAME);
        let hello = Hello::new(*server.world().resource());
        end.send(HELLO, postcard::to_stdvec(&hello).unwrap().into())
            .unwrap();
        let mut cheater = Self { server, end };
        cheater.update(3);
        cheater.received();
        cheater
    }

    fn update(&mut self, times: usize) {
        for _ in 0..times {
            self.server.update();
        }
    }

    fn send(&self, action: ActionMessage) {
        let bytes = postcard::to_stdvec(&action).unwrap();
        self.end.send(ACTION, bytes.into()).unwrap();
    }

    fn moves(&self, input: PlayerInput, ticks: usize, feet: DVec3) {
        self.send(ActionMessage::Move(MoveMessage {
            ticks: vec![input; ticks],
            yaw: 0.0,
            pitch: 0.0,
            feet,
            corrections: 0,
        }));
    }

    fn feet(&mut self) -> DVec3 {
        poses(&mut self.server)[0].feet
    }

    fn received(&mut self) -> Vec<WorldMessage> {
        let mut out = Vec::new();
        while let Ok(Some((channel, message))) = self.end.receive() {
            if channel == WORLD {
                out.push(postcard::from_bytes(&message).unwrap());
            }
        }
        out
    }

    fn correction(&mut self) -> Option<(u64, PlayerState)> {
        self.received()
            .into_iter()
            .filter_map(|message| match message {
                WorldMessage::Correction { ticks, state } => Some((ticks, state)),
                _ => None,
            })
            .next_back()
    }
}

#[test]
fn impossible_positions_are_corrected() {
    let mut cheater = Cheater::join(closed_config());
    let start = cheater.feet();
    for claim in [start + DVec3::X * 50.0, DVec3::NAN, DVec3::INFINITY] {
        let mut cheater = Cheater::join(closed_config());
        cheater.moves(PlayerInput::default(), 3, claim);
        cheater.update(2);
        assert!(cheater.feet().distance(start) < 0.1);
        let (ticks, state) = cheater.correction().unwrap();
        assert_eq!((ticks, state.feet), (3, cheater.feet()));
    }
}

#[test]
fn nobody_outruns_time() {
    let mut cheater = Cheater::join(closed_config());
    let start = cheater.feet();
    let sprint = PlayerInput::Walk(WalkInput {
        sprint: true,
        ..walking(1.0, 0.0)
    });
    // Twice as many ticks as there should be, for 10 seconds.
    for _ in 0..600 {
        cheater.moves(sprint, 2, start);
        cheater.update(1);
    }
    let seconds = 10.0 + 1.0;
    let distance = cheater.feet().distance(start);
    assert!(distance < feel::SPRINT_SPEED * seconds * 1.02, "{distance}");
    assert!(cheater.correction().is_some());

    // Far too many at once, and a message that's too long.
    let mut cheater = Cheater::join(closed_config());
    for _ in 0..200 {
        cheater.moves(sprint, 10, start);
    }
    cheater.moves(sprint, 60, start);
    cheater.update(5);
    assert!(cheater.feet().distance(start) < 1.0);
    assert_eq!(cheater.correction().unwrap().0, 2060);
}

#[test]
fn flying_can_be_forbidden() {
    for flying in [true, false] {
        let config = ServerConfig {
            flying,
            ..closed_config()
        };
        let mut cheater = Cheater::join(config.clone());
        let start = cheater.feet();
        cheater.moves(PlayerInput::Fly(Vec3::Y * 60.0), 10, start);
        cheater.update(2);
        assert_eq!(cheater.feet().y > start.y + 5.0, flying);

        // An honest client doesn't try, so it isn't corrected.
        let (end, server_end) = local_link();
        let mut server = server::build(&config, [server_end]).unwrap();
        let mut app = join_local(end);
        run_until("joining", &mut [&mut server, &mut app], |apps| {
            is_playing(apps[1])
        });
        for app in [&mut server, &mut app] {
            fixed_time(app, FRAME);
        }
        app.world_mut().resource_mut::<PlayerControl>().input = PlayerInput::Fly(Vec3::Y * 60.0);
        for _ in 0..60 {
            app.update();
            server.update();
        }
        assert_eq!(player(&app).corrections(), 0);
        assert_eq!(player(&app).state().flying, flying);
    }
}

#[test]
fn nobody_builds_into_players() {
    let config = ServerConfig {
        edit_limits: EditLimits::default(),
        ..closed_config()
    };
    let (a, a_end) = local_link();
    let (b, b_end) = local_link();
    let mut server = server::build(&config, [a_end, b_end]).unwrap();
    let (mut a, mut b) = (join_local(a), join_local(b));
    run_until("joining", &mut [&mut server, &mut a, &mut b], |apps| {
        is_playing(apps[1]) && is_playing(apps[2])
    });
    // B walks 2 m away from A.
    walk(&mut b, walking(1.0, 0.0));
    for app in [&mut server, &mut a, &mut b] {
        fixed_time(app, FRAME);
    }
    let mut run = |a: &mut App, b: &mut App, frames| {
        for _ in 0..frames {
            [&mut *a, &mut *b, &mut server]
                .into_iter()
                .for_each(App::update);
        }
    };
    run(&mut a, &mut b, 30);
    walk(&mut b, WalkInput::default());
    run(&mut a, &mut b, 30);
    let (a_feet, b_feet) = (player(&a).state().feet, player(&b).state().feet);
    assert!(a_feet.distance(b_feet) > 1.5);
    let voxel_at = |p: DVec3| (p / VOXEL_METRES).floor().as_ivec3();
    let world = client_world(&a);
    for (feet, placed) in [
        (a_feet, false),
        (b_feet, false),
        ((a_feet + b_feet) / 2.0, true),
    ] {
        let at = voxel_at(feet + DVec3::Y * 1.2);
        edit(
            &mut a,
            EditCommand {
                shape: EditShape::Voxel(at),
                op: EditOp::Place(material::WOOD),
            },
        );
        run(&mut a, &mut b, 10);
        assert_eq!(world.voxel(0, at) == material::WOOD, placed, "{at}");
    }
    assert_eq!(player(&a).corrections() + player(&b).corrections(), 0);
}
