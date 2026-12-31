//! What mods can send between the server and its clients.
//!
//! In its `build`, a mod registers messages and components with [`NetworkExt`]. Its systems then
//! use them like any others in Bevy:
//!
//! ```
//! use bevy::prelude::*;
//! use nice_voxels_multiplayer::mods::{FromClient, NetworkExt, Replicated, ServerState};
//! use serde::{Deserialize, Serialize};
//!
//! /// Asks the server to switch the lamp.
//! #[derive(Message, Serialize, Deserialize)]
//! pub struct SwitchLamp;
//!
//! #[derive(Component, Serialize, Deserialize)]
//! pub struct Lamp {
//!     on: bool,
//! }
//!
//! pub fn plugin(app: &mut App) {
//!     app.register_client_message::<SwitchLamp>(5)
//!         .register_replicated::<Lamp>()
//!         .add_systems(OnEnter(ServerState::Running), spawn_lamp)
//!         .add_systems(Update, switch_lamp.run_if(in_state(ServerState::Running)));
//! }
//!
//! fn spawn_lamp(mut commands: Commands) {
//!     commands.spawn((Lamp { on: false }, Replicated));
//! }
//!
//! fn switch_lamp(mut requests: MessageReader<FromClient<SwitchLamp>>, mut lamp: Single<&mut Lamp>) {
//!     for _ in requests.read() {
//!         lamp.on = !lamp.on;
//!     }
//! }
//! ```
//!
//! - **From a client:** write the message itself on the client, while playing. The server reads it
//!   as [`FromClient`], whose sender has a [`PlayerEntity`].
//! - **From the server:** write it in [`ToClients`]. Clients read the message itself.
//! - **One type only goes one way.** A question and its answer need two types.
//! - **Components:** give an entity on the server [`Replicated`], and it appears on every client,
//!   with those of its components that are registered.
//!
//! The game and the server both add every mod, so the systems of both sides are in both. Those of
//! the server need `run_if(in_state(ServerState::Running))`, which is never true in the game's own
//! app. Those of the client can wait for [`SimWorld`](crate::client::SimWorld), which exists while
//! playing.
//!
//! # Order
//!
//! Messages of one type arrive in the order they were sent, and none are lost. There's no order
//! between types, nor between those of mods and players' moves and edits. If the order matters, use
//! one type with several variants.
//!
//! A message from the server arrives after the entities it had spawned or removed by then, but maybe
//! before the latest values of their components. It can also arrive while the client is still
//! loading the world.
//!
//! An [`Entity`] has another number on each client. Replicon translates those in components that are
//! marked with `#[entities]`, but not those in messages. So messages should refer to things by a
//! position, or by an id that the mod gives them.
//!
//! # Untrusted input
//!
//! Anyone can write a client or a server that sends whatever they like. This is taken care of:
//!
//! - What can't be read as its type is ignored, or ends the session if it's a component.
//! - Clients can only send messages once they joined, up to 1 KiB each, and only as often as the
//!   mod allows. The server drops the rest.
//!
//! The mod has to do the rest. **Any value that the type can hold may arrive,** such as numbers
//! that are infinite, or a machine that isn't there. The server must check whether the player may do
//! what they ask for, and neither side may panic. Don't send types that contain themselves, such as
//! trees, as reading a very deep one crashes the program.
//!
//! Many messages can arrive in one update, and changes made with [`Commands`] only happen after the
//! system. So an earlier message may have removed what the next one is about, and by default Bevy
//! panics when a command is for an entity that's gone. Use `try_insert`, `try_remove` and
//! `try_despawn` there. The sender may also have left already, so a [`PlayerEntity`] can be missing.
//!
//! # How it works
//!
//! Mods can be built before replicon is there, and `Hello` and `Goodbye` must have the first
//! channels. So registering only puts things in a queue. `NetworkPlugin` comes before replicon in
//! the list of plugins, and empties the queue in its `finish`. By then all plugins are built and the
//! game's own messages are registered, but replicon hasn't closed registration yet.
//!
//! The order in the queue is that of the mods, which is the same in the game and the server. If
//! what they registered differs, so does the hash in `Hello`, and the server refuses the client.

