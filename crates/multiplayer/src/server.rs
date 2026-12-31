//! The server: owns the world, checks and applies every edit, and tells clients about them.

mod joining;
mod playing;
mod thread;
mod world;

use std::{
    net::{IpAddr, Ipv4Addr, SocketAddr},
    path::PathBuf,
    time::Duration,
};

use bevy::{platform::time::Instant, prelude::*, state::app::StatesPlugin};
use bevy_replicon::prelude::*;
use nice_voxels_modding::Registered;
use nice_voxels_world::{ChunkSource, SourceFailed};

use crate::{
    link::{self, LocalEnd},
    protocol::{self, DEFAULT_PORT, Goodbye},
};

use joining::{NextPlayerId, PlayerLimit, accept_hellos, drop_strangers, greet, send_joins};
pub use playing::EditLimits;
use playing::{FlyingAllowed, play, remove_player, save_owner};
pub use thread::ServerThread;
pub use world::ServerWorld;

/// Time between updates.
const TICK: Duration = Duration::from_micros(1_000_000 / 60);
/// Connections allowed on top of the player limit, so that a full server can still say so.
const SPARE_CONNECTIONS: usize = 8;

/// What world to run, and who may join.
#[derive(Clone, Debug)]
pub struct ServerConfig {
    /// The plugin that adds every mod. The clients need the same ones.
    pub mods: fn(&mut App),
    /// The folder of the saved world to play in. `None` starts a new world that's never saved.
    pub saved_world: Option<PathBuf>,
    /// Only for a world that's not saved. A saved one has its own seed and relief.
    pub seed: u64,
    /// Metres between the lowest and highest possible ground. Also only for a world that's not saved.
    pub relief: f32,
    /// Players at once, including one in the same process.
    pub max_players: usize,
    pub edit_limits: EditLimits,
    /// Whether players may fly, through everything.
    pub flying: bool,
    /// Where to listen for clients from the network. `None` keeps the server closed.
    pub listen: Option<SocketAddr>,
}

impl ServerConfig {
    /// A new world that's never saved, closed to the network, with these mods.
    pub fn new(mods: fn(&mut App)) -> Self {
        Self {
            mods,
            saved_world: None,
            seed: 1,
            relief: 300.0,
            max_players: 16,
            edit_limits: EditLimits::default(),
            flying: true,
            listen: None,
        }
    }

    /// Listens on the default port, on every address of this computer.
    pub fn open(self) -> Self {
        Self {
            listen: Some(any_address(DEFAULT_PORT)),
            ..self
        }
    }
}

/// Every address of this computer, over IPv4.
pub fn any_address(port: u16) -> SocketAddr {
    SocketAddr::new(IpAddr::V4(Ipv4Addr::UNSPECIFIED), port)
}

/// A message for one client.
fn to_client<T>(client: Entity, message: T) -> ToClients<T> {
    ToClients {
        targets: SendTargets::Single(client.into()),
        message,
    }
}

/// Builds the server, ready to update. `local` connects clients in the same process.
///
/// Fails if it can't load the world, or can't listen, for example because the port is taken.
pub fn build(
    config: &ServerConfig,
    local: impl IntoIterator<Item = LocalEnd>,
) -> Result<App, String> {
    let mut app = App::new();
    app.add_plugins((
        MinimalPlugins,
        StatesPlugin,
        RepliconPlugins
            .set(RepliconSharedPlugin {
                auth_method: AuthMethod::Custom,
            })
            .set(ServerPlugin::new(PostUpdate))
            .disable::<ClientPlugin>()
            .disable::<ClientMessagePlugin>(),
        link::server::plugin,
        config.mods,
    ));

    protocol::register(&mut app);
    app.insert_resource(config.edit_limits)
        .insert_resource(FlyingAllowed(config.flying))
        .insert_resource(PlayerLimit(config.max_players))
        .init_resource::<NextPlayerId>()
        .add_observer(greet)
        .add_observer(remove_player)
        .add_systems(
            Update,
            (accept_hellos, play, save_owner, send_joins, drop_strangers).chain(),
        );

    app.finish();
    app.cleanup();

    let world = app.world_mut();
    // The mods have registered everything by now.
    let registry = world.resource::<Registered>().0.clone();
    world.insert_resource(ServerWorld::open(config, registry)?);
    world
        .resource_mut::<NextState<ServerState>>()
        .set(ServerState::Running);

    if let Some(address) = config.listen {
        let max_connections = config.max_players.saturating_add(SPARE_CONNECTIONS);
        let address = link::server::listen(world, address, max_connections)?;
        world.insert_resource(ListenAddress(address));
        info!("Listening on {address}");
    }

    for end in local {
        link::server::add_local_client(world, end);
    }

    Ok(app)
}

/// Tells everyone the server is closing, saves the world and disconnects them. If the last edits
/// couldn't be saved, says so in whole sentences.
pub fn shut_down(app: App) -> Result<(), String> {
    say_goodbye(app, Goodbye::Closing)
}

/// [`shut_down`] after the terrain failed. Returns what the player should know, in whole sentences.
fn shut_down_failed(app: App, failure: &SourceFailed) -> String {
    let is_saved = app.world().resource::<ServerWorld>().is_saved();
    let saved = match say_goodbye(app, Goodbye::ModFailed) {
        Ok(()) if is_saved => " Everything before that was saved.".into(),
        Ok(()) => String::new(),
        Err(error) => format!(" {error}"),
    };
    format!("The server had to stop, as {failure}.{saved}")
}

fn say_goodbye(mut app: App, goodbye: Goodbye) -> Result<(), String> {
    let world = app.world_mut();
    let clients: Vec<Entity> = world
        .query_filtered::<Entity, With<ConnectedClient>>()
        .iter(world)
        .collect();
    for client in &clients {
        world.write_message(to_client(*client, goodbye));
    }
    app.update();

    // After the last edits that anyone was told of.
    let saved = app
        .world_mut()
        .resource_mut::<ServerWorld>()
        .finish_saving();

    if !clients.is_empty() && app.world().contains_resource::<ListenAddress>() {
        // Dropping the app stops the network at once, so give the goodbyes time to leave.
        std::thread::sleep(Duration::from_millis(100));
        link::server::stop_listening(app.world_mut());
        std::thread::sleep(Duration::from_millis(50));
    }

    saved.map_err(|error| format!("The last changes to the world weren't saved: {error}"))
}

/// Updates the server at a steady rate until `stop` returns true or the app is told to exit. Then it
/// [shuts it down](shut_down).
///
/// `stop` gets the time left until the next update, and has to wait that long. If the terrain fails,
/// the server stops too, without saving what happened since. That's an error as well, in whole
/// sentences.
pub fn run(mut app: App, mut stop: impl FnMut(Duration) -> bool) -> Result<(), String> {
    let mut next = Instant::now();
    loop {
        app.update();

        if let Some(failure) = app.world().resource::<ServerWorld>().world.failure() {
            return Err(shut_down_failed(app, &failure));
        }

        next += TICK;
        let now = Instant::now();
        // After falling behind, carry on from now instead of catching up.
        next = next.max(now);

        if app.should_exit().is_some() || stop(next - now) {
            break;
        }
    }
    shut_down(app)
}

#[derive(Resource)]
struct ListenAddress(SocketAddr);

/// Where the server listens, if it's open to the network.
pub fn address(app: &App) -> Option<SocketAddr> {
    app.world().get_resource::<ListenAddress>().map(|a| a.0)
}
