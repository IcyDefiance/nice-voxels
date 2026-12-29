//! Clients that are out of date, cheat, send nonsense or disappear.

mod common;

use bevy::{math::DVec3, prelude::*, state::app::StatesPlugin};
use bevy_quinnet::{
    client::{
        ClientConnectionConfiguration, QuinnetClient, QuinnetClientPlugin,
        certificate::CertificateVerificationMode, connection::ClientAddrConfiguration,
    },
    shared::channels::ChannelConfig,
};
use bevy_replicon::shared::{
    backend::{channels::RepliconChannels, connected_client::ConnectedClient},
    protocol::ProtocolHash,
};
use bytes::Bytes;
use common::*;
use nice_voxels_modding::{Material, RegisterExt};
use nice_voxels_multiplayer::{
    link::{LocalEnd, local_link},
    protocol::{
        ActionMessage, Goodbye, Hello, JoinProgress, MAX_SERVER_MESSAGE, MoveMessage, Player,
        PlayerId, PlayerPose, WorldMessage,
    },
    server::{self, EditLimits, ServerConfig, ServerWorld},
};
use nice_voxels_world::{
    CHUNK_VOLUME, Chunk, ChunkDiff, ChunkPos, ChunkSource, EditCommand, EditOp, EditShape,
    MAX_MATERIALS, Voxel,
    player::{PlayerInput, PlayerState},
};
use serde::{Serialize, de::DeserializeOwned};

/// Channel numbers, after those replicon uses itself. `Hello` and `Goodbye` must never move, or
/// older versions can't be told why they are refused.
const HELLO: usize = 1;
const ACTION: usize = 2;
const CLIENT_CHANNELS: usize = 4;
const GOODBYE: usize = 2;
const WORLD: usize = 3;
const SERVER_CHANNELS: usize = 4;

fn send(end: &LocalEnd, channel: usize, message: &impl Serialize) {
    let bytes = postcard::to_stdvec(message).unwrap();
    end.send(channel, bytes.into()).unwrap();
}

/// The messages that arrived on `channel`.
fn receive<T: DeserializeOwned>(end: &mut LocalEnd, channel: usize) -> Vec<T> {
    let mut out = Vec::new();
    while let Ok(Some((c, message))) = end.receive() {
        if c == channel {
            out.push(postcard::from_bytes(&message).unwrap());
        }
    }
    out
}

fn hello(server: &App) -> Hello {
    Hello::new(&GAME, *server.world().resource::<ProtocolHash>())
}

fn update(app: &mut App, times: usize) {
    for _ in 0..times {
        app.update();
    }
}

/// `base:hills` and its fingerprint.
fn generator() -> (String, u64) {
    let registry = registry();
    let generator = registry.default_generator();
    (generator.id().into(), generator.fingerprint())
}

/// Flies for some ticks. The position isn't where that leads.
fn moving(ticks: usize, velocity: Vec3) -> ActionMessage {
    ActionMessage::Move(MoveMessage {
        ticks: vec![PlayerInput::Fly(velocity); ticks],
        yaw: 1.0,
        pitch: 0.5,
        feet: DVec3::ZERO,
        corrections: 0,
    })
}

fn place(at: IVec3) -> EditCommand {
    EditCommand {
        shape: EditShape::Voxel(at),
        op: EditOp::Place(WOOD),
    }
}

#[test]
fn channels_stay_where_they_are() {
    let server = server::build(&closed_config(), []).unwrap();
    let channels = server.world().resource::<RepliconChannels>();
    assert_eq!(channels.client_channels().len(), CLIENT_CHANNELS);
    assert_eq!(channels.server_channels().len(), SERVER_CHANNELS);
}

