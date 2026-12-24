//! Moving players: at once on the client, and again on the server, which has the last word.
//!
//! Both sides run the same [`step`] for the same inputs in the same order, so they agree on where
//! the player is. The client says where it got to with each move. Only if the server got somewhere
//! else, because its world was different at that moment, does it send a correction. The server
//! never guesses an input that's late, so a slow or uneven connection alone changes nothing.

use std::{collections::VecDeque, time::Duration};

use bevy::{math::DVec3, prelude::*};
use nice_voxels_world::{
    EditCommand,
    player::{PlayerInput, PlayerState, Solids, feel::TICK_RATE, step},
};

use crate::protocol::{ActionMessage, MAX_TICKS_PER_MOVE, MoveMessage, PlayerPose};

/// Ticks the client gathers before sending them, unless it edits: 20 messages a second.
const TICKS_PER_MOVE: usize = 3;
/// Ticks the client remembers, to repeat them after a correction: 10 seconds.
const HISTORY: usize = 600;
/// Differences smaller than this, in metres, aren't corrected. There shouldn't be any.
const TOLERANCE: f64 = 1e-4;

/// Ticks a client may be behind and catch up on at once: 1 second.
const MAX_BUDGET: f64 = TICK_RATE;
/// Ticks each second. A little more than real time, as computers' clocks differ slightly.
const REFILL_RATE: f64 = TICK_RATE * 1.01;
/// Ticks that may wait for the time they take. Beyond that they are dropped.
const MAX_WAITING_TICKS: usize = 120;
/// Actions of any kind that may wait.
const MAX_WAITING_ACTIONS: usize = 256;

/// Stops players from flying where that's forbidden.
fn allowed(input: PlayerInput, flying: bool) -> PlayerInput {
    match input {
        PlayerInput::Fly(_) if !flying => PlayerInput::default(),
        input => input,
    }
}

/// The client's own player, ahead of what the server knows. Exists only while playing.
#[derive(Resource)]
pub struct PredictedPlayer {
    state: PlayerState,
    previous: PlayerState,
    flying_allowed: bool,
    /// The latest inputs, oldest first.
    history: VecDeque<PlayerInput>,
    /// Ticks so far.
    ticks: u64,
    unsent: Vec<PlayerInput>,
    corrections: u32,
    /// How far corrections have moved the player back, until [`take_shift`](Self::take_shift).
    shift: DVec3,
}

impl PredictedPlayer {
    pub fn new(start: DVec3, flying_allowed: bool) -> Self {
        let state = PlayerState::at(start);
        Self {
            state,
            previous: state,
            flying_allowed,
            history: VecDeque::new(),
            ticks: 0,
            unsent: Vec::new(),
            corrections: 0,
            shift: DVec3::ZERO,
        }
    }

    /// The player after the latest tick.
    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    /// The player one tick before [`state`](Self::state).
    pub fn previous(&self) -> &PlayerState {
        &self.previous
    }

    pub fn flying_allowed(&self) -> bool {
        self.flying_allowed
    }

    /// Corrections the server has sent.
    pub fn corrections(&self) -> u32 {
        self.corrections
    }

    /// From where the player is to where they seemed to be before any corrections since the last
    /// call. The view can start there and glide over.
    pub fn take_shift(&mut self) -> DVec3 {
        std::mem::take(&mut self.shift)
    }

    pub(crate) fn tick(&mut self, input: PlayerInput, solids: &impl Solids) {
        self.advance(input, solids);
        self.ticks += 1;
        if self.history.len() == HISTORY {
            self.history.pop_front();
        }
        self.history.push_back(input);
        self.unsent.push(input);
    }

    fn advance(&mut self, input: PlayerInput, solids: &impl Solids) {
        self.previous = self.state;
        self.state = step(self.state, &allowed(input, self.flying_allowed), solids);
    }

    /// The ticks to send now: once there are enough, or any there are if `now` is set.
    pub(crate) fn unsent(&mut self, now: bool, yaw: f32, pitch: f32) -> Option<ActionMessage> {
        let enough = if now { 1 } else { TICKS_PER_MOVE };
        (self.unsent.len() >= enough).then(|| {
            ActionMessage::Move(MoveMessage {
                ticks: std::mem::take(&mut self.unsent),
                yaw,
                pitch,
                feet: self.state.feet,
                corrections: self.corrections,
            })
        })
    }

