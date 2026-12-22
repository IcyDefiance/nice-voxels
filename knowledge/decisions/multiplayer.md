---
type: Decision
title: "Multiplayer"
description: "The game is both single-player and co-op, maybe with larger public servers later; three rules from the start keep that possible."
tags: [multiplayer, networking, architecture, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-21T03:12:20Z"
---

# Decision

The game will be both single-player and multiplayer: co-op first, and maybe larger public servers later. Networking comes shortly after the world can be drawn and edited.

Three rules apply from the start:

1. **The simulation is separate from rendering,** so it can run without graphics.
2. **Every world change goes through one command path.**
3. **Clients generate untouched terrain from the world seed,** so the server sends only edits.

# Consequences

* World data and terrain generation live in the `nice-voxels-world` crate, which doesn't depend on Bevy. The game's `voxel_world` module only draws what it's given; nothing in the simulation may depend on it.
* Terrain must come out identical on every machine. The generator uses only basic float operations and `sqrt`, and a test compares its output with a stored hash. Changing the generator breaks compatibility between versions, and changes existing worlds.
* The second rule has no code yet, because worlds can't be edited in the game yet.

# See also

* [Server-authoritative design](/tech/server-authority.md), a draft of how this could work.
