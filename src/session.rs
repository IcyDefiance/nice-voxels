//! Playing alone, hosting and joining: starts the server if this game runs one, connects to it,
//! and returns to the title screen when the connection ends.
//!
//! Every way of playing uses the same server and client from `nice-voxels-multiplayer`. Playing
//! alone runs the server on its own thread, closed to others. That server also saves the world.

use std::path::PathBuf;

use bevy::prelude::*;
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, LocalPose, PredictionSystems, SessionEnded},
    link::{LocalEnd, local_link},
    protocol::{DEFAULT_PORT, PlayerPose},
    save::worlds::Worlds,
    server::{ServerConfig, ServerThread, any_address},
};

use crate::{AppSystems, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(client::plugin)
        .init_resource::<NewWorld>()
        .init_resource::<SavedWorlds>()
        .init_resource::<Status>()
        .init_resource::<Notice>()
        .configure_sets(Update, PredictionSystems.in_set(AppSystems::Simulate))
        .add_systems(OnEnter(Screen::Title), leave)
        .add_systems(
            Update,
            (
                update_pose
                    .run_if(in_state(Screen::Gameplay))
                    .in_set(AppSystems::Simulate)
                    .before(PredictionSystems),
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
    /// The one [`NewWorld`] describes, gone afterwards.
    #[cfg_attr(not(any(test, feature = "benchmark")), expect(dead_code))]
    Unsaved,
    /// The saved world in this folder.
    Folder(PathBuf),
    /// The saved world with this name, made if there is none.
    Named(String),
}

/// Where this computer's worlds are saved, if it has a place for them.
#[derive(Resource)]
pub struct SavedWorlds(pub Option<Worlds>);

impl Default for SavedWorlds {
    fn default() -> Self {
        // Tests must stay away from the player's worlds.
        Self(if cfg!(test) {
            None
        } else {
            Worlds::default_root()
        })
    }
}

impl SavedWorlds {
    pub fn get(&self) -> Result<&Worlds, String> {
        let missing = || "This computer has no data folder to save worlds in".into();
        self.0.as_ref().ok_or_else(missing)
    }
}

/// How the servers for playing alone and hosting are set up.
#[derive(Resource, Default)]
pub struct NewWorld(pub ServerConfig);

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
        let problem = problem.map(|p| format!("The world isn't being saved: {p}"));
        problem.or_else(|| self.thread.notice())
    }
}

/// Goes to the loading screen and connects. If that fails, [`return_to_title`] says why.
pub fn play(world: &mut World, how: Play) {
    world.resource_mut::<Notice>().0 = None;
    let status = match &how {
        Play::Join(address) => format!("Connecting to {address}..."),
        _ => "Loading...".into(),
    };
    world.resource_mut::<Status>().0 = status;
    world
        .resource_mut::<NextState<Screen>>()
        .set(Screen::Loading);
    let (choice, port) = match how {
        Play::Join(address) => {
            client::connect(world, ConnectTo::Address(address));
            return;
        }
        Play::Host(choice, port) => (choice, Some(port)),
        Play::Alone(choice) => (choice, None),
    };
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
            Some(worlds.find_or_create(&name, None, None)?)
        }
    };
    let config = ServerConfig {
        listen: port.map(any_address),
        saved_world,
        ..world.resource::<NewWorld>().0.clone()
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

/// Reads `--host [port]`, `--world <name>` or `--join <address>` from the command line, to skip the
/// menu. `--world` alone plays alone, and with `--host` it chooses the world.
pub fn requested(args: impl IntoIterator<Item = String>) -> Option<Play> {
    let mut args = args.into_iter().peekable();
    let (mut port, mut name) = (None, None);
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--host" => {
                let given = args.peek().and_then(|port| port.parse().ok());
                if given.is_some() {
                    args.next();
                }
                port = Some(given.unwrap_or(DEFAULT_PORT));
            }
            "--world" => name = args.next(),
            "--join" => return args.next().map(Play::Join),
            _ => {}
        }
    }
    if port.is_none() && name.is_none() {
        return None;
    }
    let choice = WorldChoice::Named(name.unwrap_or_else(|| "default".into()));
    Some(match port {
        Some(port) => Play::Host(choice, port),
        None => Play::Alone(choice),
    })
}

/// Disconnects, and stops the server if this game runs it. The title screen says if that went wrong.
fn leave(world: &mut World) {
    client::disconnect(world);
    if let Some(server) = world.remove_resource::<LocalServer>()
        && let Err(error) = server.thread.stop()
    {
        let mut notice = world.resource_mut::<Notice>();
        let before = notice.0.take().map(|n| n + "\n").unwrap_or_default();
        notice.0 = Some(format!(
            "{before}The last changes to the world weren't saved: {error}"
        ));
    }
}

