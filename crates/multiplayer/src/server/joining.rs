//! Clients that connect: accepting or refusing them, and sending them the world.

use std::{collections::VecDeque, sync::Arc, time::Duration};

use bevy::{
    platform::time::Instant,
    prelude::*,
    tasks::{AsyncComputeTaskPool, Task, futures::check_ready},
};
use bevy_replicon::{prelude::*, shared::protocol::ProtocolHash};
use nice_voxels_modding::Game;
use nice_voxels_world::{Chunk, ChunkDiff, ChunkPos, EditedWorld, player::spawn_point};
use rayon::prelude::*;

use super::{
    ServerWorld,
    playing::{FlyingAllowed, Joined, PlayerEntity},
    to_client,
};
use crate::{
    link::server::LocalClient,
    mods::ModAllowances,
    protocol::{Goodbye, Hello, JoinProgress, Player, PlayerId, PlayerPose, WorldMessage},
};

/// How long a new client may take to say hello.
const HELLO_TIMEOUT: Duration = Duration::from_secs(10);
/// How long a goodbye gets to arrive before disconnecting.
const GOODBYE_TIME: Duration = Duration::from_millis(500);
/// Edited chunks that one task compares with the terrain, for a joining client.
const CHUNKS_PER_TASK: usize = 256;
/// Such tasks running at once for each joining client.
const TASKS_PER_JOIN: usize = 2;
/// The most chunks in a message.
const CHUNKS_PER_BATCH: usize = 16;
/// While more messages than this are ready to send, no more chunks are compared.
const MAX_READY: usize = 32;
/// Roughly how large a message of chunks may be, unless a single chunk is larger.
const BATCH_BYTES: usize = 256 * 1024;
/// How much a joining client may be sent before it confirms having received any.
const JOIN_WINDOW_BYTES: usize = 4 * 1024 * 1024;
/// Where new players look: along the ground, to where both x and z grow.
const START_YAW: f32 = -0.75 * std::f32::consts::PI;

/// How many players may be there at once.
#[derive(Resource)]
pub(super) struct PlayerLimit(pub usize);

#[derive(Resource, Default)]
pub(super) struct NextPlayerId(u32);

/// A client that isn't a player: it hasn't said hello, or was refused.
#[derive(Component)]
pub(super) struct Stranger {
    said_hello: bool,
    disconnect_at: Instant,
}

/// The contents of a [`WorldMessage::Chunks`], and roughly its size in bytes.
struct Batch {
    chunks: Vec<(ChunkPos, ChunkDiff)>,
    bytes: usize,
}

/// The edited chunks still to be sent to a client that just joined.
#[derive(Component)]
pub(super) struct Joining {
    /// Chunks as they were when it joined. Edits made since are sent separately.
    snapshot: std::vec::IntoIter<(ChunkPos, Arc<Chunk>)>,
    /// Comparing chunks with the terrain takes a while, so other threads do it.
    tasks: VecDeque<Task<Vec<Batch>>>,
    ready: VecDeque<Batch>,
    /// The sizes of messages it hasn't confirmed yet, oldest first.
    unconfirmed: VecDeque<usize>,
    /// Messages it has confirmed.
    confirmed: u32,
}

impl Joining {
    fn new(snapshot: Vec<(ChunkPos, Arc<Chunk>)>) -> Self {
        Self {
            snapshot: snapshot.into_iter(),
            tasks: VecDeque::new(),
            ready: VecDeque::new(),
            unconfirmed: VecDeque::new(),
            confirmed: 0,
        }
    }

    /// The client says it has received this many messages in total.
    fn confirm(&mut self, messages: u32) {
        // Ignores confirmations of messages that weren't sent.
        while self.confirmed < messages && self.unconfirmed.pop_front().is_some() {
            self.confirmed += 1;
        }
    }

