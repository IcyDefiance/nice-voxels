//! Runs servers and clients side by side in one thread, without graphics.
#![allow(dead_code, reason = "each test file uses a part of it")]

use std::{
    collections::VecDeque,
    net::{Ipv4Addr, SocketAddr},
    path::Path,
    sync::{Arc, LazyLock},
    time::{Duration, Instant},
};

use bevy::{math::DVec3, prelude::*, state::app::StatesPlugin, time::TimeUpdateStrategy};
use bytes::Bytes;
use nice_voxels_modding::{Game, ModdingPlugin, registered_by};
use nice_voxels_multiplayer::{
    client::{
        self, ConnectTo, EditRequest, MovementSystems, PlayerControl, SessionEnded, SimWorld,
    },
    link::{LocalEnd, local_link},
    movement::PredictedPlayer,
    protocol::PlayerPose,
    save::{
        files::{self, Loaded, WorldFiles},
        worlds::Worlds,
    },
    server::{self, EditLimits, ServerConfig, ServerThread, ServerWorld},
};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, ChunkSource, EditCommand, EditOp, EditShape, EditedWorld, Registry, Voxel,
    player::{PlayerInput, feel},
};

pub const SEED: u64 = 7;
pub const RELIEF: f32 = 30.0;
/// The number of `base:wood`, which [`registry`] checks.
pub const WOOD: Voxel = Voxel::from_number(6);

/// Channel numbers, after those replicon uses itself. `Hello` and `Goodbye` must never move, or
/// older versions can't be told why they are refused.
pub const HELLO: usize = 1;
pub const ACTION: usize = 2;
pub const GOODBYE: usize = 2;
pub const WORLD: usize = 3;

pub const GAME: Game = Game {
    name: "Test",
    version: "1.2",
};

/// The mods of these servers and clients.
pub fn mods(app: &mut App) {
    app.add_plugins((
        ModdingPlugin {
            game: GAME,
            default_generator: "base:hills",
        },
        nice_voxels_base::blocks::plugin,
        nice_voxels_base::terrain::plugin,
    ));
}

/// What [`mods`] register.
pub fn registry() -> Arc<Registry> {
    static REGISTRY: LazyLock<Arc<Registry>> = LazyLock::new(|| {
        let registry = registered_by(mods);
        assert_eq!(registry.materials().number("base:wood"), Some(WOOD));
        registry
    });
    REGISTRY.clone()
}

/// A server any program on this computer can join, on a free port.
pub fn config() -> ServerConfig {
    ServerConfig {
        seed: SEED,
        relief: RELIEF,
        edit_limits: EditLimits::NONE,
        listen: Some(SocketAddr::from((Ipv4Addr::LOCALHOST, 0))),
        ..ServerConfig::new(mods)
    }
}

/// A server that only takes clients in this process.
pub fn closed_config() -> ServerConfig {
    ServerConfig {
        listen: None,
        ..config()
    }
}

/// Where clients can reach a server.
pub fn address(server: &App) -> String {
    server::address(server).unwrap().to_string()
}

/// A client that isn't connected yet.
pub fn client_app() -> App {
    client_app_with(mods)
}

pub fn client_app_with(mods: fn(&mut App)) -> App {
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, client::plugin, mods));
    app.init_resource::<FlyTo>()
        .add_systems(FixedUpdate, fly_to.before(MovementSystems));
    app.finish();
    app.cleanup();
    app
}

/// A client that joins the server at `address`.
pub fn join(address: &str) -> App {
    join_with(address, mods)
}

pub fn join_with(address: &str, mods: fn(&mut App)) -> App {
    let mut app = client_app_with(mods);
    client::connect(app.world_mut(), ConnectTo::Address(address.into()));
    app
}

/// A client that joins through a link in this process.
pub fn join_local(end: LocalEnd) -> App {
    let mut app = client_app();
    client::connect(app.world_mut(), ConnectTo::Local(end));
    app
}

/// Only stops tests that hang. Joining a large world takes about 30 seconds on CI, whose build isn't
/// optimised.
pub const TIME_LIMIT: Duration = Duration::from_secs(120);

/// How long some work takes, and its result.
pub fn timed<T>(work: impl FnOnce() -> T) -> (Duration, T) {
    let started = Instant::now();
    let result = work();
    (started.elapsed(), result)
}

pub fn ms(duration: Duration) -> f64 {
    duration.as_secs_f64() * 1e3
}

/// Updates every app once, in this order.
pub fn update_all(apps: &mut [&mut App]) {
    for app in apps {
        app.update();
    }
}