#[test]
fn other_versions_are_refused() {
    let changes: [(fn(&mut Hello), Goodbye); 5] = [
        (|h| h.protocol += 1, Goodbye::DifferentVersion),
        (|h| h.version = "1.3".into(), Goodbye::DifferentVersion),
        (|h| h.version.clear(), Goodbye::DifferentVersion),
        (|h| h.game = "Other".into(), Goodbye::DifferentGame),
        (
            |h| {
                h.game = "Other".into();
                h.protocol += 1;
            },
            Goodbye::DifferentGame,
        ),
    ];
    let (mut clients, ends): (Vec<_>, Vec<_>) = changes.iter().map(|_| local_link()).unzip();
    let mut server = server::build(&closed_config(), ends).unwrap();
    for (client, (change, _)) in clients.iter().zip(&changes) {
        let mut hello = hello(&server);
        change(&mut hello);
        send(client, HELLO, &hello);
    }
    update(&mut server, 5);
    for (client, (_, goodbye)) in clients.iter_mut().zip(&changes) {
        assert_eq!(receive::<Goodbye>(client, GOODBYE), [*goodbye]);
    }
    let world = server.world_mut();
    assert_eq!(world.query::<&Player>().iter(world).count(), 0);
    run_until("disconnecting", &mut [&mut server], |_| {
        clients.iter_mut().all(|c| c.receive().is_err())
    });
}

#[test]
fn the_player_is_told_why() {
    let (client, fake_server) = local_link();
    let mut app = join_local(client);
    send(&fake_server, GOODBYE, &Goodbye::DifferentVersion);
    let mut reason = None;
    run_until("ending", &mut [&mut app], |apps| {
        reason = ended(apps[0]);
        reason.is_some()
    });
    assert_eq!(reason, Some(Goodbye::DifferentVersion.to_string()));
}

#[test]
fn a_full_server_says_so() {
    let config = ServerConfig {
        max_players: 1,
        ..config()
    };
    let mut server = server::build(&config, []).unwrap();
    let to = address(&server);
    let mut first = join(&to);
    run_until("joining", &mut [&mut server, &mut first], |apps| {
        is_playing(apps[1])
    });
    let mut second = join(&to);
    let mut reason = None;
    run_until(
        "refusing",
        &mut [&mut server, &mut first, &mut second],
        |apps| {
            reason = ended(apps[2]);
            reason.is_some()
        },
    );
    assert_eq!(reason, Some(Goodbye::Full.to_string()));
    assert!(is_playing(&first));
}

#[test]
fn nobody_there() {
    // Nothing listens on this port: it was free a moment ago.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = socket.local_addr().unwrap().to_string();
    drop(socket);
    let mut app = join(&to);
    let mut reason = None;
    run_until("giving up", &mut [&mut app], |apps| {
        reason = ended(apps[0]);
        reason.is_some()
    });
    assert!(reason.unwrap().starts_with("Couldn't connect"));
}

#[test]
fn edits_are_limited() {
    let (mut end, server_end) = local_link();
    let config = ServerConfig {
        edit_limits: EditLimits {
            rate: 0.0,
            burst: 5.0,
            reach: true,
            keep_clear: true,
        },
        ..closed_config()
    };
    let mut server = server::build(&config, [server_end]).unwrap();
    let world = server_world(&server);
    let ground = ivec3(4, terrain().height(0, 0) + 12, 0);
    let edit = |id, at| ActionMessage::Edit {
        id,
        command: place(at),
    };

    // Before joining, nothing works.
    send(&end, ACTION, &edit(0, ground));
    update(&mut server, 3);
    assert_eq!(world.edited_count(), 0);

    send(&end, HELLO, &hello(&server));
    update(&mut server, 3);
    // Too far away, inside the player, and outside the world.
    let inside = ivec3(0, terrain().height(0, 0) + 4, 0);
    for (id, at) in [(1, ground + IVec3::Y * 24), (2, inside), (3, IVec3::MAX)] {
        send(&end, ACTION, &edit(id, at));
    }
    update(&mut server, 3);
    assert_eq!(world.edited_count(), 0);
    // Two of the five allowed are left.
    for id in 4..10 {
        send(&end, ACTION, &edit(id, ground + IVec3::X * (id as i32 - 4)));
    }
    update(&mut server, 3);
    let answers: Vec<(u32, bool)> = receive::<WorldMessage>(&mut end, WORLD)
        .into_iter()
        .filter_map(|m| match m {
            WorldMessage::Edit { id, .. } => Some((id, true)),
            WorldMessage::EditRefused { id } => Some((id, false)),
            _ => None,
        })
        .collect();
    let expected: Vec<_> = (1..10).map(|id| (id, id == 4 || id == 5)).collect();
    assert_eq!(answers, expected);
}

