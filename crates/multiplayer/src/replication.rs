//! Checks replicon's messages before a client reads them.
//!
//! Replicon (0.45) trusts the server: a wrong length or component number in a replication message
//! makes it panic. The game uses only a small part of the format, so a client checks that a message
//! is exactly that, and leaves the server otherwise. When replicon is upgraded or more is
//! replicated, this has to follow; the tests in `tests/` fail if it doesn't.

use bevy_replicon::postcard_utils::{entity_from_buf, from_buf};
use bytes::{Buf, Bytes};
use enumset::{EnumSet, EnumSetType};

use crate::protocol::{Player, PlayerPose};

/// Replicon's channel for entities that appear, change components or disappear.
const UPDATES: usize = 0;
/// Replicon's channel for new values of components.
const MUTATIONS: usize = 1;

/// What an update can contain. Each has the number of its bit in replicon's flags, and they follow
/// each other in this order.
#[derive(EnumSetType, Debug)]
#[enumset(repr = "u8")]
enum UpdatePart {
    /// Entities to remove.
    Despawns = 2,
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

/// Whether a message from the server is safe to hand to replicon. Messages on other channels are:
/// they're ordinary messages that are ignored if they can't be read.
pub(crate) fn is_safe(channel: usize, mut message: Bytes) -> bool {
    match channel {
        UPDATES => check_update(&mut message).is_some(),
        MUTATIONS => check_mutation(&mut message).is_some(),
        _ => true,
    }
}

fn check_update(message: &mut Bytes) -> Option<()> {
    let parts = EnumSet::<UpdatePart>::try_from_repr(from_buf(message).ok()?)?;
    let _tick: u32 = from_buf(message).ok()?;
    let despawns = parts.contains(UpdatePart::Despawns);
    let changes = parts.contains(UpdatePart::Changes);

    // Only the last part goes on to the end of the message, so what comes before it is counted.
    match (despawns, changes) {
        (true, true) => {
            let despawned: usize = from_buf(message).ok()?;
            for _ in 0..despawned {
                entity_from_buf(message).ok()?;
            }
            check_entities(message)
        }
        (true, false) => {
            while message.has_remaining() {
                entity_from_buf(message).ok()?;
            }
            Some(())
        }
        (false, true) => check_entities(message),
        (false, false) => Some(()),
    }
}

fn check_mutation(message: &mut Bytes) -> Option<()> {
    let parts = EnumSet::<MutationPart>::try_from_repr(from_buf(message).ok()?)?;
    let _index: [u8; 2] = from_buf(message).ok()?;
    let _ticks: (u32, u32) = from_buf(message).ok()?;

    if parts.contains(MutationPart::NewValues) {
        check_entities(message)?;
    }
    Some(())
}

/// Entities with their components, up to the end of the message.
fn check_entities(message: &mut Bytes) -> Option<()> {
    while message.has_remaining() {
        entity_from_buf(message).ok()?;
        let size: usize = from_buf(message).ok()?;
        if size > message.len() {
            return None;
        }

        let mut components = message.split_to(size);
        let mut seen = [false; 2];
        while components.has_remaining() {
            // Components are numbered in the order `protocol::register` replicates them.
            let component: usize = from_buf(&mut components).ok()?;
            match component {
                0 => drop(from_buf::<Player, _>(&mut components).ok()?),
                1 => drop(from_buf::<PlayerPose, _>(&mut components).ok()?),
                _ => return None,
            }
            if std::mem::replace(&mut seen[component], true) {
                return None;
            }
        }
    }
    Some(())
}
