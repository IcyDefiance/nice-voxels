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
//!   with those of its components that are registered. When the server changes them, clients get the
//!   new values. What a client changes stays on that client.
//!
//! The game and the server both add every mod, so the systems of both sides are in both. Those of
//! the server need `run_if(in_state(ServerState::Running))`, which is never true in the game's own
//! app. Those of the client can wait for [`SimWorld`](crate::client::SimWorld), which exists while
//! playing. But don't read messages in such a system: they can arrive while the world is still
//! loading, and Bevy drops what nobody reads within two updates.
//!
//! Nothing of this is saved. To keep components when the server stops, see
//! [`save::components`](crate::save::components).
//!
//! # Component or message?
//!
//! | What to send | Example | Use |
//! | --- | --- | --- |
//! | How something is now | The lamp is on | a component |
//! | What a player wants | "Switch the lamp" | a message from the client |
//! | What happens once | The lamp breaks, with a sound | a message from the server |
//!
//! Players who join later get the components as they are by then, but no earlier messages.
//!
//! # Order
//!
//! Messages of one type arrive in the order they were sent, and none get lost on the way. The server
//! does drop those above the [limit](NetworkExt::register_client_message).
//!
//! Each type has a channel of its own, so a large message only holds up others of its type. But that
//! also means there's no order between types, nor between those of mods and players' moves and edits.
//! If the order matters, use one type with several variants. All mods together can have about 250
//! types in each direction.
//!
//! A message from the server arrives after the entities it had spawned or removed by then, but maybe
//! before the latest values of their components.
//!
//! An [`Entity`] has another number on each client. Replicon translates those in components that are
//! marked with `#[entities]`, but not those in messages. So messages should refer to things by a
//! position, or by an id that the mod gives them. A component may also refer to an entity that the
//! server has removed. Clients that don't know that entity anymore get an empty one in its place.
//!
//! # Sizes
//!
//! These are the limits once everything is turned into bytes, also when playing alone:
//!
//! - A message from a client can have 1 KiB, and one from the server 1 MiB. Larger ones aren't sent,
//!   which is logged as an error.
//! - The server can send a client 8 MiB of one type in each update. It doesn't send more, and logs
//!   that too. Over a slow connection, much less than that in every update disconnects the client.
//! - Entities that appear or get new components in the same update can have 1 MiB together, or
//!   clients are disconnected. For a player who joins, those are all entities there are.
//! - The components that change on one entity can have 1 MiB together, or clients are disconnected.
//!   Up to about 1 KiB is best, as that fits in a single packet. Larger changes are only sent once
//!   the client has confirmed the last large ones, also those of other entities. What changed adds up
//!   until it's confirmed, so two components with 700 bytes each can become a large change.
//! - If more than about 7 MiB of large changes are due in every update, some never arrive.
//!
//! A component is always sent whole, however little of it changed. So if something large changes
//! often, split it up: each slot of a big chest could be an entity of its own, for example.
//!
//! # Untrusted input
//!
//! Anyone can write a client or a server that sends whatever they like. This is taken care of:
//!
//! - What can't be read as its type is ignored, or ends the session if it's a component.
//! - Clients can only send messages once they joined, and only as often as the mod allows. The
//!   server drops the rest. Those who send larger ones than they may are disconnected.
//!
//! The mod has to do the rest. **Any value that the type can hold may arrive,** such as numbers
//! that are infinite, or a machine that isn't there. The server must check whether the player may do
//! what they ask for, and neither side may panic. Don't send types that contain themselves, such as
//! trees, as reading a very deep one crashes the program. Lists of values that take no bytes, such
//! as `Vec<()>`, are bad too: a few bytes can claim billions of them, and reading those takes forever.
//!
//! Many messages can arrive in one update, and changes made with [`Commands`] only happen after the
//! system. So an earlier message may have removed what the next one is about, and by default Bevy
//! panics when a command is for an entity that's gone. Use `try_insert`, `try_remove` and
//! `try_despawn` there. The sender may also have left already, so a [`PlayerEntity`] can be missing.
//!
//! # How it works
//!
//! Registering only puts things in a queue, for three reasons:
//!
//! - **`Hello` and `Goodbye` need the first channels.** Replicon numbers channels in the order of
//!   registration. If a mod came first, a server without that mod would find something else where it
//!   looks for `Hello`, and couldn't tell the player that the versions differ.
//! - **Replicon may not be there yet,** as the game adds its mods before the client.
//! - **Replicon may never be there.** [`registered_by`](nice_voxels_modding::registered_by) runs the
//!   mods in an app without any networking, to find out which materials and generators they add.
//!   Nobody reads the queue there.
//!
//! `NetworkPlugin` comes before replicon in the list of plugins, and empties the queue in its
//! `finish`. By then all plugins are built and the game's own messages are registered, but replicon
//! hasn't closed registration yet.
//!
//! The order in the queue is that of the mods, which is the same in the game and the server. If
//! what they registered differs, so does the hash in `Hello`, and the server refuses the client.

