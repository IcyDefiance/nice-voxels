//! Checks replicon's messages before a client reads them.
//!
//! Replicon (0.45) trusts the server: a wrong length or component number in a replication message
//! makes it panic. The game uses only a part of the format, so a client checks that a message is
//! exactly that, and leaves the server otherwise. When replicon is upgraded or more of the format is
//! used, this has to follow; the tests in `tests/` fail if it doesn't.
//!
//! Components have to be registered with [`replicate`], so that they can be checked too.

use bevy::prelude::*;
use bevy_replicon::{
    postcard_utils::{entity_from_buf, from_buf},
    prelude::*,
    shared::replication::registry::receive_fns::MutWrite,
};
use bytes::{Buf, Bytes};
use enumset::{EnumSet, EnumSetType};
use serde::{Serialize, de::DeserializeOwned};

/// Replicon's channel for entities that appear, change components or disappear.
const UPDATES: usize = 0;
/// Replicon's channel for new values of components.
pub(crate) const MUTATIONS: usize = 1;

/// The client's channel for confirming mutations.
pub(crate) const CONFIRMATIONS: usize = 0;

/// Identifies a mutation until its client confirms it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct MutationId([u8; 2]);

impl MutationId {
    /// From a message on [`MUTATIONS`]. The flags come first.
    pub fn of(message: &Bytes) -> Option<Self> {
        let id = message.get(1..3)?;
        Some(Self(id.try_into().ok()?))
    }

    /// Whether a message on [`CONFIRMATIONS`] confirms it.
    pub fn is_in(self, confirmations: &Bytes) -> bool {
        confirmations.chunks_exact(2).any(|id| id == self.0)
    }
}

/// What an update can contain. Each has the number of its bit in replicon's flags, and they follow
/// each other in this order.
#[derive(EnumSetType, Debug)]
#[enumset(repr = "u8")]
enum UpdatePart {
    /// Entities to remove.
    Despawns = 2,
    /// Entities that lost components.
    Removals = 3,
    /// Entities with new components.
    Changes = 4,
}

/// What a mutation can contain, like [`UpdatePart`].
#[derive(EnumSetType, Debug)]
#[enumset(repr = "u8")]
enum MutationPart {
    /// Entities with new values of components.
    NewValues = 2,
}

/// Sends a component to clients, for entities with [`Replicated`]. Doing it again is
/// harmless, as replicon then only uses the first.
pub(crate) fn replicate<C>(app: &mut App)
where
    C: Component<Mutability: MutWrite<C>> + Serialize + DeserializeOwned,
{
    app.replicate::<C>();

    let mut components = app
        .world_mut()
        .get_resource_or_init::<ReplicatedComponents>();
    components.0.push(can_read::<C>);
}

/// Reads a component, and tells whether that worked.
fn can_read<C: Component + DeserializeOwned>(message: &mut Bytes) -> bool {
    from_buf::<C, _>(message).is_ok()
}

/// How to read each replicated component. Its place is the number that replicon gives it.
#[derive(Resource, Default)]
pub(crate) struct ReplicatedComponents(Vec<fn(&mut Bytes) -> bool>);

impl ReplicatedComponents {
    /// Whether a message from the server is safe to hand to replicon. Messages on other channels
    /// are: they're ordinary messages that are ignored if they can't be read.
    pub fn is_safe(&self, channel: usize, mut message: Bytes) -> bool {
        match channel {
            UPDATES => self.check_update(&mut message).is_some(),
            MUTATIONS => self.check_mutation(&mut message).is_some(),
            _ => true,
        }
    }

    fn check_update(&self, message: &mut Bytes) -> Option<()> {
        let parts = EnumSet::<UpdatePart>::try_from_repr(from_buf(message).ok()?)?;
        let _tick: u32 = from_buf(message).ok()?;

        let last = parts.iter().next_back();
        for part in parts {
            let check = |message: &mut Bytes| match part {
                UpdatePart::Despawns => entity_from_buf(message).ok().map(|_| ()),
                UpdatePart::Removals => self.check_entity(message, |_, _| true),
                UpdatePart::Changes => self.check_entity(message, |read, message| read(message)),
            };

            // Only the last part goes on to the end of the message, so the others are counted.
            if Some(part) == last {
                while message.has_remaining() {
                    check(message)?;
                }
            } else {
                let count: usize = from_buf(message).ok()?;
                for _ in 0..count {
                    check(message)?;
                }
            }
        }

        Some(())
    }

