//! Shows a player's own edits before the server confirms them.

use std::{collections::VecDeque, sync::Arc};

use nice_voxels_world::{EditCommand, EditResult, EditedWorld, Overwritten};

/// The client's copy of the world: what the server has confirmed, with the player's own
/// unconfirmed edits on top.
pub struct PredictedWorld {
    world: Arc<EditedWorld>,
    /// Edits the server hasn't answered yet, oldest first. All are applied to `world`.
    pending: VecDeque<Pending>,
    next_id: u32,
}

struct Pending {
    id: u32,
    command: EditCommand,
    overwritten: Overwritten,
}

impl PredictedWorld {
    /// Starts from a world the server has confirmed.
    pub fn new(world: EditedWorld) -> Self {
        Self {
            world: Arc::new(world),
            pending: VecDeque::new(),
            next_id: 0,
        }
    }

    pub fn world(&self) -> &Arc<EditedWorld> {
        &self.world
    }

    /// Edits the server hasn't answered yet.
    pub fn pending(&self) -> usize {
        self.pending.len()
    }

    /// Applies the player's own edit. Returns the id to send it with, or `None` if it changes
    /// nothing and there's no need to send it.
    pub fn predict(&mut self, command: EditCommand) -> Option<(u32, EditResult)> {
        let (result, overwritten) = self.world.apply_recording(&command);
        if result.is_empty() {
            return None;
        }
        let id = self.next_id;
        self.next_id = id.wrapping_add(1);
        self.pending.push_back(Pending {
            id,
            command,
            overwritten,
        });
        Some((id, result))
    }

    /// The server applied the player's own edit `id`. Returns what changed here.
    pub fn confirm_own(&mut self, id: u32, command: EditCommand) -> EditResult {
        // Everything the server applied before it is already underneath, so nothing changes.
        if self.pending.front().is_some_and(|p| p.id == id) {
            self.pending.pop_front();
            return EditResult::default();
        }
        // The server answers in order, so this shouldn't happen; but stay in step if it does.
        self.beneath_pending(|this| {
            this.pending.retain(|p| p.id != id);
            this.world.apply(&command)
        })
    }

    /// The server applied someone else's edit. Returns what changed here.
    pub fn apply_other(&mut self, command: EditCommand) -> EditResult {
        if !self.pending.iter().any(|p| overlap(&p.command, &command)) {
            return self.world.apply(&command);
        }
        self.beneath_pending(|this| this.world.apply(&command))
    }

    /// The server refused the player's own edit `id`. Returns what changed here.
    pub fn refuse(&mut self, id: u32) -> EditResult {
        self.beneath_pending(|this| {
            this.pending.retain(|p| p.id != id);
            EditResult::default()
        })
    }

    /// Takes back the pending edits, runs `change` on the confirmed world, and applies those that
    /// are still pending again.
    fn beneath_pending(&mut self, change: impl FnOnce(&mut Self) -> EditResult) -> EditResult {
        let mut result = EditResult::default();
        for p in self.pending.iter().rev() {
            let restored = self.world.restore(&p.overwritten);
            result.changed.extend(restored.changed);
        }
        result.changed.extend(change(self).changed);
        for p in &mut self.pending {
            let (applied, overwritten) = self.world.apply_recording(&p.command);
            p.overwritten = overwritten;
            result.changed.extend(applied.changed);
        }
        result
    }
}

/// Whether two edits touch any of the same voxels. If not, their order doesn't matter.
fn overlap(a: &EditCommand, b: &EditCommand) -> bool {
    let ((a_min, a_max), (b_min, b_max)) = (a.shape.bounds(), b.shape.bounds());
    a_min.cmplt(b_max).all() && b_min.cmplt(a_max).all()
}