pub use crate::server::PlayerEntity;
use crate::{allowance::Allowance, replication::replicate};
use bevy::prelude::*;
use bevy_quinnet::shared::channels::MAX_CHANNEL_COUNT;
pub use bevy_replicon::prelude::{
    ClientId, FromClient, Replicated, SendTargets, ServerState, ToClients,
};
use bevy_replicon::{
    prelude::*,
    shared::{
        message::registry::RemoteMessageRegistry, replication::registry::receive_fns::MutWrite,
    },
};
use serde::{Serialize, de::DeserializeOwned};
use std::time::Duration;

/// How many seconds' worth of messages a client can send at once.
const BURST: f32 = 5.0;

/// Registering what a mod sends, from its plugin.
pub trait NetworkExt {
    /// Adds a message from clients to the server. Call it in a plugin's `build`.
    ///
    /// Each client can send `per_second` of them on average, and 5 seconds' worth at once. The server
    /// drops any more, and logs a warning the first time. A slow connection can deliver many at once,
    /// so choose a limit well above what players need.
    ///
    /// # Panics
    ///
    /// If the app is finished. Also when it finishes, if a message is registered twice or is one of
    /// the game's own.
    fn register_client_message<M: Message + Serialize + DeserializeOwned>(
        &mut self,
        per_second: u32,
    ) -> &mut Self;

    /// Adds a message from the server to clients. Call it in a plugin's `build`.
    ///
    /// # Panics
    ///
    /// Like [`register_client_message`](Self::register_client_message).
    fn register_server_message<M: Message + Serialize + DeserializeOwned>(&mut self) -> &mut Self;

    /// Sends a component to clients, for entities with [`Replicated`]. Call it in a plugin's
    /// `build`. Several mods can do so for the same component, such as one of Bevy's.
    ///
    /// # Panics
    ///
    /// If the app is finished.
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
            assert_new::<M>(app);
            app.add_client_message::<M>(Channel::Ordered);

