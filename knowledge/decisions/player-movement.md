---
type: Decision
title: "Player movement"
description: "A 1.8 m player who walks at 4.5 m/s, steps up 0.5 m and jumps 1.25 m; the server simulates everyone and clients predict themselves; our own small controller instead of a physics engine; flying is a server option."
tags: [player, movement, collision, multiplayer, decision]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-24T22:32:54Z"
---

# Decision

Agreed with the maintainer on 2026-12-24, for the first version of walking. [Player movement](/tech/player-movement.md) describes how it works and what was measured.

| Topic | Choice |
| --- | --- |
| Body | 1.8 m tall, 0.6 m wide, eye at 1.6 m |
| Speed | Walk 4.5 m/s, sprint 7 m/s, jump 1.25 m |
| Steps | Up to 0.5 m, two voxels, without jumping |
| Crouching | 1.3 m tall, slower, and doesn't walk off edges |
| Flying | Allowed by default for now; whoever runs the server can forbid it |
| Placing into a walking player | Refused, with a red outline |

These and the other values that decide how moving feels are all in [`feel.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/crates/world/src/player/feel.rs). Acceleration, gravity and the smoothing of the view were picked without playing, so they are the first to try changing.

# The server simulates, the client predicts

The maintainer wants to be strict about cheating, but above all wants the game to feel good for friends far apart with a high ping. So:

* The client moves its player at once, and sends the input of every tick, in order.
* The server repeats them with the same code. It never makes up an input that is late, so ping and uneven delays alone never pull anyone back.
* The server corrects a client only when they really disagree, for example because someone's block reached the server before the player walked through that spot.

The alternatives:

| Option | Why not |
| --- | --- |
| The server checks reported positions against limits | Feels the same, but limits loose enough for bad connections also let through hovering and slight speeding. |
| Clients decide, the server believes them | Any position is possible, which was the state before this. |

# Our own controller

Compared on 2026-12-24, from release notes, documentation and crate metadata. Nothing was built with them.

| Option | For | Against |
| --- | --- | --- |
| **A box against the voxel grid** | Exact and small. Reads the world directly, on client and server. Repeating ticks needs only a plain function. | Slopes, vehicles and loose objects aren't covered. |
| [Avian](https://github.com/avianphysics/avian) 0.8 | Supports Bevy 0.20. Has move-and-slide and voxel shapes. | No step climbing found in its notes. The voxels around every player would need a second copy, kept in step with edits. |
| [bevy_rapier](https://github.com/dimforge/bevy_rapier) 0.37 | Supports Bevy 0.20. Its character controller climbs steps. | The same second copy. Gravity, crouching and edges would still be ours. |

**Look at Avian again** for vehicles or objects that tumble. Machines and belts can be added as boxes through the `Solids` trait.

# Staying with bevy_replicon

[lightyear](https://github.com/cBournhonesque/lightyear) was looked at again, as [the networking decision](/decisions/networking.md) said it should be. Version 0.31 supports Bevy 0.20 and has prediction, rollback and interpolation. Its rollback covers components, not voxels, and no QUIC transport like ours was found. The link, messages and joining would have to be rewritten to replace a few hundred lines. Look again if the factory is to run in lockstep.

# Room left for later

None of these are designed; this only says what the code leaves open.

* **Health and fall damage:** the landing speed is known on the server.
* **Water and ladders:** more ways to move, beside walking and flying, in `step`.
* **Vehicles, moving belts:** the player would have to be carried along by what they stand on, which `step` can't do yet.

# Decided for later

Said by the maintainer on 2026-12-24. None of it is built yet.

* **Flying stays.** Once there are roles and permissions, it becomes one of the permissions. Until then it is a server option.
* **Players should block each other,** instead of passing through one another as they do now. This comes as a separate change; see [the issue](https://github.com/IcyDefiance/nice-voxels/issues/11).
* **Starting near the origin is fine for now,** for everyone but the owner. Later it becomes a server option, and players will be able to change their own starting place. That is a little like beds in Minecraft, but will probably work differently.

# Open questions

* How players block each other without getting stuck or trapped, given that each sees the others slightly late.
* How players change their starting place.
