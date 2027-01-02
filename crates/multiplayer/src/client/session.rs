//! How far the connection is, and handling what the server says about the world.

use super::{MAX_CLIENT_CHUNKS, WorldChanged, WorldSettings, joining::Join, report};
use crate::{
    movement::PredictedPlayer,
    prediction::PredictedWorld,
    protocol::{
        Goodbye, JoinProgress, MAX_EDITED_CHUNKS, MAX_RELIEF, PlayerId, WorldMessage, WorldStart,
    },
};
use bevy::{platform::time::Instant, prelude::*, tasks::Task};
use nice_voxels_world::{EditCommand, Registry};
use std::{net::SocketAddr, sync::Arc};
use thiserror::Error;

/// How far the connection has come.
pub(super) enum Stage {
    /// Looking up the server's address.
    Resolving(Task<Result<SocketAddr, String>>),
    /// Waiting for the server to accept.
    Connecting,
    Joining(Join),
    Playing(PredictedWorld),
}

/// Being connected, or trying to be.
#[derive(Resource)]
pub(super) struct Session {
    pub stage: Stage,
    /// When the server last sent something, or the session started.
    pub heard: Instant,
    /// Why the server says it's over.
    pub goodbye: Option<Goodbye>,
    /// Messages of chunks received while joining.
    batches: u32,
    /// The number of the next edit the server should send.
    next_edit: u64,
    pub player: PlayerId,
    pub registry: Arc<Registry>,
}

/// Why a message from the server ends the session.
#[derive(Debug, Error)]
pub(super) enum Problem {
    /// The server has other mods, though it said nothing.
    #[error("{}", Goodbye::DifferentVersion)]
    DifferentVersion,
    /// The server did something wrong.
    #[error("Disconnected: {0}.")]
    Server(&'static str),
}

impl From<&'static str> for Problem {
    fn from(what: &'static str) -> Self {
        Problem::Server(what)
    }
}

impl Session {
    pub fn new(stage: Stage, registry: Arc<Registry>) -> Self {
        Self {
            stage,
            heard: Instant::now(),
            goodbye: None,
            batches: 0,
            next_edit: 0,
            player: PlayerId(0),
            registry,
        }
    }

    /// Handles a message, or says what's wrong with it.
    pub fn receive(
        &mut self,
        message: WorldMessage,
        body: Option<&mut PredictedPlayer>,
        progress: &mut MessageWriter<JoinProgress>,
        changes: &mut MessageWriter<WorldChanged>,
    ) -> Result<(), Problem> {
        const UNEXPECTED: &str = "the server sent something unexpected";
        if let WorldMessage::Edit {
            number, command, ..
        } = &message
        {
            self.check_edit(*number, command)?;
        }

        match (&mut self.stage, message) {
            (Stage::Connecting, WorldMessage::Start(start)) => self.start_joining(start)?,
            (Stage::Joining(join), WorldMessage::Chunks(chunks)) => {
                join.add_chunks(chunks, self.registry.materials())?;
                self.batches += 1;
                progress.write(JoinProgress {
                    batches: self.batches,
                });
            }
            (Stage::Joining(join), WorldMessage::Edit { command, .. }) => join.add_edit(command)?,
            (
                Stage::Playing(world),
                WorldMessage::Edit {
                    by, id, command, ..
                },
            ) => {
                if !world.world().has_room_for(&command, MAX_CLIENT_CHUNKS) {
                    return Err("the server's world is too large".into());
                }

                let started = Instant::now();
                let result = if by == self.player {
                    world.confirm_own(id, command)
                } else {
                    world.apply_other(command)
                };
                report(changes, started, result);
            }
            (Stage::Playing(world), WorldMessage::EditRefused { id }) => {
                debug!("The server refused edit {id}");
                let started = Instant::now();
                let result = world.refuse(id);
                report(changes, started, result);
            }
            (Stage::Playing(world), WorldMessage::Correction { ticks, state }) => {
                debug!("The server corrected the player's position");
                let body = body.ok_or(UNEXPECTED)?;
                body.correct(ticks, state, &**world.world())?;
            }
            _ => return Err(UNEXPECTED.into()),
        }
        Ok(())
    }

    /// Checks that no edit is missing before this one, and that it's possible.
    fn check_edit(&mut self, number: u64, command: &EditCommand) -> Result<(), Problem> {
        if number != self.next_edit {
            return Err("an edit from the server went missing".into());
        }
        // Only a bad server gets to the highest number.
        self.next_edit = self.next_edit.wrapping_add(1);

        command
            .validate(self.registry.materials())
            .map_err(|_| "the server sent an impossible edit")?;
        Ok(())
    }

    /// Gets ready for the world's chunks, if the server has the same mods and its world is valid.
    fn start_joining(&mut self, start: WorldStart) -> Result<(), Problem> {
        let generator = self.registry.generator(&start.generator);
        let generator = generator
            .filter(|generator| generator.fingerprint() == start.fingerprint)
            .filter(|_| self.registry.materials().fingerprint() == start.materials)
            .ok_or(Problem::DifferentVersion)?;

        let chunks = start.chunks as usize;
        if !(0.0..=MAX_RELIEF).contains(&start.relief)
            || chunks > MAX_EDITED_CHUNKS
            || !start.start.is_valid()
        {
            return Err("the server's world isn't valid".into());
        }

        let settings = WorldSettings {
            seed: start.seed,
            relief: start.relief,
            start: start.start,
            flying: start.flying,
        };
        let join = Join::new(settings, generator.clone(), chunks);
        self.stage = Stage::Joining(join);
        self.player = start.player;
        self.next_edit = start.next_edit;
        Ok(())
    }
}
