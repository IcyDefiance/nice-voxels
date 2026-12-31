//! Mods with messages and components of their own.

mod common;
#[path = "common/lamps.rs"]
mod lamps;

use std::collections::HashSet;

use bevy::{prelude::*, state::app::StatesPlugin};
use bevy_replicon::shared::message::registry::RemoteMessageRegistry;
use common::*;
use lamps::{Builder, Glow, Lamp, LampChanged, LampRequest, REQUESTS, Switched};
use nice_voxels_multiplayer::{
    client::{self, ConnectTo, LocalPlayer},
    link::local_link,
    mods::{FromClient, NetworkExt, SendTargets, ServerState, ToClients},
    protocol::{Goodbye, Hello, Player, PlayerId},
    server::{self, ServerConfig},
};
use serde::{Deserialize, Serialize};

fn with_lamps(app: &mut App) {
    app.add_plugins((lamps::plugin, mods));
}

fn lamp_config() -> ServerConfig {
    ServerConfig {
        mods: with_lamps,
        ..config()
    }
}

/// What a client or the server knows about a lamp.
#[derive(Debug, PartialEq)]
struct LampState {
    glow: Option<Glow>,
    switched: u32,
    /// Whoever built it, if that player is there.
    builder: Option<PlayerId>,
}

fn lamp(app: &mut App, id: u32) -> Option<LampState> {
    let world = app.world_mut();
    let mut lamps = world.query::<(&Lamp, &Switched, &Builder, Option<&Glow>)>();
    let found = lamps.iter(world).find(|(lamp, ..)| lamp.0 == id);
    let (_, switched, builder, glow) = found?;
    Some(LampState {
        glow: glow.copied(),
        switched: switched.0,
        builder: world.get::<Player>(builder.0).map(|player| player.0),
    })
}

fn request(client: &mut App, request: LampRequest) {
    client.world_mut().write_message(request);
}

/// Every message of a type that the app got since this was called last.
fn drain<M: Message>(app: &mut App) -> Vec<M> {
    let mut messages = app.world_mut().resource_mut::<Messages<M>>();
    messages.drain().collect()
}

#[test]
fn everyone_sees_what_mods_do() {
    let mut server = server::build(&lamp_config(), []).unwrap();
    let to = address(&server);
    let mut one = join_with(&to, with_lamps);
    let mut two = join_with(&to, with_lamps);
    run_until("joining", &mut [&mut server, &mut one, &mut two], |apps| {
        is_playing(apps[1]) && is_playing(apps[2])
    });
    let by = one.world().resource::<LocalPlayer>().0;

    let state = |glow: Option<f32>, switched| {
        Some(LampState {
            glow: glow.map(Glow),
            switched,
            builder: Some(by),
        })
    };
    for (what, expected) in [
        (LampRequest::Build(3), state(None, 0)),
        (LampRequest::Switch(3), state(Some(0.5), 1)),
        (LampRequest::Switch(3), state(None, 2)),
        (LampRequest::Switch(3), state(Some(0.5), 3)),
        (LampRequest::Break(3), None),
    ] {
        request(&mut one, what);
        let mut told = [false; 2];
        run_until("changing", &mut [&mut server, &mut one, &mut two], |apps| {
            for (i, told) in told.iter_mut().enumerate() {
                let client = &mut apps[i + 1];
                for change in drain::<LampChanged>(client) {
                    assert_eq!(change, LampChanged { lamp: 3, by });
                    // Whether it's there is known by the time the message arrives.
                    assert_eq!(lamp(client, 3).is_some(), expected.is_some());
                    *told = true;
                }
            }
            told == [true; 2] && apps.iter_mut().all(|app| lamp(app, 3) == expected)
        });
    }
}

/// The game adds its mods before the client, and tests the other way round.
#[test]
fn mods_can_come_before_the_client() {
    let (end, server_end) = local_link();
    let mut server = server::build(&lamp_config(), [server_end]).unwrap();
    let mut app = App::new();
    app.add_plugins((MinimalPlugins, StatesPlugin, with_lamps, client::plugin));
    app.finish();
    app.cleanup();
    client::connect(app.world_mut(), ConnectTo::Local(end));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });

    for app in [&server, &app] {
        let registry = app.world().get_resource::<RemoteMessageRegistry>();
        let registry = registry.expect("replicon keeps it");
        assert_eq!(registry.client_message_channel::<Hello>(), Some(HELLO));
        assert_eq!(registry.server_message_channel::<Goodbye>(), Some(GOODBYE));
    }
}

#[test]
fn clients_need_the_same_messages() {
    let mut server = server::build(&lamp_config(), []).unwrap();
    let mut app = join(&address(&server));
    let reason = run_until_ended(&mut [&mut server, &mut app]);
    assert_eq!(reason, Goodbye::DifferentVersion.to_string());
}

