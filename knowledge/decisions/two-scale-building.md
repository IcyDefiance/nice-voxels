---
type: Decision
title: "Two-scale building"
description: "The world is 0.25 m voxels, four times Minecraft's resolution per axis; players build in 1 m blocks or 0.25 m voxels and can switch at will."
tags: [world, voxels, building, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-22T03:10:47Z"
---

# Decision

* Voxels are 0.25 m: four times Minecraft's resolution along each axis, 64 times as many voxels per volume.
* The view distance is to be much larger than Minecraft's. See [View distance](/decisions/view-distance.md).
* Players build at two scales and can switch back and forth:
  * **1 m mode**, the default, places 1 m blocks, each an aligned 4×4×4 group of voxels.
  * **0.25 m mode** places or carves single voxels.

For example, a player can build a house entirely from 1 m blocks, then carve details into it in 0.25 m mode.

# Consequences

* There is one voxel grid at 0.25 m. A 1 m block is not a separate kind of object; placing one writes 64 voxels.
* The 1 m grid is aligned to the world, not to chunks. Chunks are 62 voxels wide (see [Voxel storage and meshing](/tech/voxel-storage.md)), so some 1 m blocks cross a chunk border and write to up to eight chunks.
* Halving resolution twice for level of detail gives exactly the 1 m grid, so structures built only from 1 m blocks look the same at that distance. Only 0.25 m detail is lost.
* Machines follow the same two grids; see [Machine placement](/decisions/machine-placement.md).
* Placing a 1 m block fills only the air voxels of its cell, so it never destroys 0.25 m detail; removing one clears the whole cell. See [Building controls](/decisions/building-controls.md).
* Machines, belts and other simulated things are expected to be entities rather than voxels, so their cost doesn't grow with voxel resolution. This is a recommendation, not yet a decision.

# Open questions

* How the building tools present the two modes beyond the first version: Tab switches between them for now, with outlines of what a click changes. See [Building controls](/decisions/building-controls.md).
