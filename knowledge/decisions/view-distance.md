---
type: Decision
title: "View distance"
description: "The target view distance is 16.4 km, the equivalent of 1,024 Minecraft chunks, starting with full detail to 128 m and halving detail beyond."
tags: [world, voxels, rendering, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-21T03:12:20Z"
---

# Decision

* The long-term target is a radius of 16,384 m, as far as 1,024 Minecraft chunks.
* Full detail (0.25 m voxels) reaches 128 m to begin with. Further out, each level of detail halves the resolution and reaches twice as far.
* Get it working first, then scale up.

# State

The game draws the full 16.4 km by default. See [World rendering](/tech/world-rendering.md) for how, and what it costs.

# Open questions

* What hardware the game must run well on. The measurements were judged against 60 fps at 1440p on a mid-range 8 GB graphics card, which is an assumption.
* Whether the full-detail radius should grow. Its cost rises with the square of the radius, unlike the view distance.
