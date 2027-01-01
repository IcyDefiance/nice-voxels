//! A mod with lamps, which sends everything that a mod can.

use bevy::prelude::*;
use nice_voxels_multiplayer::{
    mods::{FromClient, NetworkExt, PlayerEntity, Replicated, SendTargets, ServerState, ToClients},
    protocol::{Player, PlayerId},
};
use serde::{Deserialize, Serialize};

/// How many [`LampRequest`]s a client may send each second.
pub const REQUESTS: u32 = 50;

/// Asks the server to do something with a lamp.
#[derive(Message, Clone, Copy, Debug, Serialize, Deserialize)]
pub enum LampRequest {
    Build(u32),
    Switch(u32),
    Break(u32),
}

/// Says that a player had a request fulfilled.
#[derive(Message, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct LampChanged {
    pub lamp: u32,
    pub by: PlayerId,
}

#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Lamp(pub u32);

/// Only on lamps that are on.
#[derive(Component, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Glow(pub f32);

/// The player who built it.
#[derive(Component, Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Builder(#[entities] pub Entity);

/// How often it was switched.
#[derive(Component, Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Switched(pub u32);

pub fn plugin(app: &mut App) {
    app.register_client_message::<LampRequest>(REQUESTS)
        .register_server_message::<LampChanged>()
        .register_replicated::<Lamp>()
        .register_replicated::<Glow>()
        .register_replicated::<Builder>()
        .register_replicated::<Switched>()
        .add_systems(
            Update,
            handle_requests.run_if(in_state(ServerState::Running)),
        );
}

fn handle_requests(
    mut commands: Commands,
    mut requests: MessageReader<FromClient<LampRequest>>,
    clients: Query<&PlayerEntity>,
    players: Query<&Player>,
    mut lamps: Query<(Entity, &Lamp, &mut Switched, Has<Glow>)>,
    mut changes: MessageWriter<ToClients<LampChanged>>,
) {
    for request in requests.read() {
        let player = request.client_id.entity().and_then(|client| {
            let player = clients.get(client).ok()?;
            players.get(player.0).ok().map(|&Player(id)| (player.0, id))
        });
        let Some((player, by)) = player else {
            continue;
        };
        let (LampRequest::Build(id) | LampRequest::Switch(id) | LampRequest::Break(id)) =
            request.message;
        let lamp = lamps.iter_mut().find(|(_, lamp, ..)| lamp.0 == id);

        // An earlier request may have broken the lamp in this same update, so only `try_` is safe.
        match (request.message, lamp) {
            (LampRequest::Build(_), None) => {
                let lamp = (Lamp(id), Builder(player), Switched(0), Replicated);
                commands.spawn(lamp);
            }
            (LampRequest::Switch(_), Some((lamp, _, mut switched, on))) => {
                switched.0 += 1;
                if on {
                    commands.entity(lamp).try_remove::<Glow>();
                } else {
                    commands.entity(lamp).try_insert(Glow(0.5));
                }
            }
            (LampRequest::Break(_), Some((lamp, ..))) => commands.entity(lamp).try_despawn(),
            _ => continue,
        }

        changes.write(ToClients {
            targets: SendTargets::All,
            message: LampChanged { lamp: id, by },
        });
    }
}
