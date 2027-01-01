//! Clients that are out of date, cheat, send nonsense or disappear, and servers that do.

mod common;
#[path = "common/lamps.rs"]
mod lamps;

use bevy::{math::DVec3, prelude::*, state::app::StatesPlugin};
use bevy_quinnet::{
    client::{
        ClientConnectionConfiguration, QuinnetClient, QuinnetClientPlugin,
        certificate::CertificateVerificationMode, connection::ClientAddrConfiguration,
    },
    server::QuinnetServer,
    shared::channels::ChannelConfig,
};
use bevy_replicon::shared::{
    backend::{channels::RepliconChannels, connected_client::NetworkId},
    protocol::ProtocolHash,
};
use bytes::Bytes;
use common::*;
use lamps::{LampChanged, LampRequest};
use nice_voxels_modding::{Material, MaterialId, RegisterExt};
use nice_voxels_multiplayer::{
    client::{self, ConnectTo},
    link::{LocalEnd, local_link},
    protocol::{
        ActionMessage, Goodbye, Hello, JoinProgress, MAX_CLIENT_MESSAGE, MAX_EDITED_CHUNKS,
        MAX_SERVER_MESSAGE, MoveMessage, PlayerId, PlayerPose, WorldMessage,
    },
    server::{self, EditLimits, ServerConfig, ServerWorld},
};
use nice_voxels_world::{
    CHUNK_VOLUME, Chunk, ChunkDiff, ChunkPos, ChunkSource, EditCommand, EditOp, MAX_MATERIALS,
    Voxel,
    player::{PlayerInput, PlayerState},
};
use serde::{Serialize, de::DeserializeOwned};

const CLIENT_CHANNELS: usize = 4;
const SERVER_CHANNELS: usize = 4;
/// Replicon's channel for changes of components, and the client's for confirming them.
const MUTATIONS: usize = 1;
const CONFIRMATIONS: usize = 0;
/// The first channel of a mod, in each direction.
const LAMP_REQUEST: usize = CLIENT_CHANNELS;
const LAMP_CHANGED: usize = SERVER_CHANNELS;

/// Has a mod with messages and components of its own.
fn mods_with_lamps(app: &mut App) {
    app.add_plugins((mods, lamps::plugin));
}

fn lamp_config() -> ServerConfig {
    ServerConfig {
        mods: mods_with_lamps,
        ..closed_config()
    }
}

/// A client with lamps that joins through a link in this process.
fn join_with_lamps(end: LocalEnd) -> App {
    let mut app = client_app_with(mods_with_lamps);
    client::connect(app.world_mut(), ConnectTo::Local(end));
    app
}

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
    assert!(poses(&mut server).is_empty());

    run_until("disconnecting", &mut [&mut server], |_| {
        clients.iter_mut().all(|c| c.receive().is_err())
    });
}

#[test]
fn the_player_is_told_why() {
    let (client, fake_server) = local_link();
    let mut app = join_local(client);
    send(&fake_server, GOODBYE, &Goodbye::DifferentVersion);
    let reason = run_until_ended(&mut [&mut app]);
    assert_eq!(reason, Goodbye::DifferentVersion.to_string());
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
    let reason = run_until_ended(&mut [&mut server, &mut first, &mut second]);
    assert_eq!(reason, Goodbye::Full.to_string());
    assert!(is_playing(&first));
}

