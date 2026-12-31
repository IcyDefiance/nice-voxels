//! Playing alone, hosting and joining: starts the server if this game runs one, connects to it,
//! and returns to the title screen when the connection ends.
//!
//! Every way of playing uses the same server and client from `nice-voxels-multiplayer`. Playing
//! alone runs the server on its own thread, closed to others. That server also saves the world.

use std::path::PathBuf;

use bevy::prelude::*;
use nice_voxels_modding::Registered;
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, PredictionSystems, SessionEnded},
    link::{LocalEnd, local_link},
    save::worlds::Worlds,
    server::{ServerConfig, ServerThread, any_address},
};

use crate::{AppSystems, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(client::plugin)
        .init_resource::<LocalServerConfig>()
        .init_resource::<Status>()
        .init_resource::<Notice>()
        .configure_sets(Update, PredictionSystems.in_set(AppSystems::Simulate))
        .add_systems(PreStartup, find_saved_worlds)
        .add_systems(OnEnter(Screen::Title), leave)
        .add_systems(
            Update,
            (
                connect_when_ready.run_if(resource_exists::<LocalServer>),
                return_to_title,
            ),
        )
        .add_systems(Last, stop_server_on_exit.run_if(on_message::<AppExit>));
}

/// A way to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Play {
    Alone(WorldChoice),
    /// Run a server that others can join on this port.
    Host(WorldChoice, u16),
    /// Join the server at this address.
    Join(String),
}

/// The world to play alone or host.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum WorldChoice {
    /// The one [`LocalServerConfig`] describes, gone afterwards.
    #[cfg_attr(not(any(test, feature = "benchmark")), expect(dead_code))]
    Unsaved,
    /// The saved world in this folder.
    Folder(PathBuf),
    /// The saved world with this name, made if there is none.
    Named(String),
}

/// Where this computer's worlds are saved, if it has a place for them. Exists once the game starts.
#[derive(Resource)]
pub struct SavedWorlds(pub Option<Worlds>);

impl SavedWorlds {
    pub fn get(&self) -> Result<&Worlds, String> {
        let missing = || "This computer has no data folder to save worlds in".into();
        self.0.as_ref().ok_or_else(missing)
    }
}

fn find_saved_worlds(mut commands: Commands, registered: Res<Registered>) {
    // Tests must stay away from the player's worlds.
    let root = Worlds::default_root().filter(|_| !cfg!(test));
    let worlds = root.map(|root| Worlds::new(root, registered.0.clone()));
    commands.insert_resource(SavedWorlds(worlds));
}

/// How to set up the servers that this game runs, except for the world and the port.
#[derive(Resource)]
pub struct LocalServerConfig(pub ServerConfig);

impl Default for LocalServerConfig {
    fn default() -> Self {
        Self(ServerConfig::new(nice_voxels_mods::plugin))
    }
}

/// What the loading screen says is happening.
#[derive(Resource, Default)]
pub struct Status(pub String);

/// Something to tell the player on the title screen, such as why the connection ended.
#[derive(Resource, Default)]
pub struct Notice(pub Option<String>);

/// The server this game runs, if it runs one.
#[derive(Resource)]
pub struct LocalServer {
    thread: ServerThread,
    /// This player's connection, until the server is ready for it.
    end: Option<LocalEnd>,
}

impl LocalServer {
    /// The port others can join on, if it's open to them.
    pub fn port(&self) -> Option<u16> {
        self.thread.address().map(|a| a.port())
    }

    /// What the player should know about the world's files.
    pub fn message(&self) -> Option<String> {
        let problem = self.thread.save_problem();
        problem.or_else(|| self.thread.notice())
    }
}

/// Goes to the loading screen and connects. If that fails, [`return_to_title`] says why.
pub fn play(world: &mut World, how: Play) {
    world.resource_mut::<Notice>().0 = None;
    world
        .resource_mut::<NextState<Screen>>()
        .set(Screen::Loading);

    let (choice, port) = match how {
        Play::Join(address) => {
            world.resource_mut::<Status>().0 = format!("Connecting to {address}...");
            client::connect(world, ConnectTo::Address(address));
            return;
        }
        Play::Host(choice, port) => (choice, Some(port)),
        Play::Alone(choice) => (choice, None),
    };
    world.resource_mut::<Status>().0 = "Loading...".into();
    match start_server(world, choice, port) {
        Ok(server) => world.insert_resource(server),
        Err(error) => server_failed(world, &error),
    }
}

fn start_server(
    world: &World,
    choice: WorldChoice,
    port: Option<u16>,
) -> Result<LocalServer, String> {
    let saved_world = match choice {
        WorldChoice::Unsaved => None,
        WorldChoice::Folder(folder) => Some(folder),
        WorldChoice::Named(name) => {
            let worlds = world.resource::<SavedWorlds>().get()?;
            let folder = worlds.find_or_create(&name, None, None);
            Some(folder.map_err(|e| e.to_string())?)
        }
    };
    let config = ServerConfig {
        listen: port.map(any_address),
        saved_world,
        ..world.resource::<LocalServerConfig>().0.clone()
    };

    let (end, server_end) = local_link();
    Ok(LocalServer {
        thread: ServerThread::start(config, server_end)?,
        end: Some(end),
    })
}