    fn check_mutation(&self, message: &mut Bytes) -> Option<()> {
        let parts = EnumSet::<MutationPart>::try_from_repr(from_buf(message).ok()?)?;
        let _index: [u8; 2] = from_buf(message).ok()?;
        let _ticks: (u32, u32) = from_buf(message).ok()?;

        if parts.contains(MutationPart::NewValues) {
            while message.has_remaining() {
                self.check_entity(message, |read, message| read(message))?;
            }
        }
        Some(())
    }

    /// An entity with some of its components, each at most once. `check` gets how to read a
    /// component, and what follows its number.
    fn check_entity(
        &self,
        message: &mut Bytes,
        check: impl Fn(fn(&mut Bytes) -> bool, &mut Bytes) -> bool,
    ) -> Option<()> {
        entity_from_buf(message).ok()?;
        let size: usize = from_buf(message).ok()?;
        if size > message.len() {
            return None;
        }

        let mut components = message.split_to(size);
        let mut seen = vec![false; self.0.len()];
        while components.has_remaining() {
            let component: usize = from_buf(&mut components).ok()?;
            let read = *self.0.get(component)?;
            if std::mem::replace(&mut seen[component], true) || !check(read, &mut components) {
                return None;
            }
        }
        Some(())
    }
}

#[cfg(test)]
mod tests {
    use bevy_replicon::postcard_utils::{entity_to_extend_mut, to_extend_mut};
    use serde::Deserialize;

    use super::*;

    #[derive(Component, Serialize, Deserialize)]
    struct Number(u8);

    #[derive(Component, Serialize, Deserialize)]
    struct Switch(bool);

    /// Knows a [`Number`] as 0 and a [`Switch`] as 1.
    fn components() -> ReplicatedComponents {
        ReplicatedComponents(vec![can_read::<Number>, can_read::<Switch>])
    }

    /// An entity, followed by the length of `data` and `data` itself.
    fn entity(data: &[u8]) -> Vec<u8> {
        let mut bytes = Vec::new();
        entity_to_extend_mut(&Entity::PLACEHOLDER, &mut bytes).unwrap();
        to_extend_mut(&data.len(), &mut bytes).unwrap();
        bytes.extend(data);
        bytes
    }

    fn update_is_safe(parts: EnumSet<UpdatePart>, rest: &[u8]) -> bool {
        let tick = 0;
        let message = [&[parts.as_repr(), tick], rest].concat();
        components().is_safe(UPDATES, message.into())
    }

    #[test]
    fn components_must_be_known_and_readable() {
        for (data, safe) in [
            (&[0, 7, 1, 1][..], true),
            (&[1, 0], true),
            (&[], true),
            // Unknown.
            (&[2, 0], false),
            // Repeated.
            (&[0, 7, 0, 7], false),
            // Not a `bool`.
            (&[1, 2], false),
            // The value is missing.
            (&[0], false),
        ] {
            let entity = entity(data);
            assert_eq!(
                update_is_safe(UpdatePart::Changes.into(), &entity),
                safe,
                "{data:?}"
            );

            let flags = EnumSet::from(MutationPart::NewValues).as_repr();
            let message = [&[flags, 0, 0, 0, 0][..], &entity].concat();
            assert_eq!(
                components().is_safe(MUTATIONS, message.into()),
                safe,
                "{data:?}"
            );
        }
    }

    #[test]
    fn removed_components_have_no_values() {
        for (data, safe) in [
            (&[0, 1][..], true),
            (&[1], true),
            (&[2], false),
            (&[1, 1], false),
        ] {
            let removals = UpdatePart::Removals.into();
            assert_eq!(update_is_safe(removals, &entity(data)), safe, "{data:?}");
        }
    }

    #[test]
    fn sizes_must_be_right() {
        let mut long = entity(&[0, 7]);
        long.pop();
        assert!(!update_is_safe(UpdatePart::Changes.into(), &long));

        // All but the last part start with how many entities they have.
        let both = UpdatePart::Removals | UpdatePart::Changes;
        let (removed, changed) = (entity(&[1]), entity(&[0, 7]));
        for (count, safe) in [(1, true), (0, false), (2, false), (100, false)] {
            let rest = [&[count], &removed[..], &changed].concat();
            assert_eq!(update_is_safe(both, &rest), safe, "{count}");
        }
    }
}