/// Updates every app until `done`, or fails after [`TIME_LIMIT`].
#[track_caller]
pub fn run_until(what: &str, apps: &mut [&mut App], mut done: impl FnMut(&mut [&mut App]) -> bool) {
    let started = Instant::now();
    loop {
        update_all(apps);
        if done(apps) {
            return;
        }
        assert!(started.elapsed() < TIME_LIMIT, "gave up: {what}");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// A server, and a client in the same process that joined it. Both have the mods in `config`.
#[track_caller]
pub fn server_and_client(config: &ServerConfig) -> (App, App) {
    let (end, server_end) = local_link();
    let mut server = server::build(config, [server_end]).unwrap();
    let mut client = client_app_with(config.mods);
    client::connect(client.world_mut(), ConnectTo::Local(end));
    run_until("joining", &mut [&mut server, &mut client], |apps| {
        is_playing(apps[1])
    });
    (server, client)
}

pub fn is_playing(app: &App) -> bool {
    app.world().contains_resource::<SimWorld>()
}

/// Why the client's session ended, if it did in the last two updates.
pub fn ended(app: &App) -> Option<String> {
    let messages = app.world().resource::<Messages<SessionEnded>>();
    let mut cursor = messages.get_cursor();
    cursor.read(messages).last().map(|e| e.reason.clone())
}

/// Updates every app until the session of the last one ends, and returns why.
#[track_caller]
pub fn run_until_ended(apps: &mut [&mut App]) -> String {
    let mut reason = None;
    run_until("ending", apps, |apps| {
        reason = apps.last().and_then(|app| ended(app));
        reason.is_some()
    });
    reason.unwrap()
}

pub fn client_world(app: &App) -> Arc<EditedWorld> {
    app.world().resource::<SimWorld>().0.clone()
}

pub fn server_world(app: &App) -> Arc<EditedWorld> {
    app.world().resource::<ServerWorld>().world.clone()
}

/// Where the server has every player.
pub fn poses(server: &mut App) -> Vec<PlayerPose> {
    let world = server.world_mut();
    world.query::<&PlayerPose>().iter(world).copied().collect()
}

pub fn edit(app: &mut App, command: EditCommand) {
    app.world_mut().write_message(EditRequest(command));
}

/// Where a test wants the player's feet, if anywhere.
#[derive(Resource, Default)]
struct FlyTo(Option<DVec3>);

fn fly_to(
    to: Res<FlyTo>,
    player: Option<Res<PredictedPlayer>>,
    mut control: ResMut<PlayerControl>,
) {
    if let (Some(to), Some(player)) = (to.0, player) {
        let velocity = (to - player.state().feet) * feel::TICK_RATE;
        control.input = PlayerInput::Fly(velocity.as_vec3());
    }
}

/// Makes the player fly until their eye is at `eye`, and stay there.
pub fn look_from(app: &mut App, eye: Vec3) {
    let feet = eye.as_dvec3() - DVec3::Y * feel::EYE_HEIGHT;
    app.world_mut().resource_mut::<FlyTo>().0 = Some(feet);
}

pub fn is_near(a: DVec3, b: Vec3) -> bool {
    a.distance(b.as_dvec3()) < 1e-3
}

/// Makes this much time pass in every update, however long it really takes.
pub fn fixed_time(app: &mut App, step: Duration) {
    app.insert_resource(TimeUpdateStrategy::ManualDuration(step));
}

/// The terrain of the servers here.
pub fn terrain() -> Box<dyn ChunkSource> {
    hills(RELIEF)
}

/// The height of the untouched ground there.
pub fn ground(x: i32, z: i32) -> i32 {
    nice_voxels_world::ground(&*terrain(), x, z)
}

/// Terrain like that of the servers here, but with another relief.
pub fn hills(relief: f32) -> Box<dyn ChunkSource> {
    let registry = registry();
    let generator = registry.default_generator();
    generator.build(SEED, relief, registry.materials())
}

/// The voxels of every chunk either world stores are the same in both, at every level of detail.
pub fn same_worlds(a: &EditedWorld, b: &EditedWorld) -> bool {
    let nodes = [a.edited_nodes(), b.edited_nodes()].concat();
    nodes.into_iter().all(|node| {
        let [mut x, mut y] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
        a.chunk(node.level, node.pos).unpack(&mut x);
        b.chunk(node.level, node.pos).unpack(&mut y);
        x == y
    })
}

/// A small, repeatable random number generator.
pub struct Random(pub u64);

impl Random {
    /// A number from 0 up to, but not including, `n`.
    pub fn next(&mut self, n: i32) -> i32 {
        self.0 = self.0.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
        ((self.0 >> 33) % n as u64) as i32
    }

    /// A random edit near the ground, within `spread` voxels of the origin.
    pub fn command(&mut self, terrain: &dyn ChunkSource, spread: i32) -> EditCommand {
        let (x, z) = (self.next(spread), self.next(spread));
        let ground = nice_voxels_world::ground(terrain, x, z);
        let at = ivec3(x, ground + self.next(12) - 6, z);
        let shape = match self.next(2) {
            0 => EditShape::Voxel(at),
            _ => EditShape::block_at(at),
        };
        let op = match self.next(5) {
            0 | 1 => EditOp::Remove,
            _ => EditOp::Place(Voxel::from_number(2 + self.next(8) as u16)),
        };
        EditCommand { shape, op }
    }
}

/// Makes `count` edits before anyone joins.
pub fn prepare(server: &mut App, seed: u64, count: usize, spread: i32) {
    let terrain = terrain();
    let mut world = server.world_mut().resource_mut::<ServerWorld>();
    let mut random = Random(seed);
    for _ in 0..count {
        world.apply(&random.command(&*terrain, spread));
    }
}

/// Passes packets between a client and a server, each after a random number of steps. Keeps the
/// order within a channel, but not between channels, as QUIC does.
pub struct SlowLink {
    ends: [LocalEnd; 2],
    queues: [Vec<VecDeque<(u32, Bytes)>>; 2],
    step: u32,
    random: Random,
}

impl SlowLink {
    const CHANNELS: usize = 16;

    /// The link, the client's end and the server's end.
    pub fn new(seed: u64) -> (Self, LocalEnd, LocalEnd) {
        let (client, near) = local_link();
        let (far, server) = local_link();
        let link = Self {
            ends: [near, far],
            queues: [(); 2].map(|_| vec![VecDeque::new(); Self::CHANNELS]),
            step: 0,
            random: Random(seed),
        };
        (link, client, server)
    }

    /// Takes in what both ends sent, and delivers what is due.
    pub fn step(&mut self) {
        self.step += 1;
        for from in 0..2 {
            while let Ok(Some((channel, message))) = self.ends[from].receive() {
                let due = self.step + self.random.next(9) as u32;
                self.queues[from][channel].push_back((due, message));
            }
            for (channel, queue) in self.queues[from].iter_mut().enumerate() {
                while let Some((_, message)) = queue.pop_front_if(|(due, _)| *due <= self.step) {
                    // Fails if the other end is gone, which a test may want.
                    let _ = self.ends[1 - from].send(channel, message);
                }
            }
        }
    }
}

/// Starts a server on its own thread, and waits until it's ready.
#[track_caller]
pub fn start_thread(config: ServerConfig, local: LocalEnd) -> ServerThread {
    let mut thread = ServerThread::start(config, local).unwrap();
    let started = Instant::now();
    loop {
        if let Some(result) = thread.check_started() {
            result.expect("the server should start");
            return thread;
        }
        assert!(started.elapsed() < TIME_LIMIT, "the server never started");
        std::thread::sleep(Duration::from_millis(1));
    }
}

/// Makes a world in `temp`, and the configuration of a server that saves to it.
pub fn saved_config(temp: &Path) -> ServerConfig {
    let worlds = Worlds::new(temp, registry());
    let folder = worlds.create("Test", SEED, RELIEF).unwrap();
    ServerConfig {
        saved_world: Some(folder),
        // Those of the saved world count.
        seed: SEED + 1,
        ..config()
    }
}

/// Places a voxel of wood.
pub fn wood_at(at: IVec3) -> EditCommand {
    EditCommand {
        shape: EditShape::Voxel(at),
        op: EditOp::Place(WOOD),
    }
}

/// Edits that a player can make one after another without moving: a pillar in the air.
pub fn place(i: i32) -> EditCommand {
    wood_at(pillar() + ivec3(i % 8, i / 64, i / 8 % 8))
}

/// The lowest corner of the pillar by [`place`].
pub fn pillar() -> IVec3 {
    ivec3(4, ground(4, 4) + 12, 4)
}

/// How many of the edits by [`place`] a world has. None may be missing before the last.
#[track_caller]
pub fn placed(world: &EditedWorld) -> i32 {
    let has = |i: i32| match place(i).shape {
        EditShape::Voxel(at) => world.voxel(0, at) == WOOD,
        EditShape::Block(_) => unreachable!(),
    };
    let count = (0..).take_while(|i| has(*i)).count() as i32;
    assert!((count..count + 100).all(|i| !has(i)), "edits are missing");
    count
}

/// Loads the world in `folder`, which no server may be using.
#[track_caller]
pub fn load(folder: &Path) -> EditedWorld {
    open_files(folder).1.world
}

/// Opens the files of the world in `folder`, which no server may be using.
#[track_caller]
pub fn open_files(folder: &Path) -> (WorldFiles, Loaded) {
    files::open(folder, &registry()).unwrap()
}