fn server_failed(world: &mut World, error: &str) {
    let reason = format!("Couldn't start the server: {error}");
    world.write_message(SessionEnded { reason });
}

/// Loading a large world takes a while, during which the window has to keep working.
fn connect_when_ready(world: &mut World) {
    let mut server = world.resource_mut::<LocalServer>();
    if server.end.is_none() {
        return;
    }
    match server.thread.check_started() {
        None => {}
        Some(Ok(())) => {
            if let Some(end) = server.end.take() {
                client::connect(world, ConnectTo::Local(end));
            }
        }
        Some(Err(error)) => {
            world.remove_resource::<LocalServer>();
            server_failed(world, &error);
        }
    }
}

/// Disconnects, and stops the server if this game runs it. The title screen says if that went wrong.
fn leave(world: &mut World) {
    client::disconnect(world);
    if let Err(error) = stop_server(world) {
        let mut notice = world.resource_mut::<Notice>();
        let before = notice.0.take().map(|n| n + "\n").unwrap_or_default();
        notice.0 = Some(before + &error);
    }
}

/// Closing the window saves too, and waits for it.
fn stop_server_on_exit(world: &mut World) {
    if let Err(error) = stop_server(world) {
        error!("{error}");
    }
}

fn stop_server(world: &mut World) -> Result<(), String> {
    match world.remove_resource::<LocalServer>() {
        Some(server) => server.thread.stop(),
        None => Ok(()),
    }
}

fn return_to_title(
    mut ended: MessageReader<SessionEnded>,
    mut notice: ResMut<Notice>,
    mut next_screen: ResMut<NextState<Screen>>,
) {
    if let Some(ended) = ended.read().last() {
        notice.0 = Some(ended.reason.clone());
        next_screen.set(Screen::Title);
    }
}

/// The game's terrain, for tests that don't need a server.
#[cfg(test)]
pub fn test_terrain(seed: u64, relief: f32) -> Box<dyn nice_voxels_world::ChunkSource> {
    let registry = nice_voxels_modding::registered_by(nice_voxels_mods::plugin);
    let generator = registry.default_generator();
    generator.build(seed, relief, registry.materials())
}

/// Runs a real server and connects to it, for tests of anything that needs a world.
#[cfg(test)]
pub fn test_app() -> App {
    test_app_with(|_: &mut App| {})
}

/// [`test_app`] with another plugin.
#[cfg(test)]
pub fn test_app_with(extra: impl Plugin) -> App {
    use bevy::state::app::StatesPlugin;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .init_state::<Screen>()
        .configure_sets(
            Update,
            (AppSystems::RecordInput, AppSystems::Simulate).chain(),
        )
        .add_plugins((nice_voxels_mods::plugin, plugin, extra));
    app.finish();
    app.cleanup();
    app.update();
    app
}

#[cfg(test)]
pub fn update_until(app: &mut App, mut done: impl FnMut(&mut App) -> bool) {
    let started = std::time::Instant::now();
    while !done(app) {
        app.update();
        std::thread::sleep(std::time::Duration::from_millis(1));
        assert!(started.elapsed().as_secs() < 20, "gave up waiting");
    }
}

#[cfg(test)]
mod tests {
    use std::{path::Path, time::Instant};

    use nice_voxels_modding::registered_by;
    use nice_voxels_multiplayer::{
        client::{PlayerControl, SimWorld, WorldSettings},
        protocol::Player,
        save::files,
    };
    use nice_voxels_world::player::PlayerInput;

    use super::*;

    fn worlds_in(folder: &Path) -> Worlds {
        Worlds::new(folder, registered_by(nice_voxels_mods::plugin))
    }

    fn is_playing(app: &mut App) -> bool {
        app.world().contains_resource::<SimWorld>()
    }

    fn is_at_title(app: &mut App) -> bool {
        *app.world().resource::<State<Screen>>() == Screen::Title
    }

    fn go_to(app: &mut App, screen: Screen) {
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(screen);
        app.update();
    }

    fn status(app: &App) -> &str {
        &app.world().resource::<Status>().0
    }

    fn notice(app: &App) -> Option<&str> {
        app.world().resource::<Notice>().0.as_deref()
    }

    /// Tries to play, and returns what the title screen says about it.
    fn why_not(app: &mut App, how: Play) -> String {
        play(app.world_mut(), how);
        update_until(app, |app| notice(app).is_some());
        assert!(!app.world().contains_resource::<LocalServer>());
        notice(app).unwrap().into()
    }

