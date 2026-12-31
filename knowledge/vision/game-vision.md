---
type: Design Vision
title: "Game vision"
description: "Nice Voxels is a voxel-based automation game that pairs GregTech: New Horizons-style depth with Satisfactory-style polish."
tags: [vision, design]
status: draft
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T15:12:16Z"
---

# Summary

Nice Voxels is a voxel-based automation game. The player builds factories in a 3D voxel world.

# Inspirations

| Game | What to take from it |
| --- | --- |
| GregTech: New Horizons (Minecraft modpack) | Long, deep progression: many tiers of machines and materials, with complex production chains. |
| Satisfactory | A "fancier" feel: polished visuals and a satisfying factory-building experience. |

The intent is "kinda-sorta" like GregTech: New Horizons rather than a copy of it. Nice Voxels is an original game, and these are reference points for depth and polish, not content to recreate.

# Open questions

Nothing beyond the points above has been decided yet. Still open:

* Progression structure: how many tiers there are, and what gates each one.
* World generation. The current terrain is a placeholder. Voxel scale and building are settled in [Two-scale building](/decisions/two-scale-building.md), and view distance in [View distance](/decisions/view-distance.md).
* Logistics: belts, pipes, power and how they look in a voxel world.
* Whether machines keep running when no player is near. If so, the server should ideally load only the machine's logic, without its mesh or its whole chunk.
* Whether machines belong to a player or a team, so that a server can pause them while nobody of the team is logged in. That needs accounts.
* How large public servers might get, if they come. That the game is both single-player and co-op is settled in [Multiplayer](/decisions/multiplayer.md).