#[test]
fn nobody_there() {
    // Nothing listens on this port: it was free a moment ago.
    let socket = std::net::UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = socket.local_addr().unwrap().to_string();
    drop(socket);
    let mut app = join(&to);
    let reason = run_until_ended(&mut [&mut app]);
    assert!(reason.starts_with("Couldn't connect"), "{reason}");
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
            ..default()
        },
        ..closed_config()
    };
    let mut server = server::build(&config, [server_end]).unwrap();
    let world = server_world(&server);
    let ground = ivec3(4, terrain().height(0, 0) + 12, 0);
    let edit = |id, at| ActionMessage::Edit {
        id,
        command: wood_at(at),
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

/// Otherwise it would get so large that nobody could join it any more.
#[test]
fn a_full_world_only_changes_where_it_was_edited() {
    let config = ServerConfig {
        edit_limits: EditLimits {
            chunks: 2,
            ..EditLimits::NONE
        },
        ..closed_config()
    };
    let (mut end, server_end) = local_link();
    let mut server = server::build(&config, [server_end]).unwrap();
    send(&end, HELLO, &hello(&server));
    let sky = |chunk: i32, x: i32| wood_at(ivec3(chunk * 62 + x, 1000, 0));
    let remove = EditCommand {
        op: EditOp::Remove,
        ..sky(0, 1)
    };
    let edits = [
        sky(0, 1),
        sky(1, 1),
        sky(2, 1),
        sky(1, 2),
        remove,
        sky(3, 1),
    ];
    for (id, command) in (0..).zip(edits) {
        send(&end, ACTION, &ActionMessage::Edit { id, command });
    }
    update(&mut server, 5);
    let refused: Vec<u32> = receive::<WorldMessage>(&mut end, WORLD)
        .into_iter()
        .filter_map(|message| match message {
            WorldMessage::EditRefused { id } => Some(id),
            _ => None,
        })
        .collect();
    assert_eq!(refused, [2, 5]);
    assert_eq!(server_world(&server).edited_full_detail().len(), 2);
}

const BEDROCK: MaterialId = MaterialId::new("test:bedrock");

/// Has a material that only generators can use.
fn mods_with_bedrock(app: &mut App) {
    mods(app);
    let mut bedrock = Material::new(BEDROCK, "Bedrock", [20, 20, 20]);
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
    let bedrock = registry.materials().number(BEDROCK).unwrap();
    let at = ivec3(4, terrain().height(0, 0) + 12, 0);
    let wood = wood_at(at);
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
        ..closed_config()
    };
    let (mut server, mut app) = server_and_client(&config);
    let at = ivec3(0, terrain().height(0, 0) + 100, 0);
    edit(&mut app, wood_at(at));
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
    let (bad, ends): (Vec<_>, Vec<_>) = (0..40).map(|_| local_link()).unzip();
    let config = ServerConfig {
        max_players: 100,
        edit_limits: EditLimits::default(),
        ..lamp_config()
    };
    let mut server = server::build(&config, ends.into_iter().chain([good_end])).unwrap();
    let mut good = join_with_lamps(good);
    let hello = hello(&server);
    let mut samples = vec![
        postcard::to_stdvec(&hello).unwrap(),
        postcard::to_stdvec(&JoinProgress { batches: 3 }).unwrap(),
        postcard::to_stdvec(&moving(3, Vec3::X)).unwrap(),
        postcard::to_stdvec(&LampRequest::Build(1)).unwrap(),
        postcard::to_stdvec(&LampRequest::Switch(1)).unwrap(),
    ];
    // Within reach, but not inside anyone.
    let ground = ivec3(4, terrain().height(0, 0) + 12, 0);
    for id in 0..9 {
        let command = wood_at(ground + ivec3(0, id / 3, id % 3));
        let action = ActionMessage::Edit {
            id: id as u32,
            command,
        };
        samples.push(postcard::to_stdvec(&action).unwrap());
    }

    // Half of them join properly first.
    for end in bad.iter().step_by(2) {
        send(end, HELLO, &hello);
    }

    let mut random = Random(77);
    for _ in 0..100 {
        for end in &bad {
            for _ in 0..20 {
                let channel = random.next(LAMP_REQUEST as i32 + 1) as usize;
                let _ = end.send(channel, nonsense(&mut random, &samples));
            }
        }
        server.update();
        good.update();
    }
    // Some of it was a valid edit.
    assert!(server_world(&server).edited_count() > 0);

    // Channels that don't exist get a client disconnected.
    for (i, mut end) in bad.into_iter().enumerate() {
        let _ = end.send(LAMP_REQUEST + 1 + i * 1000, Bytes::from_static(b"?"));
        update(&mut server, 2);
        while let Ok(Some(_)) = end.receive() {}
        assert!(end.receive().is_err(), "client {i} is still connected");
    }
    run_until("matching", &mut [&mut server, &mut good], |apps| {
        is_playing(apps[1]) && same_worlds(&server_world(apps[0]), &client_world(apps[1]))
    });
}