/// Has a material that only generators can use.
fn mods_with_bedrock(app: &mut App) {
    mods(app);
    let mut bedrock = Material::new("test:bedrock", "Bedrock", [20, 20, 20]);
    bedrock.placeable = false;
    app.register_material(bedrock);
}

#[test]
fn some_materials_cant_be_placed() {
    let (mut end, server_end) = local_link();
    let config = ServerConfig {
        mods: mods_with_bedrock,
        ..closed_config()
    };
    let mut server = server::build(&config, [server_end]).unwrap();
    let registry = server.world().resource::<ServerWorld>().registry.clone();
    let bedrock = registry.materials().number("test:bedrock").unwrap();
    let at = ivec3(4, terrain().height(0, 0) + 12, 0);
    let wood = place(at);
    let unplaceable = EditCommand {
        op: EditOp::Place(bedrock),
        ..wood
    };

    send(&end, HELLO, &hello(&server));
    for (id, command) in [(1, unplaceable), (2, wood)] {
        send(&end, ACTION, &ActionMessage::Edit { id, command });
    }
    update(&mut server, 5);
    let answers = receive::<WorldMessage>(&mut end, WORLD);
    assert!(
        matches!(
            answers[1..],
            [
                WorldMessage::EditRefused { id: 1 },
                WorldMessage::Edit { id: 2, .. }
            ]
        ),
        "{answers:?}"
    );
}

#[test]
fn a_refused_edit_is_taken_back() {
    let config = ServerConfig {
        edit_limits: EditLimits::default(),
        ..config()
    };
    let mut server = server::build(&config, []).unwrap();
    let mut app = join(&address(&server));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });
    let at = ivec3(0, terrain().height(0, 0) + 100, 0);
    edit(&mut app, place(at));
    app.update();
    let world = client_world(&app);
    assert_eq!(world.voxel(0, at), WOOD);
    run_until("taking back", &mut [&mut server, &mut app], |_| {
        world.voxel(0, at) != WOOD
    });
    assert_eq!(server_world(&server).edited_count(), 0);
}

/// Random bytes, and real messages with a few bytes changed or cut off.
fn nonsense(random: &mut Random, samples: &[Vec<u8>]) -> Bytes {
    let mut bytes = samples[random.next(samples.len() as i32) as usize].clone();
    match random.next(4) {
        0 => {
            bytes = (0..random.next(200))
                .map(|_| random.next(256) as u8)
                .collect()
        }
        1 => bytes.truncate(random.next(bytes.len() as i32 + 1) as usize),
        _ => {
            for _ in 0..=random.next(4) {
                let i = random.next(bytes.len() as i32) as usize;
                bytes[i] = random.next(256) as u8;
            }
        }
    }
    bytes.into()
}

