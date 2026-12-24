---
type: Decision
title: "Multiplayer"
description: "The game is both single-player and co-op, maybe with larger public servers later; three rules from the start keep that possible."
tags: [multiplayer, networking, architecture, decision]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-24T15:53:27Z"
---

# Decision

The game will be both single-player and multiplayer: co-op first, and maybe larger public servers later. The first networked version came on 2026-12-23.

Three rules apply from the start:

1. **The simulation is separate from rendering,** so it can run without graphics.
2. **Every world change goes through one command path.**
3. **Clients generate untouched terrain from the world seed,** so the server sends only edits.

# Consequences

* World data and terrain generation live in the `nice-voxels-world` crate, which doesn't depend on Bevy. The game's `voxel_world` module only draws what it's given; nothing in the simulation may depend on it.
* Terrain must come out identical on every machine. The generator uses only basic float operations and `sqrt`, and a test compares its output with a stored hash. Changing the generator breaks compatibility between versions, and saved worlds from another generator are refused; there is [a draft for allowing it](/decisions/generator-changes.md).
* The second rule: every change is an `EditCommand` (plain data: a voxel or a 1 m block, and place or remove), and `EditedWorld::apply` in the `nice-voxels-world` crate is the only code that changes the world. In the game, clicks become commands, which the client shows at once and sends to the server; the renderer only hears what changed.
* Edits are kept apart from the terrain: an `EditedWorld` stores only the chunks edits have touched, on top of terrain generated from the seed.

# See also

* [Networking](/decisions/networking.md), the choices for the first networked version.
* [Server-authoritative design](/tech/server-authority.md).
* [Saving](/decisions/saving.md).