#[test]
fn nothing_is_left_after_a_session() {
    let (mut server, mut app) = server_and_client(&ServerConfig {
        listen: None,
        ..lamp_config()
    });
    request(&mut app, LampRequest::Build(1));
    run_until("building", &mut [&mut server, &mut app], |apps| {
        lamp(apps[1], 1).is_some()
    });
    app.world_mut().write_message(LampChanged {
        lamp: 1,
        by: PlayerId(0),
    });

    client::disconnect(app.world_mut());
    assert_eq!(lamp(&mut app, 1), None);
    assert!(drain::<LampChanged>(&mut app).is_empty());

    // Another session starts from nothing.
    let (end, server_end) = local_link();
    let config = ServerConfig {
        listen: None,
        ..lamp_config()
    };
    let mut server = server::build(&config, [server_end]).unwrap();
    client::connect(app.world_mut(), ConnectTo::Local(end));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });
    assert_eq!(lamp(&mut app, 1), None);
    request(&mut app, LampRequest::Build(2));
    run_until("building", &mut [&mut server, &mut app], |apps| {
        lamp(apps[1], 2).is_some()
    });
}

/// Both before joining and too often.
#[test]
fn the_server_drops_what_clients_may_not_send() {
    let (client, server_end) = local_link();
    let config = ServerConfig {
        listen: None,
        ..lamp_config()
    };
    let mut server = server::build(&config, [server_end]).unwrap();
    let registry = server.world().resource::<RemoteMessageRegistry>();
    let channel = registry.client_message_channel::<LampRequest>().unwrap();
    let build = |id| {
        let message = postcard::to_stdvec(&LampRequest::Build(id)).unwrap();
        client.send(channel, message.into()).unwrap();
    };

    build(0);
    update_all(&mut [&mut server]);
    let protocol = *server.world().resource();
    let hello = postcard::to_stdvec(&Hello::new(&GAME, protocol)).unwrap();
    client.send(HELLO, hello.into()).unwrap();
    for _ in 0..3 {
        server.update();
    }
    assert_eq!(lamp(&mut server, 0), None);

    // Few enough to be read in a single update.
    (1..=200).for_each(build);
    for _ in 0..3 {
        server.update();
    }
    let world = server.world_mut();
    let lamps = world.query::<&Lamp>().iter(world).count();
    // On a very slow computer, a few more are allowed by the end.
    assert!((REQUESTS as usize..150).contains(&lamps), "{lamps}");
}

#[test]
#[should_panic(expected = "`LampRequest` is registered too late")]
fn registering_ends() {
    let mut app = client_app_with(with_lamps);
    app.register_client_message::<LampRequest>(1);
}

/// One of many types of messages.
#[derive(Message, Clone, Copy, Serialize, Deserialize)]
struct Numbered<const A: usize, const B: usize>;

/// The answer to a [`Numbered`].
#[derive(Message, Clone, Copy, Serialize, Deserialize)]
struct Answer<const A: usize, const B: usize>;

/// The numbers of each [`Answer`] that a client got.
#[derive(Resource, Default)]
struct Answered(HashSet<(usize, usize)>);

/// Registers both types for each A and B. A client asks once it joined, and the server answers.
macro_rules! numbered {
    ($app:ident, [$($a:literal)*], $b:tt) => { $(numbered!(@ $app, $a, $b);)* };
    (@ $app:ident, $a:literal, [$($b:literal)*]) => { $(
        $app.register_client_message::<Numbered<$a, $b>>(10)
            .register_server_message::<Answer<$a, $b>>()
            .add_systems(Update, (
                ask::<$a, $b>.run_if(resource_added::<LocalPlayer>),
                answer::<$a, $b>.run_if(in_state(ServerState::Running)),
                count::<$a, $b>,
            ));
    )* };
}

fn ask<const A: usize, const B: usize>(mut requests: MessageWriter<Numbered<A, B>>) {
    requests.write(Numbered);
}

fn answer<const A: usize, const B: usize>(
    mut requests: MessageReader<FromClient<Numbered<A, B>>>,
    mut answers: MessageWriter<ToClients<Answer<A, B>>>,
) {
    answers.write_batch(requests.read().map(|request| ToClients {
        targets: SendTargets::Single(request.client_id),
        message: Answer,
    }));
}

fn count<const A: usize, const B: usize>(
    mut answers: MessageReader<Answer<A, B>>,
    mut answered: ResMut<Answered>,
) {
    if answers.read().count() > 0 {
        answered.0.insert((A, B));
    }
}

/// QUIC only allows 100 channels unless told otherwise, and those after that never send anything.
#[test]
fn many_messages_work_over_the_network() {
    fn many(app: &mut App) {
        app.init_resource::<Answered>();
        numbered!(app, [0 1 2 3 4 5 6 7 8 9 10 11], [0 1 2 3 4 5 6 7 8 9]);
        mods(app);
    }
    let config = ServerConfig {
        mods: many,
        ..config()
    };
    let mut server = server::build(&config, []).unwrap();
    let mut app = join_with(&address(&server), many);

    run_until("answering", &mut [&mut server, &mut app], |apps| {
        apps[1].world().resource::<Answered>().0.len() == 120
    });
}