#[test]
fn nonsense_from_clients_does_no_harm() {
    let (good, good_end) = local_link();
    let mut ends = Vec::new();
    let bad: Vec<LocalEnd> = (0..40)
        .map(|_| {
            let (bad, end) = local_link();
            ends.push(end);
            bad
        })
        .collect();
    let config = ServerConfig {
        max_players: 100,
        edit_limits: EditLimits::default(),
        ..closed_config()
    };
    let mut server = server::build(&config, ends.into_iter().chain([good_end])).unwrap();
    let mut good = join_local(good);
    let hello = hello(&server);
    let command = place(ivec3(0, terrain().height(0, 0), 0));

    let samples = [
        postcard::to_stdvec(&hello).unwrap(),
        postcard::to_stdvec(&ActionMessage::Edit { id: 1, command }).unwrap(),
        postcard::to_stdvec(&JoinProgress { batches: 3 }).unwrap(),
        postcard::to_stdvec(&moving(3, Vec3::X)).unwrap(),
    ];
    let mut random = Random(77);
    for (i, end) in bad.iter().enumerate() {
        // Half of them join properly first.
        if i % 2 == 0 {
            send(end, HELLO, &hello);
        }
    }
    for _ in 0..100 {
        for end in &bad {
            for _ in 0..20 {
                let channel = random.next(CLIENT_CHANNELS as i32) as usize;
                let _ = end.send(channel, nonsense(&mut random, &samples));
            }
        }
        server.update();
        good.update();
    }
    // Channels that don't exist get a client disconnected.
    for (i, mut end) in bad.into_iter().enumerate() {
        let _ = end.send(CLIENT_CHANNELS + i * 1000, Bytes::from_static(b"?"));
        update(&mut server, 2);
        while let Ok(Some(_)) = end.receive() {}
        assert!(end.receive().is_err(), "client {i} is still connected");
    }
    run_until("matching", &mut [&mut server, &mut good], |apps| {
        is_playing(apps[1]) && same_worlds(&server_world(apps[0]), &client_world(apps[1]))
    });
}

/// The same over the network, where `bevy_replicon_quinnet` would panic.
#[test]
fn an_unknown_channel_over_the_network_only_disconnects_the_sender() {
    let mut server = server::build(&config(), []).unwrap();
    let mut good = join(&address(&server));
    let mut bad = App::new();
    bad.add_plugins((MinimalPlugins, StatesPlugin, QuinnetClientPlugin::default()));
    let to = server::address(&server).unwrap();
    let mut quinnet = bad.world_mut().resource_mut::<QuinnetClient>();
    let mut defaultables =
        bevy_quinnet::client::ClientConnectionConfigurationDefaultables::default();
    for _ in 0..30 {
        defaultables
            .send_channels_cfg
            .add(ChannelConfig::default_ordered_reliable());
    }
    quinnet
        .open_connection(ClientConnectionConfiguration {
            addr_config: ClientAddrConfiguration::from_addrs(to, ([0, 0, 0, 0], 0).into()),
            cert_mode: CertificateVerificationMode::SkipVerification,
            defaultables,
        })
        .unwrap();
    let clients = |server: &mut App| {
        let world = server.world_mut();
        world.query::<&ConnectedClient>().iter(world).count()
    };
    run_until(
        "connecting",
        &mut [&mut server, &mut good, &mut bad],
        |apps| {
            let connected = apps[2].world().resource::<QuinnetClient>().is_connected();
            is_playing(apps[1]) && connected && clients(apps[0]) == 2
        },
    );
    let mut quinnet = bad.world_mut().resource_mut::<QuinnetClient>();
    quinnet
        .connection_mut()
        .send_payload_on(29u8, Bytes::from_static(b"?"))
        .unwrap();
    run_until(
        "disconnecting",
        &mut [&mut server, &mut good, &mut bad],
        |apps| clients(apps[0]) == 1,
    );
    // The other client doesn't notice.
    let at = ivec3(0, terrain().height(0, 0) + 10, 0);
    edit(&mut good, place(at));
    run_until("editing", &mut [&mut server, &mut good], |apps| {
        server_world(apps[0]).voxel(0, at) == WOOD
    });
}

/// What a server sends on replicon's two channels while players join, move and leave.
fn record_replication() -> [Vec<Vec<u8>>; 2] {
    let (mut watcher, end) = local_link();
    let mut ends = vec![end];
    let mut others = Vec::new();
    for _ in 0..3 {
        let (other, end) = local_link();
        ends.push(end);
        others.push(other);
    }
    let mut server = server::build(&closed_config(), ends).unwrap();
    let hello = hello(&server);
    send(&watcher, HELLO, &hello);
    update(&mut server, 3);
    for other in others {
        send(&other, HELLO, &hello);
        update(&mut server, 3);
        for i in 0..5 {
            send(&other, ACTION, &moving(3, Vec3::X * (i + 1) as f32));
            update(&mut server, 3);
        }
    }
    update(&mut server, 5);
    let mut out = [Vec::new(), Vec::new()];
    while let Ok(Some((channel, message))) = watcher.receive() {
        if let Some(out) = out.get_mut(channel) {
            out.push(message.to_vec());
        }
    }
    let counts = out.each_ref().map(Vec::len);
    assert!(counts[0] >= 4 && counts[1] >= 4, "{counts:?}");
    out
}