            let mut messages = app.world_mut().resource_mut::<ModMessages>();
            messages.client.push(ClientMessage {
                name: ShortName::of::<M>().to_string(),
                per_second,
            });
            messages.clear.push(clear::<M>);
        })
    }

    #[track_caller]
    fn register_server_message<M: Message + Serialize + DeserializeOwned>(&mut self) -> &mut Self {
        queue::<M>(self, |app| {
            assert_new::<M>(app);
            app.add_server_message::<M>(Channel::Ordered);

            let mut messages = app.world_mut().resource_mut::<ModMessages>();
            messages.server.push(ShortName::of::<M>().to_string());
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
    /// If a message is registered twice, or there are more messages than channels.
    fn finish(&self, app: &mut App) {
        let channels = app.world().resource::<RepliconChannels>();
        let messages = ModMessages::new(
            channels.client_channels().len(),
            channels.server_channels().len(),
        );
        app.insert_resource(messages);

        let queue = app.world_mut().remove_resource::<Queue>();
        for register in queue.unwrap_or_default().0 {
            register(app);
        }

        let channels = app.world().resource::<RepliconChannels>();
        let most = channels
            .client_channels()
            .len()
            // The link needs one more for itself.
            .max(channels.server_channels().len() + 1);
        assert!(
            most <= MAX_CHANNEL_COUNT,
            "the mods have too many types of messages: {most} channels are needed in one direction, \
             but there are only {MAX_CHANNEL_COUNT}"
        );
    }
}

/// What mods registered so far, while plugins are being built.
#[derive(Resource, Default)]
struct Queue(Vec<Box<dyn FnOnce(&mut App) + Send + Sync>>);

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
    queue.0.push(Box::new(register));

    app
}

/// Panics if the message is registered in either direction. A client would send back every message
/// that it gets if it went both ways.
fn assert_new<M: Message>(app: &App) {
    let registry = app.world().resource::<RemoteMessageRegistry>();
    let channel = registry
        .client_message_channel::<M>()
        .or(registry.server_message_channel::<M>());
    assert!(
        channel.is_none(),
        "the message `{}` is registered twice",
        ShortName::of::<M>()
    );
}

/// A message from clients to the server.
struct ClientMessage {
    name: String,
    /// How many a client may send on average.
    per_second: u32,
}

/// The messages that mods registered. Exists once the app is finished.
#[derive(Resource)]
pub(crate) struct ModMessages {
    /// The channel of the first message in `client`. The others follow it.
    first_client_channel: usize,
    client: Vec<ClientMessage>,
    /// The channel of the first message in `server`. The others follow it.
    first_server_channel: usize,
    /// The names of messages from the server.
    server: Vec<String>,
    /// Drops the messages of a type that nobody has read yet.
    clear: Vec<fn(&mut World)>,
}

impl ModMessages {
    fn new(first_client_channel: usize, first_server_channel: usize) -> Self {
        Self {
            first_client_channel,
            client: Vec::new(),
            first_server_channel,
            server: Vec::new(),
            clear: Vec::new(),
        }
    }

    /// The name of the message on one of the client's channels, if it's from a mod.
    pub fn client_message(&self, channel: usize) -> Option<&str> {
        let index = channel.checked_sub(self.first_client_channel)?;
        self.client.get(index).map(|message| &*message.name)
    }

    /// The name of the message on one of the server's channels, if it's from a mod.
    pub fn server_message(&self, channel: usize) -> Option<&str> {
        let index = channel.checked_sub(self.first_server_channel)?;
        self.server.get(index).map(|name| &**name)
    }

    /// Whether the server takes this message from a client. It takes all that aren't from mods, as
    /// the game has other limits for those. A client that hasn't joined has no `allowances`. `now` is
    /// the time since the app started.
    pub fn accepts(
        &self,
        channel: usize,
        now: Duration,
        allowances: Option<&mut ModAllowances>,
    ) -> bool {
        let Some(index) = channel.checked_sub(self.first_client_channel) else {
            return true;
        };
        let (Some(allowances), Some(message)) = (allowances, self.client.get(index)) else {
            return false;
        };

        if allowances.0.len() <= index {
            allowances.0.resize_with(index + 1, ModAllowance::new);
        }
        let allowance = &mut allowances.0[index];
        let rate = message.per_second as f32;
        let accepted = allowance.left.take(now, rate, rate * BURST);
        if !accepted && !allowance.warned {
            allowance.warned = true;
            let name = &message.name;
            warn!("A client sends too many `{name}` messages; dropping some of them");
        }
        accepted
    }
}

/// How many messages of one type a client may still send.
struct ModAllowance {
    left: Allowance,
    /// Whether the log says already that it sent too many.
    warned: bool,
}

impl ModAllowance {
    fn new() -> Self {
        Self {
            left: Allowance::new(),
            warned: false,
        }
    }
}

/// How many messages of mods a client may still send, for each type. Clients get it when they join.
#[derive(Component, Default)]
pub(crate) struct ModAllowances(Vec<ModAllowance>);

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
    use super::*;

    #[test]
    fn clients_are_limited_for_each_type() {
        let mut messages = ModMessages::new(3, 0);
        messages.client = [2, 0, 1]
            .map(|per_second| ClientMessage {
                name: "Ping".into(),
                per_second,
            })
            .into();
        let start = Duration::from_secs(1000);
        // The game's own channels aren't limited here, even before joining.
        assert!((0..3).all(|channel| messages.accepts(channel, start, None)));
        assert!((3..7).all(|channel| !messages.accepts(channel, start, None)));

        let mut allowances = ModAllowances::default();
        // Starting with the last, so that the others get theirs too.
        for (channel, at_once, after_two_seconds) in [(5, 5, 2), (4, 0, 0), (3, 10, 4), (6, 0, 0)] {
            for (seconds, expected) in [(0, at_once), (2, after_two_seconds), (1000, at_once)] {
                let now = start + Duration::from_secs(seconds);
                let accepted = (0..100)
                    .filter(|_| messages.accepts(channel, now, Some(&mut allowances)))
                    .count();
                assert_eq!(accepted, expected, "{channel} after {seconds} s");
            }
        }
    }
}