    /// Starts comparing more chunks if there's room, and collects the results in order.
    fn prepare(&mut self, world: &Arc<EditedWorld>) {
        while self.tasks.len() < TASKS_PER_JOIN && self.ready.len() < MAX_READY {
            let chunks: Vec<_> = self.snapshot.by_ref().take(CHUNKS_PER_TASK).collect();
            if chunks.is_empty() {
                break;
            }

            let world = world.clone();
            let task = AsyncComputeTaskPool::get().spawn(async move { compare(&world, &chunks) });
            self.tasks.push_back(task);
        }

        while let Some(batches) = self.tasks.front_mut().and_then(check_ready) {
            self.tasks.pop_front();
            self.ready.extend(batches);
        }
    }

    /// The next message to send, if one is ready and not too much is on its way already.
    fn next_message(&mut self) -> Option<WorldMessage> {
        if self.unconfirmed.iter().sum::<usize>() >= JOIN_WINDOW_BYTES {
            return None;
        }

        let batch = self.ready.pop_front()?;
        self.unconfirmed.push_back(batch.bytes);
        Some(WorldMessage::Chunks(batch.chunks))
    }

    /// Whether everything was sent.
    fn is_done(&self) -> bool {
        self.ready.is_empty() && self.tasks.is_empty() && self.snapshot.len() == 0
    }
}

/// Compares chunks with the terrain, and splits the differences into messages. Uses all threads, as
/// most of the time that joining takes is spent here.
fn compare(world: &EditedWorld, chunks: &[(ChunkPos, Arc<Chunk>)]) -> Vec<Batch> {
    chunks
        .par_chunks(CHUNKS_PER_BATCH)
        .flat_map_iter(|chunks| batches(world, chunks))
        .collect()
}

/// Finds what edits changed in each chunk, and groups the results into messages.
fn batches(world: &EditedWorld, chunks: &[(ChunkPos, Arc<Chunk>)]) -> Vec<Batch> {
    let mut out: Vec<Batch> = Vec::new();
    for (pos, chunk) in chunks {
        let entry = (*pos, world.diff(*pos, chunk));
        let bytes = postcard::experimental::serialized_size(&entry).unwrap_or(BATCH_BYTES);
        match out.last_mut() {
            Some(batch) if batch.bytes + bytes <= BATCH_BYTES => {
                batch.chunks.push(entry);
                batch.bytes += bytes;
            }
            _ => out.push(Batch {
                chunks: vec![entry],
                bytes,
            }),
        }
    }
    out
}

/// Gives new clients some time to say hello.
pub(super) fn greet(add: On<Add<ConnectedClient>>, mut commands: Commands) {
    commands.entity(add.entity).insert(Stranger {
        said_hello: false,
        disconnect_at: Instant::now() + HELLO_TIMEOUT,
    });
}

/// Makes clients that said hello into players, or tells them why not.
pub(super) fn accept_hellos(
    mut commands: Commands,
    mut hellos: MessageReader<FromClient<Hello>>,
    mut strangers: Query<(&mut Stranger, Has<LocalClient>)>,
    joined: Query<(), With<Joined>>,
    game: Res<Game>,
    protocol: Res<ProtocolHash>,
    limit: Res<PlayerLimit>,
    flying: Res<FlyingAllowed>,
    server: Res<ServerWorld>,
    mut next_id: ResMut<NextPlayerId>,
    mut goodbyes: MessageWriter<ToClients<Goodbye>>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    let mut players = joined.iter().count();
    let expected = Hello::new(&game, *protocol);
    for hello in hellos.read() {
        let Some(client) = hello.client_id.entity() else {
            continue;
        };
        let Ok((mut stranger, is_local)) = strangers.get_mut(client) else {
            continue;
        };
        // Only the first hello counts, or refused clients could stay by saying it again.
        if std::mem::replace(&mut stranger.said_hello, true) {
            continue;
        }

        let refusal = expected
            .mismatch(&hello.message)
            .or((players >= limit.0).then_some(Goodbye::Full));
        if let Some(message) = refusal {
            info!("Refused {client}: {message}");
            goodbyes.write(to_client(client, message));
            stranger.disconnect_at = Instant::now() + GOODBYE_TIME;
            continue;
        }

        players += 1;
        let id = PlayerId(next_id.0);
        next_id.0 += 1;
        let start = start_pose(&server, is_local);
        let snapshot = server.world.edited_full_detail();
        info!("Player {} joined; sending {} chunks", id.0, snapshot.len());

        messages.write(to_client(
            client,
            WorldMessage::Start {
                player: id,
                seed: server.seed,
                relief: server.relief,
                generator: server.generator.clone(),
                fingerprint: server.fingerprint,
                materials: server.registry.materials().fingerprint(),
                start,
                flying: flying.0,
                chunks: snapshot.len() as u32,
                next_edit: server.next_edit,
            },
        ));

        let player = commands.spawn((Player(id), start, Replicated)).id();
        commands.entity(client).remove::<Stranger>().insert((
            AuthorizedClient,
            Joined::new(id, start),
            PlayerEntity(player),
            ModAllowances::default(),
            Joining::new(snapshot),
        ));
    }
}