/// A client must survive a bad server too.
#[test]
fn nonsense_from_a_server_does_no_harm() {
    let (generator, fingerprint) = generator();
    let start = WorldMessage::Start {
        player: PlayerId(0),
        seed: 1,
        relief: 30.0,
        generator: generator.clone(),
        fingerprint,
        materials: registry().materials().fingerprint(),
        start: PlayerPose::default(),
        flying: true,
        chunks: 1,
        next_edit: 0,
    };
    let edit = WorldMessage::Edit {
        number: 0,
        by: PlayerId(1),
        id: 0,
        command: place(IVec3::ZERO),
    };
    let correction = WorldMessage::Correction {
        ticks: 0,
        state: PlayerState::default(),
    };
    let world = {
        let mut server = server::build(&closed_config(), []).unwrap();
        prepare(&mut server, 1, 5, 10);
        server_world(&server)
    };
    let (pos, chunk) = &world.edited_full_detail()[0];
    let chunks = WorldMessage::Chunks(vec![(*pos, world.diff(*pos, chunk))]);
    let own: Vec<Vec<u8>> = [&start, &edit, &chunks, &correction]
        .map(|m| postcard::to_stdvec(m).unwrap())
        .into();
    let recorded = record_replication();
    let samples = [&recorded[0], &recorded[1], &own, &own];
    let mut random = Random(5);
    for round in 0..300 {
        let (client, end) = local_link();
        let mut app = join_local(client);
        app.update();
        // Get to different stages before the nonsense starts.
        for sample in [&start, &chunks].into_iter().take(round % 3) {
            send(&end, WORLD, sample);
            update(&mut app, 2);
        }
        for _ in 0..30 {
            let channel = random.next(SERVER_CHANNELS as i32) as usize;
            let _ = end.send(channel, nonsense(&mut random, samples[channel]));
            app.update();
        }
    }
    // Worlds that make no sense, and gaps in the edits, end the session.
    let materials = registry().materials().fingerprint();
    let bad_start = |relief, chunks| WorldMessage::Start {
        player: PlayerId(0),
        seed: 1,
        relief,
        generator: generator.clone(),
        fingerprint,
        materials,
        start: PlayerPose::default(),
        flying: true,
        chunks,
        next_edit: 1,
    };
    for messages in [
        vec![bad_start(f32::NAN, 0)],
        vec![bad_start(-1.0, 0)],
        vec![bad_start(30.0, u32::MAX)],
        vec![bad_start(30.0, 0), chunks.clone()],
        vec![bad_start(30.0, 0), edit.clone()],
        vec![edit],
    ] {
        let (client, end) = local_link();
        let mut app = join_local(client);
        for message in &messages {
            send(&end, WORLD, message);
        }
        run_until("ending", &mut [&mut app], |apps| ended(apps[0]).is_some());
    }
}

/// The server's game and version are right, but its terrain or materials aren't.
#[test]
fn other_terrain_or_materials_end_the_session() {
    let (id, fingerprint) = generator();
    let materials = registry().materials().fingerprint();
    for (id, fingerprint, materials) in [
        (id.clone(), fingerprint ^ 1, materials),
        ("my_mod:islands".into(), fingerprint, materials),
        (id, fingerprint, materials ^ 1),
    ] {
        let (client, end) = local_link();
        let mut app = join_local(client);
        let start = WorldMessage::Start {
            player: PlayerId(0),
            seed: 1,
            relief: 30.0,
            generator: id,
            fingerprint,
            materials,
            start: PlayerPose::default(),
            flying: true,
            chunks: 0,
            next_edit: 0,
        };
        send(&end, WORLD, &start);
        run_until("ending", &mut [&mut app], |apps| ended(apps[0]).is_some());
        let reason = Goodbye::DifferentVersion.to_string();
        assert_eq!(ended(&app), Some(reason));
    }
}