use std::{any::TypeId, collections::HashSet};

use bevy::prelude::*;
use bevy_quinnet::shared::channels::MAX_CHANNEL_COUNT;
pub use bevy_replicon::prelude::{
    ClientId, FromClient, Replicated, SendTargets, ServerState, ToClients,
};
use bevy_replicon::{prelude::*, shared::replication::registry::receive_fns::MutWrite};
use serde::{Serialize, de::DeserializeOwned};

pub use crate::server::PlayerEntity;
use crate::{allowance::Allowance, replication::replicate};

/// Registering what a mod sends, from its plugin.
pub trait NetworkExt {
    /// Adds a message from clients to the server. Call it in a plugin's `build`.
    ///
    /// Each client can send `per_second` of them, also all at once. The server drops any more.
    ///
    /// # Panics
    ///
    /// If it's registered already, or the app is finished.
    fn register_client_message<M: Message + Serialize + DeserializeOwned>(
        &mut self,
        per_second: u32,
    ) -> &mut Self;

    /// Adds a message from the server to clients. Call it in a plugin's `build`.
    ///
    /// # Panics
    ///
    /// If it's registered already, or the app is finished.
    fn register_server_message<M: Message + Serialize + DeserializeOwned>(&mut self) -> &mut Self;

    /// Sends a component to clients, for entities with [`Replicated`]. Call it in a plugin's
    /// `build`.
    ///
    /// # Panics
    ///
    /// If it's registered already, or the app is finished.
    fn register_replicated<C>(&mut self) -> &mut Self
    where
        C: Component<Mutability: MutWrite<C>> + Serialize + DeserializeOwned;
}

impl NetworkExt for App {
    #[track_caller]
    fn register_client_message<M: Message + Serialize + DeserializeOwned>(
        &mut self,
        per_second: u32,
    ) -> &mut Self {
        queue::<M>(self, move |app| {
            app.add_client_message::<M>(Channel::Ordered);

            let mut messages = app.world_mut().resource_mut::<ModMessages>();
            messages.limits.push(per_second);
            messages.clear.push(clear::<M>);
        })
    }

    #[track_caller]
    fn register_server_message<M: Message + Serialize + DeserializeOwned>(&mut self) -> &mut Self {
        queue::<M>(self, |app| {
            app.add_server_message::<M>(Channel::Ordered);

            let mut messages = app.world_mut().resource_mut::<ModMessages>();
            messages.clear.push(clear::<M>);
        })
    }

    #[track_caller]
    fn register_replicated<C>(&mut self) -> &mut Self
    where
        C: Component<Mutability: MutWrite<C>> + Serialize + DeserializeOwned,
    {
        queue::<C>(self, replicate::<C>)
    }
}

/// Registers what's in the [`Queue`]. Has to be added before replicon.
pub(crate) struct NetworkPlugin;

impl Plugin for NetworkPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Queue>();
    }

    /// # Panics
    ///
    /// If there are more messages than channels.
    fn finish(&self, app: &mut App) {
        let first_channel = app
            .world()
            .resource::<RepliconChannels>()
            .client_channels()
            .len();
        app.insert_resource(ModMessages {
            first_channel,
            limits: Vec::new(),
            clear: Vec::new(),
        });

        let queue = app.world_mut().remove_resource::<Queue>();
        for register in queue.unwrap_or_default().register {
            register(app);
        }

        let channels = app.world().resource::<RepliconChannels>();
        let most = channels
            .client_channels()
            .len()
            .max(channels.server_channels().len());
        assert!(
            most <= MAX_CHANNEL_COUNT,
            "the mods have too many types of messages: {most} channels are needed in one direction, \
             but there are only {MAX_CHANNEL_COUNT}"
        );
    }
}

