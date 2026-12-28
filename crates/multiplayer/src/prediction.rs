//! Shows a player's own edits before the server confirms them.

use std::{collections::VecDeque, sync::Arc};

use nice_voxels_world::{EditCommand, EditResult, EditedWorld, Overwritten};

/// An edit that is applied here, but not confirmed.
struct Pending {
    id: u32,
    command: EditCommand,
    overwritten: Overwritten,
}

/// The client's copy of the world: what the server has confirmed, with the player's own
/// unconfirmed edits on top.
pub struct PredictedWorld {
    world: Arc<EditedWorld>,
    /// Edits the server hasn't answered yet, oldest first. All are applied to `world`.
    pending: VecDeque<Pending>,
    next_id: u32,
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
        let first = self.pending.front();
        if first.is_some_and(|p| p.id == id && p.command == command) {
            self.pending.pop_front();
            return EditResult::default();
        }

        // The server answers in order, with the same edit, so this shouldn't happen. But stay in
        // step if it does.
        let mut result = self.refuse(id);
        result.changed.extend(self.apply_other(command).changed);
        result
    }

    /// The server applied someone else's edit. Returns what changed here.
    pub fn apply_other(&mut self, command: EditCommand) -> EditResult {
        self.change_beneath(0, &command, |world| world.apply(&command))
    }

    /// The server refused the player's own edit `id`. Returns what changed here.
    pub fn refuse(&mut self, id: u32) -> EditResult {
        let Some(index) = self.pending.iter().position(|p| p.id == id) else {
            return EditResult::default();
        };
        let refused = self.pending.remove(index).expect("it was just found");

        self.change_beneath(index, &refused.command, |world| {
            world.restore(&refused.overwritten)
        })
    }

    /// Runs `change`, which only touches voxels of `command`, as if the pending edits from `index`
    /// on came after it.
    fn change_beneath(
        &mut self,
        index: usize,
        command: &EditCommand,
        change: impl FnOnce(&EditedWorld) -> EditResult,
    ) -> EditResult {
        // Edits before the first that overlaps can stay, as their order doesn't matter.
        let mut later = self.pending.range(index..);
        let above = later.position(|p| overlap(&p.command, command));
        let above = above.map_or(self.pending.len(), |i| index + i);

        let mut result = EditResult::default();
        for p in self.pending.range(above..).rev() {
            let restored = self.world.restore(&p.overwritten);
            result.changed.extend(restored.changed);
        }

        result.changed.extend(change(&self.world).changed);

        for p in self.pending.range_mut(above..) {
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

#[cfg(test)]
mod tests {
    use bevy::math::{IVec3, ivec3};
    use nice_voxels_base::terrain::Hills;
    use nice_voxels_world::{AIR, CHUNK_VOLUME, ChunkSource, EditOp, EditShape, Voxel};

    use super::*;

    fn new_world() -> EditedWorld {
        EditedWorld::new(Hills::new(3, 30.0, [2, 3, 4, 5].map(Voxel::from_number)))
    }

    fn place(at: IVec3, material: u16) -> EditCommand {
        EditCommand {
            shape: EditShape::Block(at),
            op: EditOp::Place(Voxel::from_number(material)),
        }
    }

    /// The world is what `confirmed` and then `pending` make of it, at every level of detail.
    #[track_caller]
    fn assert_is(world: &PredictedWorld, confirmed: &[EditCommand], pending: &[EditCommand]) {
        let expected = new_world();
        for edit in confirmed.iter().chain(pending) {
            expected.apply(edit);
        }
        for node in [expected.edited_nodes(), world.world.edited_nodes()].concat() {
            let [mut a, mut b] = [(); 2].map(|_| vec![AIR; CHUNK_VOLUME]);
            expected.chunk(node.level, node.pos).unpack(&mut a);
            world.world.chunk(node.level, node.pos).unpack(&mut b);
            assert!(a == b, "{node:?} differs");
        }
    }

    /// Answers of every kind, in the wrong order too, while edits overlap all the time.
    #[test]
    fn any_answers_leave_the_right_world() {
        for seed in 1..=5_u64 {
            let mut state = seed;
            let mut random = |below: usize| {
                state = state.wrapping_mul(0x5851_F42D_4C95_7F2D).wrapping_add(1);
                (state >> 33) as usize % below
            };
            let mut world = PredictedWorld::new(new_world());
            let (mut confirmed, mut pending) = (Vec::new(), Vec::new());
            for step in 0..150 {
                let at = ivec3(random(2) as i32, 80 + random(2) as i32, 0);
                let mut edit = place(at, 1 + random(5) as u16);
                // Single voxels overlap blocks only partly.
                if random(2) == 0 {
                    edit.shape = EditShape::Voxel(edit.shape.bounds().0 + random(2) as i32);
                }
                if random(3) == 0 {
                    edit.op = EditOp::Remove;
                }
                match random(5) {
                    0 | 1 => {
                        if let Some((id, _)) = world.predict(edit) {
                            pending.push((id, edit));
                        }
                    }
                    2 => {
                        world.apply_other(edit);
                        confirmed.push(edit);
                    }
                    _ if pending.is_empty() => {}
                    kind => {
                        // Mostly the oldest, as it should be.
                        let i = if random(4) == 0 {
                            random(pending.len())
                        } else {
                            0
                        };
                        let (id, edit) = pending.remove(i);
                        if kind == 3 {
                            world.confirm_own(id, edit);
                            confirmed.push(edit);
                        } else {
                            world.refuse(id);
                        }
                    }
                }
                if step % 5 == 0 {
                    let pending: Vec<_> = pending.iter().map(|(_, edit)| *edit).collect();
                    assert_is(&world, &confirmed, &pending);
                }
            }
        }
    }

    /// The server has the last word on what an edit was.
    #[test]
    fn a_confirmed_edit_can_be_another_one() {
        let mut world = PredictedWorld::new(new_world());
        let [predicted, actual] = [1, 2].map(|material| place(ivec3(0, 80, 0), material));
        let (id, _) = world.predict(predicted).unwrap();
        world.confirm_own(id, actual);
        assert_is(&world, &[actual], &[]);
    }
}