/// A chunk with a material that doesn't exist ends the session as soon as it arrives.
#[test]
fn unknown_materials_end_the_session() {
    let (client, end) = local_link();
    let mut app = join_local(client);
    let (generator, fingerprint) = generator();
    let start = WorldMessage::Start {
        player: PlayerId(0),
        seed: 1,
        relief: 30.0,
        generator,
        fingerprint,
        materials: registry().materials().fingerprint(),
        start: PlayerPose::default(),
        flying: true,
        // One more than arrives.
        chunks: 2,
        next_edit: 0,
    };
    let unknown = Voxel::from_number(MAX_MATERIALS as u16);
    let diff = ChunkDiff::between(&Chunk::AIR, &Chunk::Uniform(unknown));

    send(&end, WORLD, &start);
    send(
        &end,
        WORLD,
        &WorldMessage::Chunks(vec![(ChunkPos::ZERO, diff)]),
    );
    run_until("ending", &mut [&mut app], |apps| ended(apps[0]).is_some());

    let reason = "Disconnected: the server sent an impossible chunk.";
    assert_eq!(ended(&app).as_deref(), Some(reason));
}

/// The chunk with the most to send still fits: every voxel is different from its neighbour, with the
/// highest numbers.
#[test]
fn any_chunk_fits_in_a_message() {
    let high = MAX_MATERIALS as u16;
    let voxels: Vec<Voxel> = (0..CHUNK_VOLUME)
        .map(|i| Voxel::from_number(high - (i % 2) as u16))
        .collect();
    let diff = ChunkDiff::between(&Chunk::AIR, &Chunk::from_dense(&voxels));
    let message = WorldMessage::Chunks(vec![(ChunkPos(IVec3::MIN), diff)]);
    let bytes = postcard::to_stdvec(&message).unwrap().len();
    assert!(bytes + 1024 < MAX_SERVER_MESSAGE, "{bytes}");
}

/// The client's process disappears without saying anything.
#[test]
fn a_silent_client_is_removed() {
    let mut server = server::build(&config(), []).unwrap();
    let mut app = join(&address(&server));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });
    drop(app);
    run_until("removing", &mut [&mut server], |apps| {
        let world = apps[0].world_mut();
        world.query::<&Player>().iter(world).count() == 0
    });
}

/// A refused client can't stay by saying hello again and again.
#[test]
fn refused_clients_have_to_leave() {
    let (mut end, server_end) = local_link();
    let mut server = server::build(&closed_config(), [server_end]).unwrap();
    let wrong = Hello {
        version: "another".into(),
        ..hello(&server)
    };
    let mut goodbyes = 0;
    run_until("leaving", &mut [&mut server], |_| {
        goodbyes += receive::<Goodbye>(&mut end, GOODBYE).len();
        let again = postcard::to_stdvec(&wrong).unwrap();
        end.send(HELLO, again.into()).is_err()
    });
    assert_eq!(goodbyes, 1);
}

/// Edit numbers that run out must not crash the client either.
#[test]
fn the_highest_edit_number_does_no_harm() {
    let (client, end) = local_link();
    let mut app = join_local(client);
    let (generator, fingerprint) = generator();
    send(
        &end,
        WORLD,
        &WorldMessage::Start {
            player: PlayerId(0),
            seed: 1,
            relief: 30.0,
            generator,
            fingerprint,
            materials: registry().materials().fingerprint(),
            start: PlayerPose::default(),
            flying: true,
            chunks: 0,
            next_edit: u64::MAX,
        },
    );
    for number in [u64::MAX, 0] {
        send(
            &end,
            WORLD,
            &WorldMessage::Edit {
                number,
                by: PlayerId(1),
                id: 0,
                command: place(ivec3(number as i32, 100, 0)),
            },
        );
    }
    run_until("playing", &mut [&mut app], |apps| is_playing(apps[0]));
    assert_eq!(ended(&app), None);
}