/// Closing the window saves too, and waits for it.
fn stop_server_on_exit(world: &mut World) {
    if let Some(server) = world.remove_resource::<LocalServer>()
        && let Err(error) = server.thread.stop()
    {
        error!("The last changes to the world weren't saved: {error}");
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

/// Uses the same position as aiming does, so the server agrees on what's within reach. Only while
/// playing: the camera is elsewhere on the title screen, and the owner's place is saved.
fn update_pose(camera: Query<&GlobalTransform, With<Camera3d>>, mut pose: ResMut<LocalPose>) {
    if let Ok(camera) = camera.single() {
        let (yaw, pitch, _) = camera.rotation().to_euler(EulerRot::YXZ);
        pose.0 = Some(PlayerPose {
            eye: camera.translation(),
            yaw,
            pitch,
        });
    }
}

/// Runs a real server and connects to it, for tests of anything that needs a world.
#[cfg(test)]
pub fn test_app() -> App {
    use bevy::state::app::StatesPlugin;
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin))
        .init_state::<Screen>()
        .configure_sets(
            Update,
            (AppSystems::RecordInput, AppSystems::Simulate).chain(),
        )
        .add_plugins(plugin);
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
    use nice_voxels_multiplayer::client::{SimWorld, WorldSettings};

    use super::*;

    fn playing(app: &mut App) -> bool {
        app.world().contains_resource::<SimWorld>()
    }

    #[test]
    fn host_join_and_quit() {
        let mut host = test_app();
        // Port 0 picks a free one.
        play(host.world_mut(), Play::Host(WorldChoice::Unsaved, 0));
        update_until(&mut host, playing);
        let port = host.world().resource::<LocalServer>().port().unwrap();
        let mut guest = test_app();
        play(guest.world_mut(), Play::Join(format!("127.0.0.1:{port}")));
        update_until(&mut guest, playing);

        // The host quits to the title screen, which ends it for the guest too.
        host.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Title);
        host.update();
        assert!(!playing(&mut host));
        assert!(!host.world().contains_resource::<LocalServer>());
        update_until(&mut guest, |app| {
            *app.world().resource::<State<Screen>>() == Screen::Title
        });
        let notice = guest.world().resource::<Notice>().0.as_deref();
        assert_eq!(notice, Some("The server was closed."));
        assert_eq!(host.world().resource::<Notice>().0, None);
    }

    fn quit(app: &mut App) {
        app.world_mut()
            .resource_mut::<NextState<Screen>>()
            .set(Screen::Title);
        app.update();
    }

    /// The player returns to where they were, and never to where the title screen's camera is.
    #[test]
    fn a_saved_world_can_be_played_again() {
        let temp = tempfile::tempdir().unwrap();
        let mut app = test_app();
        app.insert_resource(SavedWorlds(Some(Worlds::new(temp.path()))));
        let place = Transform::from_xyz(3.0, 90.0, -5.0);
        let camera = app
            .world_mut()
            .spawn((Camera3d::default(), GlobalTransform::from(place)))
            .id();
        let mut starts = Vec::new();
        for round in 0..3 {
            let choice = WorldChoice::Named("Mine".into());
            play(app.world_mut(), Play::Alone(choice));
            update_until(&mut app, playing);
            starts.push(app.world().resource::<WorldSettings>().start);
            // The second time, the player leaves before the world is shown.
            if round != 1 {
                app.world_mut()
                    .resource_mut::<NextState<Screen>>()
                    .set(Screen::Gameplay);
                let started = std::time::Instant::now();
                update_until(&mut app, |_| started.elapsed().as_millis() > 200);
            }
            quit(&mut app);
            assert_eq!(app.world().resource::<Notice>().0, None);
            *app.world_mut().get_mut::<GlobalTransform>(camera).unwrap() = default();
        }
        let starts: Vec<_> = starts.iter().map(|s| s.map(|pose| pose.eye)).collect();
        let place = Some(place.translation);
        assert_eq!(starts, [None, place, place]);
        let worlds = Worlds::new(temp.path());
        assert_eq!(worlds.list().unwrap().len(), 1);
    }

    #[test]
    fn closing_the_game_stops_the_server() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Worlds::new(temp.path()).create("Mine", 1, 30.0).unwrap();
        let mut app = test_app();
        let choice = WorldChoice::Folder(folder.clone());
        play(app.world_mut(), Play::Alone(choice));
        update_until(&mut app, playing);
        assert!(nice_voxels_multiplayer::save::files::open(&folder).is_err());
        app.world_mut().write_message(AppExit::Success);
        app.update();
        // Only once the server let go of it.
        nice_voxels_multiplayer::save::files::open(&folder).unwrap();
    }

    #[test]
    fn a_damaged_world_is_explained() {
        let temp = tempfile::tempdir().unwrap();
        let folder = Worlds::new(temp.path()).create("Mine", 1, 30.0).unwrap();
        std::fs::write(folder.join("world.save"), "nonsense").unwrap();
        let mut app = test_app();
        play(app.world_mut(), Play::Alone(WorldChoice::Folder(folder)));
        update_until(&mut app, |app| app.world().resource::<Notice>().0.is_some());
        let notice = app.world().resource::<Notice>().0.clone().unwrap();
        assert!(notice.contains("can't be loaded"), "{notice}");
        assert!(!app.world().contains_resource::<LocalServer>());
    }

    #[test]
    fn a_taken_port_is_explained() {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let mut app = test_app();
        play(app.world_mut(), Play::Host(WorldChoice::Unsaved, port));
        update_until(&mut app, |app| app.world().resource::<Notice>().0.is_some());
        let notice = app.world().resource::<Notice>().0.clone().unwrap();
        assert!(notice.starts_with("Couldn't start the server"), "{notice}");
    }

    #[test]
    fn command_line() {
        let read = |args: &str| requested(args.split_whitespace().map(String::from));
        assert_eq!(read(""), None);
        let named = |name: &str| WorldChoice::Named(name.into());
        assert_eq!(
            read("--host"),
            Some(Play::Host(named("default"), DEFAULT_PORT))
        );
        assert_eq!(read("--host 5"), Some(Play::Host(named("default"), 5)));
        for args in ["--host --world a", "--world a --host"] {
            assert_eq!(read(args), Some(Play::Host(named("a"), DEFAULT_PORT)));
        }
        assert_eq!(read("--world a --host 5"), Some(Play::Host(named("a"), 5)));
        assert_eq!(read("--world a"), Some(Play::Alone(named("a"))));
        assert_eq!(read("--join a:5"), Some(Play::Join("a:5".into())));
    }
}