/// Where a new player starts: the world's owner where they were, anyone else near the origin.
fn start_pose(server: &ServerWorld, is_owner: bool) -> PlayerPose {
    match server.owner {
        // The first tick sorts out the rest: they fall to the ground, or are moved out of it.
        Some(owner) if is_owner => PlayerPose {
            flying: false,
            ..owner
        },
        _ => PlayerPose {
            feet: spawn_point(&server.world),
            yaw: START_YAW,
            ..default()
        },
    }
}

/// Sends joining clients the edited chunks, no faster than they confirm receiving them.
pub(super) fn send_joins(
    mut commands: Commands,
    server: Res<ServerWorld>,
    mut progress: MessageReader<FromClient<JoinProgress>>,
    mut clients: Query<(Entity, &mut Joining)>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    for report in progress.read() {
        if let Some(client) = report.client_id.entity()
            && let Ok((_, mut joining)) = clients.get_mut(client)
        {
            joining.confirm(report.batches);
        }
    }

    for (client, mut joining) in &mut clients {
        joining.prepare(&server.world);
        while let Some(message) = joining.next_message() {
            messages.write(to_client(client, message));
        }
        if joining.is_done() {
            commands.entity(client).remove::<Joining>();
        }
    }
}

/// Disconnects clients that didn't say hello in time, or were refused a moment ago.
pub(super) fn drop_strangers(mut commands: Commands, strangers: Query<(Entity, &Stranger)>) {
    let now = Instant::now();
    for (client, stranger) in &strangers {
        if now >= stranger.disconnect_at {
            commands.entity(client).try_despawn();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn batch(bytes: usize) -> Batch {
        Batch {
            chunks: Vec::new(),
            bytes,
        }
    }

    #[test]
    fn clients_have_to_say_hello_in_time() {
        let mut app = App::new();
        app.add_observer(greet).add_systems(Update, drop_strangers);
        let client = app
            .world_mut()
            .spawn(ConnectedClient { max_size: 1200 })
            .id();
        app.update();
        let mut stranger = app.world_mut().get_mut::<Stranger>(client).unwrap();
        assert!(!stranger.said_hello);

        stranger.disconnect_at = Instant::now();
        app.update();
        assert!(app.world().get_entity(client).is_err());
    }

    #[test]
    fn a_slow_client_isnt_sent_more_than_it_confirms() {
        let mut joining = Joining::new(Vec::new());
        joining
            .ready
            .extend((0..10).map(|_| batch(JOIN_WINDOW_BYTES / 4)));
        let sent = |joining: &mut Joining| std::iter::from_fn(|| joining.next_message()).count();
        assert_eq!(sent(&mut joining), 4);
        assert_eq!(sent(&mut joining), 0);

        joining.confirm(1);
        assert_eq!(sent(&mut joining), 1);
        // It can't confirm what it wasn't sent, not even in advance.
        joining.confirm(u32::MAX);
        assert_eq!(joining.confirmed, 5);
        assert_eq!(sent(&mut joining), 4);
        // Nor take back what it confirmed.
        joining.confirm(0);
        assert_eq!(sent(&mut joining), 0);
        assert!(!joining.is_done());

        joining.confirm(6);
        assert_eq!(sent(&mut joining), 1);
        assert!(joining.is_done());
    }
}
