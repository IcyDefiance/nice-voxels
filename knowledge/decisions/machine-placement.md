---
type: Decision
title: "Machine placement"
description: "Machines snap to the 1 m grid by default but can be placed in 0.25 m steps, with 90 degree rotations only; ports connect only when they line up exactly."
tags: [machines, building, automation, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-21T03:12:20Z"
---

# Decision

* Machines snap to the 1 m grid by default. Players may place them off that grid, in 0.25 m steps.
* Machines rotate in 90 degree steps only.
* Machine positions are stored in voxels (0.25 m), whichever way they were placed.
* Ports connect only when they line up exactly, and the game must show connections clearly.

# Why

It follows [two-scale building](/decisions/two-scale-building.md): the 1 m grid is the easy default, and the fine grid is there for those who want it. Storing every position in voxels means one coordinate system for both. Because a machine can be 0.25 m out of line without it being obvious, the game has to make clear which ports are connected.

# Open questions

* How connections are shown.