fn send_over_network(client: &mut App, channel: usize, message: Vec<u8>) {
    let mut quinnet = client.world_mut().resource_mut::<QuinnetClient>();
    let connection = quinnet.connection_mut();
    connection.send_payload_on(channel as u8, message).unwrap();
}

/// The same over the network. Replicon panics if it gets such a message.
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

    run_until("connecting", &mut [&mut server, &mut bad], |apps| {
        apps[1].world().resource::<QuinnetClient>().is_connected()
    });

    // Joins properly first, as those who never do are disconnected anyway.
    let hello = postcard::to_stdvec(&hello(&server)).unwrap();
    send_over_network(&mut bad, HELLO, hello);
    run_until("joining", &mut [&mut server, &mut good, &mut bad], |apps| {
        is_playing(apps[1]) && poses(apps[0]).len() == 2
    });
    send_over_network(&mut bad, 29, b"?".into());
    run_until(
        "disconnecting",
        &mut [&mut server, &mut good, &mut bad],
        |apps| poses(apps[0]).len() == 1,
    );

    // The other client doesn't notice.
    let at = ivec3(0, terrain().height(0, 0) + 10, 0);
    edit(&mut good, wood_at(at));
    run_until("editing", &mut [&mut server, &mut good], |apps| {
        server_world(apps[0]).voxel(0, at) == WOOD
    });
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
        poses(apps[0]).is_empty()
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