    /// The server says how the player was after the first `ticks` ticks. Repeats the ticks since.
    pub(crate) fn correct(
        &mut self,
        ticks: u64,
        state: PlayerState,
        solids: &impl Solids,
    ) -> Result<(), &'static str> {
        if ticks > self.ticks || !state.is_valid() {
            return Err("the server sent an impossible position");
        }
        let before = self.state.feet;
        let since = usize::try_from(self.ticks - ticks).unwrap_or(HISTORY);
        (self.state, self.previous) = (state, state);
        for i in self.history.len().saturating_sub(since)..self.history.len() {
            self.advance(self.history[i], solids);
        }
        self.corrections = self.corrections.wrapping_add(1);
        self.shift += before - self.state.feet;
        Ok(())
    }
}

/// A player on the server.
pub(crate) struct SimulatedPlayer {
    state: PlayerState,
    yaw: f32,
    pitch: f32,
    /// What the client sent and the server hasn't handled yet, in order.
    waiting: VecDeque<ActionMessage>,
    waiting_ticks: usize,
    /// How many ticks may be handled now. Refilled as time passes, so nobody moves faster than
    /// time does.
    budget: f64,
    /// Ticks handled or dropped so far.
    ticks: u64,
    corrections: u32,
    needs_correction: bool,
}

impl SimulatedPlayer {
    pub fn new(start: PlayerPose) -> Self {
        Self {
            state: PlayerState::at(start.feet),
            yaw: start.yaw,
            pitch: start.pitch,
            waiting: VecDeque::new(),
            waiting_ticks: 0,
            budget: MAX_BUDGET,
            ticks: 0,
            corrections: 0,
            needs_correction: false,
        }
    }

    pub fn state(&self) -> &PlayerState {
        &self.state
    }

    pub fn pose(&self) -> PlayerPose {
        PlayerPose::new(&self.state, self.yaw, self.pitch)
    }

    /// Queues something the client did. If too much is waiting, it's sent faster than real time,
    /// and the moves are dropped.
    pub fn receive(&mut self, action: ActionMessage) {
        let too_long = match &action {
            ActionMessage::Move(message) => {
                self.waiting_ticks += message.ticks.len();
                message.ticks.len() > MAX_TICKS_PER_MOVE
            }
            ActionMessage::Edit { .. } => false,
        };
        self.waiting.push_back(action);
        if too_long
            || self.waiting_ticks > MAX_WAITING_TICKS
            || self.waiting.len() > MAX_WAITING_ACTIONS
        {
            self.waiting
                .retain(|action| matches!(action, ActionMessage::Edit { .. }));
            self.ticks += self.waiting_ticks as u64;
            self.waiting_ticks = 0;
            self.needs_correction = true;
        }
    }

    /// Lets time pass, which allows more ticks.
    pub fn refill(&mut self, passed: Duration) {
        self.budget = (self.budget + passed.as_secs_f64() * REFILL_RATE).min(MAX_BUDGET);
    }

    /// Moves the player as far as they may go now, up to their next edit. That's returned for the
    /// caller to handle before calling this again.
    pub fn play(&mut self, solids: &impl Solids, flying: bool) -> Option<(u32, EditCommand)> {
        while let Some(action) = self.waiting.pop_front() {
            match action {
                ActionMessage::Edit { id, command } => return Some((id, command)),
                ActionMessage::Move(message) if message.ticks.len() as f64 > self.budget => {
                    self.waiting.push_front(ActionMessage::Move(message));
                    return None;
                }
                ActionMessage::Move(message) => self.repeat(&message, solids, flying),
            }
        }
        None
    }

    fn repeat(&mut self, message: &MoveMessage, solids: &impl Solids, flying: bool) {
        for &input in &message.ticks {
            self.state = step(self.state, &allowed(input, flying), solids);
        }
        let count = message.ticks.len();
        self.budget -= count as f64;
        self.waiting_ticks -= count;
        self.ticks += count as u64;
        if message.yaw.is_finite() && message.pitch.is_finite() {
            (self.yaw, self.pitch) = (message.yaw, message.pitch);
        }
        // Until the client has the last correction, it can't be right.
        let agrees = message.feet.distance(self.state.feet) <= TOLERANCE;
        if message.corrections == self.corrections && !agrees {
            self.needs_correction = true;
        }
    }

    /// How many ticks were handled and the state after them, if the client has to be told.
    pub fn take_correction(&mut self) -> Option<(u64, PlayerState)> {
        std::mem::take(&mut self.needs_correction).then(|| {
            self.corrections = self.corrections.wrapping_add(1);
            (self.ticks, self.state)
        })
    }
}
