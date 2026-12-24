//! Checks replicon's messages before a client reads them.
//!
//! Replicon (0.45) trusts the server: a wrong length or component number in a replication message
//! makes it panic. The game uses only a small part of the format, so a client checks that a message
//! is exactly that, and leaves the server otherwise. When replicon is upgraded or more is
//! replicated, this has to follow; the tests in `tests/` fail if it doesn't.

use bevy_replicon::postcard_utils::{entity_from_buf, from_buf};
use bytes::{Buf, Bytes};

use crate::protocol::{Player, PlayerPose};

/// Replicon's channel for entities that appear, change components or disappear.
const UPDATES: usize = 0;
/// Replicon's channel for new values of components.
const MUTATIONS: usize = 1;

const DESPAWNS: u8 = 1 << 2;
const CHANGES: u8 = 1 << 4;
const NEW_VALUES: u8 = 1 << 2;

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
    let flags: u8 = from_buf(message).ok()?;
    let _tick: u32 = from_buf(message).ok()?;
    if flags & !(DESPAWNS | CHANGES) != 0 {
        return None;
    }
    if flags & DESPAWNS != 0 {
        // The number of entities is left out if nothing follows them.
        let mut left = match flags & CHANGES {
            0 => usize::MAX,
            _ => from_buf(message).ok()?,
        };
        while left > 0 && (flags & CHANGES != 0 || message.has_remaining()) {
            entity_from_buf(message).ok()?;
            left -= 1;
        }
    }
    if flags & CHANGES != 0 {
        check_entities(message)?;
    }
    Some(())
}

fn check_mutation(message: &mut Bytes) -> Option<()> {
    let flags: u8 = from_buf(message).ok()?;
    let _index: [u8; 2] = from_buf(message).ok()?;
    let _ticks: (u32, u32) = from_buf(message).ok()?;
    match flags {
        0 => Some(()),
        NEW_VALUES => check_entities(message),
        _ => None,
    }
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