/// What a server sends on replicon's two channels while players join, move and leave.
fn record_replication() -> [Vec<Vec<u8>>; 2] {
    let (mut watcher, end) = local_link();
    let (others, mut ends): (Vec<_>, Vec<_>) = (0..3).map(|_| local_link()).unzip();
    ends.push(end);
    let mut server = server::build(&lamp_config(), ends).unwrap();
    let hello = hello(&server);
    send(&watcher, HELLO, &hello);
    update(&mut server, 3);
    for other in others {
        send(&other, HELLO, &hello);
        update(&mut server, 3);
        use LampRequest::{Break, Build, Switch};
        for request in [Build(1), Build(2), Switch(1), Switch(1), Break(1)] {
            send(&other, LAMP_REQUEST, &request);
            update(&mut server, 1);
        }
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

/// The start of a world, by default a valid one without any chunks.
struct Start {
    relief: f32,
    generator: String,
    fingerprint: u64,
    materials: u64,
    chunks: u32,
    next_edit: u64,
}

impl Start {
    fn message(self) -> WorldMessage {
        WorldMessage::Start {
            player: PlayerId(0),
            seed: SEED,
            relief: self.relief,
            generator: self.generator,
            fingerprint: self.fingerprint,
            materials: self.materials,
            start: PlayerPose::default(),
            flying: true,
            chunks: self.chunks,
            next_edit: self.next_edit,
        }
    }
}

impl Default for Start {
    fn default() -> Self {
        let registry = registry();
        let generator = registry.default_generator();
        Self {
            relief: RELIEF,
            generator: generator.id().into(),
            fingerprint: generator.fingerprint(),
            materials: registry.materials().fingerprint(),
            chunks: 0,
            next_edit: 0,
        }
    }
}

fn edit_by_other(number: u64, at: IVec3) -> WorldMessage {
    WorldMessage::Edit {
        number,
        by: PlayerId(1),
        id: 0,
        command: wood_at(at),
    }
}

/// An edited chunk, as servers send it.
fn some_chunk() -> WorldMessage {
    let mut server = server::build(&closed_config(), []).unwrap();
    prepare(&mut server, 1, 5, 10);
    let world = server_world(&server);
    let (pos, chunk) = &world.edited_full_detail()[0];
    WorldMessage::Chunks(vec![(*pos, world.diff(*pos, chunk))])
}

/// A client must survive a bad server too.
#[test]
fn nonsense_from_a_server_does_no_harm() {
    let start = Start {
        chunks: 1,
        ..default()
    }
    .message();
    let chunk = some_chunk();
    let correction = WorldMessage::Correction {
        ticks: 0,
        state: PlayerState::default(),
    };
    let refused = WorldMessage::EditRefused { id: 0 };
    let edit = edit_by_other(0, IVec3::ZERO);
    let own: Vec<Vec<u8>> = [&start, &edit, &chunk, &correction, &refused]
        .map(|m| postcard::to_stdvec(m).unwrap())
        .into();
    let recorded = record_replication();
    let changed = LampChanged {
        lamp: 1,
        by: PlayerId(0),
    };
    // It starts with the number of an update, which may be in the future.
    let changed = [0_u32, 1, 9999]
        .map(|tick| postcard::to_stdvec(&(tick, changed)).unwrap())
        .into();
    let samples = [&recorded[0], &recorded[1], &own, &own, &changed];

    let mut random = Random(5);
    for round in 0..300 {
        let (client, end) = local_link();
        let mut app = join_with_lamps(client);
        app.update();
        // Get to different stages before the nonsense starts.
        let stage = round % 3;
        for message in [&start, &chunk].into_iter().take(stage) {
            send(&end, WORLD, message);
        }
        if stage == 2 {
            run_until("playing", &mut [&mut app], |apps| is_playing(apps[0]));
        }

        for _ in 0..30 {
            let channel = random.next(LAMP_CHANGED as i32 + 1) as usize;
            let _ = end.send(channel, nonsense(&mut random, samples[channel]));
            app.update();
            if ended(&app).is_some() {
                break;
            }
        }
    }
}

#[test]
fn impossible_messages_end_the_session() {
    let start = |relief, chunks| {
        let start = Start {
            relief,
            chunks,
            ..default()
        };
        start.message()
    };
    let unknown = Voxel::from_number(MAX_MATERIALS as u16);
    let diff = ChunkDiff::between(&Chunk::AIR, &Chunk::Uniform(unknown));
    let unknown_material = WorldMessage::Chunks(vec![(ChunkPos::ZERO, diff)]);

    let bad_world = "the server's world isn't valid";
    for (messages, reason) in [
        (vec![start(f32::NAN, 0)], bad_world),
        (vec![start(-1.0, 0)], bad_world),
        (vec![start(RELIEF, u32::MAX)], bad_world),
        (
            vec![start(RELIEF, 0), some_chunk()],
            "the server sent too many chunks",
        ),
        // One chunk is still missing, so the bad one is noticed as soon as it arrives.
        (
            vec![start(RELIEF, 2), unknown_material],
            "the server sent an impossible chunk",
        ),
        (
            vec![start(RELIEF, 0), edit_by_other(1, IVec3::ZERO)],
            "an edit from the server went missing",
        ),
        (
            vec![start(RELIEF, 0), edit_by_other(0, IVec3::MAX)],
            "the server sent an impossible edit",
        ),
        (
            vec![edit_by_other(0, IVec3::ZERO)],
            "the server sent something unexpected",
        ),
    ] {
        let (client, end) = local_link();
        let mut app = join_local(client);
        for message in &messages {
            send(&end, WORLD, message);
        }
        let ended = run_until_ended(&mut [&mut app]);
        assert_eq!(ended, format!("Disconnected: {reason}."));
    }
}

/// The link gives what comes on this channel to replicon as if it came on another.
#[test]
fn nonsense_instead_of_a_large_change_ends_the_session() {
    let mut server = server::build(&config(), []).unwrap();
    let mut app = join(&address(&server));
    run_until("joining", &mut [&mut server, &mut app], |apps| {
        is_playing(apps[1])
    });

    let world = server.world_mut();
    let client = world.query::<&NetworkId>().single(world).unwrap().get();
    let mut quinnet = world.resource_mut::<QuinnetServer>();
    // After all of replicon's.
    let channel = SERVER_CHANNELS as u8;
    let endpoint = quinnet.endpoint_mut();
    endpoint
        .send_payload_on(client, channel, vec![0xFF; 2000])
        .unwrap();
    let reason = run_until_ended(&mut [&mut server, &mut app]);
    assert_eq!(reason, "The server sent something that makes no sense.");
}

/// A client confirms each change, and after a freeze there can be more of them than fit in a message.
#[test]
fn many_changes_at_once_are_all_confirmed() {
    let (client, mut end) = local_link();
    let mut app = join_local(client);
    app.update();
    while end.receive().unwrap().is_some() {}

    for id in 0..1000_u16 {
        // The kind of message, its id, and the numbers of two updates.
        let [low, high] = id.to_le_bytes();
        end.send(MUTATIONS, vec![4, low, high, 0, 0].into())
            .unwrap();
    }
    app.update();

    let mut confirmed = 0;
    while let Some((channel, message)) = end.receive().unwrap() {
        assert!(message.len() <= MAX_CLIENT_MESSAGE);
        if channel == CONFIRMATIONS {
            confirmed += message.len() / 2;
        }
    }
    assert_eq!(confirmed, 1000);
}

/// The server's game and version are right, but its terrain or materials aren't.
#[test]
fn a_server_cant_fill_the_memory_of_a_playing_client() {
    let (client, end) = local_link();
    let mut app = join_local(client);
    let start = Start::default().message();
    send(&end, WORLD, &start);
    run_until("playing", &mut [&mut app], |apps| is_playing(apps[0]));
    let world = client_world(&app);
    // Above each other, as working out the ground below takes a while.
    let sky = |chunk: usize| ivec3(0, 1000 + chunk as i32 * 62, 0);

    let mut number = 0;
    let mut fill = |app: &mut App, chunks: std::ops::Range<usize>| {
        for chunk in chunks {
            // Without its voxel again, the chunk hardly takes memory.
            for op in [EditOp::Place(WOOD), EditOp::Remove] {
                let mut message = edit_by_other(number, sky(chunk));
                if let WorldMessage::Edit { command, .. } = &mut message {
                    command.op = op;
                }
                send(&end, WORLD, &message);
                number += 1;
            }
            if chunk % 1000 == 0 {
                app.update();
            }
        }
        update(app, 5);
    };
    fill(&mut app, 0..MAX_EDITED_CHUNKS);
    assert_eq!(world.edited_count(), MAX_EDITED_CHUNKS);

    // The player can still edit those chunks, but no others.
    let (old, new) = (sky(5), sky(MAX_EDITED_CHUNKS));
    edit(&mut app, wood_at(old));
    edit(&mut app, wood_at(new));
    app.update();
    assert_eq!(world.voxel(0, old), WOOD);
    assert_ne!(world.voxel(0, new), WOOD);

    // A little more is fine, as clients may keep chunks that the server doesn't.
    fill(&mut app, MAX_EDITED_CHUNKS..MAX_EDITED_CHUNKS + 1024);
    assert_eq!(ended(&app), None);
    fill(&mut app, MAX_EDITED_CHUNKS + 1024..MAX_EDITED_CHUNKS + 1025);
    let reason = run_until_ended(&mut [&mut app]);
    assert_eq!(reason, "Disconnected: the server's world is too large.");
}

#[test]
fn other_terrain_or_materials_end_the_session() {
    let Start {
        fingerprint,
        materials,
        ..
    } = default();
    for start in [
        Start {
            fingerprint: fingerprint ^ 1,
            ..default()
        },
        Start {
            generator: "my_mod:islands".into(),
            ..default()
        },
        Start {
            materials: materials ^ 1,
            ..default()
        },
    ] {
        let (client, end) = local_link();
        let mut app = join_local(client);
        send(&end, WORLD, &start.message());
        let reason = run_until_ended(&mut [&mut app]);
        assert_eq!(reason, Goodbye::DifferentVersion.to_string());
    }
}

/// Edit numbers that run out must not crash the client either.
#[test]
fn the_highest_edit_number_does_no_harm() {
    let (client, end) = local_link();
    let mut app = join_local(client);
    let start = Start {
        next_edit: u64::MAX,
        ..default()
    };
    send(&end, WORLD, &start.message());
    for (number, x) in [(u64::MAX, 0), (0, 1)] {
        send(&end, WORLD, &edit_by_other(number, ivec3(x, 100, 0)));
    }
    run_until("playing", &mut [&mut app], |apps| is_playing(apps[0]));
    assert_eq!(ended(&app), None);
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