    #[test]
    fn host_join_and_quit() {
        let mut host = test_app();
        // Port 0 picks a free one.
        play(host.world_mut(), Play::Host(WorldChoice::Unsaved, 0));
        assert_eq!(status(&host), "Loading...");
        update_until(&mut host, is_playing);
        let port = host.world().resource::<LocalServer>().port().unwrap();
        let address = format!("127.0.0.1:{port}");
        let mut guest = test_app();
        play(guest.world_mut(), Play::Join(address.clone()));
        assert_eq!(status(&guest), format!("Connecting to {address}..."));
        update_until(&mut guest, is_playing);

        // The host quits to the title screen, which ends it for the guest too.
        go_to(&mut host, Screen::Title);
        assert!(!is_playing(&mut host));
        assert!(!host.world().contains_resource::<LocalServer>());
        assert_eq!(notice(&host), None);
        update_until(&mut guest, is_at_title);
        assert_eq!(notice(&guest), Some("The server was closed."));
    }

    /// The player returns to where they were.
    #[test]
    fn a_saved_world_can_be_played_again() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.insert_resource(SavedWorlds(Some(worlds_in(temp.path()))));
        let mut starts = Vec::new();
        for round in 0..3 {
            let choice = WorldChoice::Named("Mine".into());
            play(app.world_mut(), Play::Alone(choice));
            update_until(&mut app, is_playing);
            starts.push(app.world().resource::<WorldSettings>().start.feet);
            // The second time, the player leaves before the world is shown.
            if round != 1 {
                go_to(&mut app, Screen::Gameplay);
                let velocity = if round == 0 {
                    Vec3::Y * 200.0
                } else {
                    Vec3::ZERO
                };
                app.world_mut().resource_mut::<PlayerControl>().input = PlayerInput::Fly(velocity);
                let started = Instant::now();
                update_until(&mut app, |_| started.elapsed().as_millis() > 200);
            }
            go_to(&mut app, Screen::Title);
            assert_eq!(notice(&app), None);
        }
        assert!(starts[1].y > starts[0].y + 10.0, "{starts:?}");
        assert!(starts[1].distance(starts[2]) < 0.1, "{starts:?}");
        let worlds = worlds_in(temp.path());
        assert_eq!(worlds.list().unwrap().len(), 1);
    }

    #[test]
    fn playing_alone_is_closed_to_others() {
        let mut app = test_app();
        play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        update_until(&mut app, is_playing);
        assert_eq!(app.world().resource::<LocalServer>().port(), None);
    }

    /// Whether the player closes the game or cancels, and whether or not the world has loaded.
    #[test]
    fn leaving_stops_the_server() {
        let temp = tempfile::tempdir().unwrap();
        let folder = worlds_in(temp.path()).create("Mine", 1, 30.0).unwrap();
        for (loaded, close) in [(false, false), (false, true), (true, false), (true, true)] {
            let mut app = test_app();
            let choice = WorldChoice::Folder(folder.clone());
            play(app.world_mut(), Play::Alone(choice));
            if loaded {
                update_until(&mut app, is_playing);
                let registry = app.world().resource::<Registered>().0.clone();
                assert!(files::open(&folder, &registry).is_err());
            }
            if close {
                app.world_mut().write_message(AppExit::Success);
                app.update();
            } else {
                app.update();
                go_to(&mut app, Screen::Title);
            }
            // Only once the server let go of it.
            let registry = app.world().resource::<Registered>().0.clone();
            files::open(&folder, &registry).unwrap();
            assert_eq!(notice(&app), None);
        }
    }

    /// Has the game's mods, and one that crashes a while after someone joined.
    fn crashing_mods(app: &mut App) {
        nice_voxels_mods::plugin(app);
        app.add_systems(
            Update,
            |mut updates: Local<u32>, players: Query<&Player>| {
                *updates += players.iter().count() as u32;
                assert!(*updates < 20, "crashing on purpose");
            },
        );
    }

    #[test]
    fn a_crash_of_the_server_is_explained() {
        let mut app = test_app();
        app.world_mut().resource_mut::<LocalServerConfig>().0.mods = crashing_mods;
        play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        update_until(&mut app, |app| {
            !app.world().contains_resource::<LocalServer>()
        });
        assert!(is_at_title(&mut app));
        // Unsaved worlds are lost anyway, so it says nothing about that.
        assert_eq!(
            notice(&app),
            Some("The server stopped.\nThe server crashed.")
        );
    }

    #[test]
    fn failing_to_start_is_explained() {
        let temp = tempfile::tempdir().unwrap();
        let folder = worlds_in(temp.path()).create("Mine", 1, 30.0).unwrap();
        std::fs::write(folder.join("world.save"), "nonsense").unwrap();
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let taken = socket.local_addr().unwrap().port();

        let mut app = test_app();
        // Tests have no folder for saved worlds.
        let named = WorldChoice::Named("Mine".into());
        for (how, reason) in [
            (Play::Alone(WorldChoice::Folder(folder)), "can't be loaded"),
            (Play::Alone(named), "no data folder"),
            (Play::Host(WorldChoice::Unsaved, taken), &taken.to_string()),
        ] {
            let notice = why_not(&mut app, how);
            assert!(notice.starts_with("Couldn't start the server"), "{notice}");
            assert!(notice.contains(reason), "{notice}");
            update_until(&mut app, is_at_title);
        }

        play(app.world_mut(), Play::Alone(WorldChoice::Unsaved));
        update_until(&mut app, is_playing);
        assert_eq!(notice(&app), None);
    }
}
