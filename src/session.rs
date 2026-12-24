//! Playing alone, hosting and joining: starts the server if this game runs one, connects to it,
//! and returns to the title screen when the connection ends.
//!
//! Every way of playing uses the same server and client from `nice-voxels-multiplayer`. Playing
//! alone runs the server on its own thread, closed to others.

use bevy::prelude::*;
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, LocalPose, PredictionSystems, SessionEnded},
    link::local_link,
    protocol::{DEFAULT_PORT, PlayerPose},
    server::{ServerConfig, ServerThread, any_address},
};

use crate::{AppSystems, screens::Screen};

pub(super) fn plugin(app: &mut App) {
    app.add_plugins(client::plugin)
        .init_resource::<NewWorld>()
        .init_resource::<Status>()
        .init_resource::<Notice>()
        .configure_sets(Update, PredictionSystems.in_set(AppSystems::Simulate))
        .add_systems(OnEnter(Screen::Title), leave)
        .add_systems(
            Update,
            (
                update_pose
                    .in_set(AppSystems::Simulate)
                    .before(PredictionSystems),
                return_to_title,
            ),
        );
}

/// A way to play.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Play {
    Alone,
    /// Run a server that others can join on this port.
    Host(u16),
    /// Join the server at this address.
    Join(String),
}

/// The server to start for playing alone or hosting.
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
pub struct LocalServer(ServerThread);

impl LocalServer {
    /// The port others can join on, if it's open to them.
    pub fn port(&self) -> Option<u16> {
        self.0.address().map(|a| a.port())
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
    let port = match how {
        Play::Join(address) => {
            client::connect(world, ConnectTo::Address(address));
            return;
        }
        Play::Host(port) => Some(port),
        Play::Alone => None,
    };
    let config = ServerConfig {
        listen: port.map(any_address),
        ..world.resource::<NewWorld>().0
    };
    let (end, server_end) = local_link();
    match ServerThread::start(config, server_end) {
        Ok(server) => {
            world.insert_resource(LocalServer(server));
            client::connect(world, ConnectTo::Local(end));
        }
        Err(error) => {
            let reason = format!("Couldn't start the server: {error}");
            world.write_message(SessionEnded { reason });
        }
    }
}

/// Reads `--host [port]` or `--join <address>` from the command line, to skip the menu.
pub fn requested(args: impl IntoIterator<Item = String>) -> Option<Play> {
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--host" => {
                let port = args.next().and_then(|port| port.parse().ok());
                return Some(Play::Host(port.unwrap_or(DEFAULT_PORT)));
            }
            "--join" => return args.next().map(Play::Join),
            _ => {}
        }
    }
    None
}

/// Disconnects, and stops the server if this game runs it.
fn leave(world: &mut World) {
    client::disconnect(world);
    world.remove_resource::<LocalServer>();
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

/// Uses the same position as aiming does, so the server agrees on what's within reach.
fn update_pose(
    camera: Query<&GlobalTransform, (With<Camera3d>, Changed<GlobalTransform>)>,
    mut pose: ResMut<LocalPose>,
) {
    if let Ok(camera) = camera.single() {
        let (yaw, pitch, _) = camera.rotation().to_euler(EulerRot::YXZ);
        pose.0 = PlayerPose {
            eye: camera.translation(),
            yaw,
            pitch,
        };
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
    use nice_voxels_multiplayer::client::SimWorld;

    use super::*;

    fn playing(app: &mut App) -> bool {
        app.world().contains_resource::<SimWorld>()
    }

    #[test]
    fn host_join_and_quit() {
        let mut host = test_app();
        // Port 0 picks a free one.
        play(host.world_mut(), Play::Host(0));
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

    #[test]
    fn a_taken_port_is_explained() {
        let socket = std::net::UdpSocket::bind("0.0.0.0:0").unwrap();
        let port = socket.local_addr().unwrap().port();
        let mut app = test_app();
        play(app.world_mut(), Play::Host(port));
        update_until(&mut app, |app| app.world().resource::<Notice>().0.is_some());
        let notice = app.world().resource::<Notice>().0.clone().unwrap();
        assert!(notice.starts_with("Couldn't start the server"), "{notice}");
    }

    #[test]
    fn command_line() {
        let read = |args: &str| requested(args.split_whitespace().map(String::from));
        assert_eq!(read(""), None);
        assert_eq!(read("--host"), Some(Play::Host(DEFAULT_PORT)));
        assert_eq!(read("--host 5"), Some(Play::Host(5)));
        assert_eq!(read("--join a:5"), Some(Play::Join("a:5".into())));
    }
}