/// What mods registered so far, while plugins are being built.
#[derive(Resource, Default)]
struct Queue {
    register: Vec<Box<dyn FnOnce(&mut App) + Send + Sync>>,
    known: HashSet<TypeId>,
}

#[track_caller]
fn queue<T: 'static>(
    app: &mut App,
    register: impl FnOnce(&mut App) + Send + Sync + 'static,
) -> &mut App {
    let name = ShortName::of::<T>();
    assert!(
        !app.world().contains_resource::<ModMessages>(),
        "`{name}` is registered too late; do it in a plugin's `build`"
    );

    let mut queue = app.world_mut().get_resource_or_init::<Queue>();
    assert!(
        queue.known.insert(TypeId::of::<T>()),
        "`{name}` is registered twice"
    );
    queue.register.push(Box::new(register));

    app
}

/// The messages that mods registered. Exists once the app is finished.
#[derive(Resource)]
pub(crate) struct ModMessages {
    /// The first of the client's channels that belongs to a mod.
    first_channel: usize,
    /// How many messages a client may send each second, on each channel from the first on.
    limits: Vec<u32>,
    /// Drops the messages of a type that nobody has read yet.
    clear: Vec<fn(&mut World)>,
}

impl ModMessages {
    /// Whether the server takes this message from a client. It takes all that aren't from mods, as
    /// the game has other limits for those. A client that hasn't joined has no `allowances`.
    pub fn accepts(&self, channel: usize, allowances: Option<&mut ModAllowances>) -> bool {
        let Some(index) = channel.checked_sub(self.first_channel) else {
            return true;
        };
        let (Some(allowances), Some(&limit)) = (allowances, self.limits.get(index)) else {
            return false;
        };

        if allowances.0.len() <= index {
            allowances.0.resize_with(index + 1, Allowance::new);
        }
        allowances.0[index].take(limit as f32, limit as f32)
    }
}

/// How many messages of mods a client may still send, for each type. Clients get it when they join.
#[derive(Component, Default)]
pub(crate) struct ModAllowances(Vec<Allowance>);

fn clear<M: Message>(world: &mut World) {
    world.resource_mut::<Messages<M>>().clear();
}

/// Drops all messages of mods that nobody has read yet.
pub(crate) fn clear_messages(world: &mut World) {
    let clear = world.resource::<ModMessages>().clear.clone();
    for clear in clear {
        clear(world);
    }
}

#[cfg(test)]
mod tests {
    use serde::Deserialize;

    use super::*;

    #[derive(Message, Serialize, Deserialize)]
    struct Ping;

    #[test]
    #[should_panic(expected = "`Ping` is registered twice")]
    fn types_are_registered_once() {
        App::new()
            .register_client_message::<Ping>(1)
            .register_client_message::<Ping>(1);
    }

    /// A client would send back every message that it gets.
    #[test]
    #[should_panic(expected = "`Ping` is registered twice")]
    fn messages_go_only_one_way() {
        App::new()
            .register_client_message::<Ping>(1)
            .register_server_message::<Ping>();
    }

    #[test]
    fn clients_are_limited_for_each_type() {
        let messages = ModMessages {
            first_channel: 3,
            limits: vec![2, 0, 1],
            clear: Vec::new(),
        };
        // The game's own channels aren't limited here, even before joining.
        assert!((0..3).all(|channel| messages.accepts(channel, None)));
        assert!((3..7).all(|channel| !messages.accepts(channel, None)));

        let mut allowances = ModAllowances::default();
        // Starting with the last, so that the others get theirs too.
        for (channel, allowed) in [(5, 1), (4, 0), (3, 2), (6, 0)] {
            let accepted = (0..100).filter(|_| messages.accepts(channel, Some(&mut allowances)));
            // On a very slow computer, it refills a little meanwhile.
            let accepted = accepted.count();
            assert!((allowed..50).contains(&accepted), "{channel}: {accepted}");
            assert!(allowed > 0 || accepted == 0, "{channel}: {accepted}");
        }
    }
}
