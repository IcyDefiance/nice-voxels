//! What players do: moving and editing.

use std::time::Duration;

use bevy::{platform::time::Instant, prelude::*};
use bevy_replicon::prelude::*;
use nice_voxels_world::{EditCommand, MaterialRegistry};

use super::{ServerWorld, to_client};
use crate::{
    allowance::Allowance,
    link::server::LocalClient,
    movement::SimulatedPlayer,
    protocol::{ActionMessage, MAX_EDITED_CHUNKS, PlayerId, PlayerPose, WorldMessage},
};

/// Time between saving where the world's owner is, if they moved.
const OWNER_INTERVAL: Duration = Duration::from_secs(60);

/// What each player is held to when editing.
#[derive(Resource, Clone, Copy, Debug)]
pub struct EditLimits {
    /// Edits a second, over time.
    pub rate: f32,
    /// Edits allowed at once after a pause.
    pub burst: f32,
    /// Whether players can only edit what they can reach.
    pub reach: bool,
    /// Whether players can't place anything where someone stands.
    pub keep_clear: bool,
    /// Full-detail chunks that can be edited in the world, by everyone together.
    pub chunks: usize,
}

impl Default for EditLimits {
    fn default() -> Self {
        Self {
            rate: 20.0,
            burst: 40.0,
            reach: true,
            keep_clear: true,
            chunks: MAX_EDITED_CHUNKS,
        }
    }
}

impl EditLimits {
    /// No limits, for benchmarks and tests.
    pub const NONE: Self = Self {
        rate: f32::INFINITY,
        burst: f32::INFINITY,
        reach: false,
        keep_clear: false,
        chunks: usize::MAX,
    };
}

/// Whether players may fly.
#[derive(Resource)]
pub(super) struct FlyingAllowed(pub bool);

/// Whether an edit would place something where a player stands.
fn fills_anyone(everyone: &[(Entity, PlayerPose)], command: &EditCommand) -> bool {
    let mut bodies = everyone.iter().filter_map(|(_, pose)| pose.body());
    bodies.any(|body| body.is_filled_by(command))
}

/// On the entity of a client that joined: the entity of its player, which has their
/// [`Player`](crate::protocol::Player) and [`PlayerPose`].
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq)]
pub struct PlayerEntity(pub Entity);

/// A client that was accepted.
#[derive(Component)]
pub(super) struct Joined {
    id: PlayerId,
    body: SimulatedPlayer,
    /// Edits it may still make right now.
    allowance: Allowance,
}

impl Joined {
    pub(super) fn new(id: PlayerId, start: PlayerPose) -> Self {
        Self {
            id,
            body: SimulatedPlayer::new(start),
            allowance: Allowance::new(),
        }
    }

    /// Whether the player may make this edit now. Refused edits use up the allowance too.
    fn may_edit(
        &mut self,
        now: Duration,
        command: &EditCommand,
        limits: &EditLimits,
        materials: &MaterialRegistry,
        everyone: &[(Entity, PlayerPose)],
    ) -> bool {
        // The later checks need a valid command.
        self.allowance.take(now, limits.rate, limits.burst)
            && command.validate_request(materials).is_ok()
            && (!limits.reach || self.body.state().can_reach(command.shape))
            && !(limits.keep_clear && fills_anyone(everyone, command))
    }
}

/// Removes the player of a client that's gone.
pub(super) fn remove_player(
    remove: On<Remove<ConnectedClient>>,
    mut commands: Commands,
    clients: Query<(&Joined, &PlayerEntity)>,
) {
    if let Ok((joined, player)) = clients.get(remove.entity) {
        info!("Player {} left", joined.id.0);
        commands.entity(player.0).try_despawn();
    }
}

/// Saves where the owner is now and then. Stopping the server also does.
pub(super) fn save_owner(mut server: ResMut<ServerWorld>, mut next: Local<Option<Instant>>) {
    let now = Instant::now();
    if next.is_none_or(|next| now >= next) {
        *next = Some(now + OWNER_INTERVAL);
        server.save_owner();
    }
}

/// Does what players did, for each player in the order they did it. The one place they change the
/// world.
pub(super) fn play(
    time: Res<Time<Real>>,
    mut actions: MessageReader<FromClient<ActionMessage>>,
    mut server: ResMut<ServerWorld>,
    limits: Res<EditLimits>,
    flying: Res<FlyingAllowed>,
    mut clients: Query<(Entity, &mut Joined, &PlayerEntity, Has<LocalClient>)>,
    mut poses: Query<&mut PlayerPose>,
    mut messages: MessageWriter<ToClients<WorldMessage>>,
) {
    for action in actions.read() {
        // Clients that haven't joined can't do anything.
        if let Some(sender) = action.client_id.entity()
            && let Ok((_, mut joined, ..)) = clients.get_mut(sender)
        {
            joined.body.receive(action.message.clone());
        }
    }

    let world = server.world.clone();
    let registry = server.registry.clone();
    // Where all players are by now, kept up to date below.
    let mut everyone: Vec<(Entity, PlayerPose)> = clients
        .iter()
        .map(|(client, joined, ..)| (client, joined.body.pose()))
        .collect();

    for i in 0..everyone.len() {
        let client = everyone[i].0;
        let Ok((_, mut joined, player, is_local)) = clients.get_mut(client) else {
            continue;
        };

        joined.body.refill(time.delta());
        while let Some((id, command)) = joined.body.play(&*world, flying.0) {
            everyone[i].1 = joined.body.pose();

            let allowed = joined.may_edit(
                time.elapsed(),
                &command,
                &limits,
                registry.materials(),
                &everyone,
            );
            let has_room = allowed && world.has_room_for(&command, limits.chunks);
            if allowed && !has_room {
                warn_once!("The world is full: no more chunks can be edited");
            }
            let number = if has_room {
                server.apply(&command)
            } else {
                None
            };
            let Some(number) = number else {
                messages.write(to_client(client, WorldMessage::EditRefused { id }));
                continue;
            };

            let edit = WorldMessage::Edit {
                number,
                by: joined.id,
                id,
                command,
            };
            messages.write_batch(everyone.iter().map(|(to, _)| to_client(*to, edit.clone())));
        }

        if let Some((ticks, state)) = joined.body.take_correction() {
            messages.write(to_client(client, WorldMessage::Correction { ticks, state }));
        }

        let pose = joined.body.pose();
        everyone[i].1 = pose;
        if is_local {
            server.owner = Some(pose);
        }
        if let Ok(mut current) = poses.get_mut(player.0) {
            current.set_if_neq(pose);
        }
    }
}
