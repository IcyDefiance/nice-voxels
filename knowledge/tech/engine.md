---
type: Technology
title: "Engine"
description: "Nice Voxels runs on Bevy 0.20 with only its 3D, UI and audio features, structured as plugins with screen and menu states."
tags: [bevy, engine, architecture]
resource: https://bevyengine.org
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-20T23:25:34Z"
---

# Engine

The game uses [Bevy](https://bevyengine.org) `0.20.1`, with default features off and only these enabled:

* `3d`: rendering, a `Camera3d`, PBR.
* `ui`: menus and the HUD.
* `audio`: music and sound effects.

Dev builds (the default `dev_native` feature) also turn on dynamic linking, dev tools, UI debugging, location tracking and asset hot reloading. Release builds turn these off.

# App structure

The scaffold comes from the Bevy New 2D template, with its 2D demo removed. `src/main.rs` adds one plugin per module:

| Module | Purpose |
| --- | --- |
| `screens` | Top-level `Screen` state: `Title`, `Loading`, `Gameplay`. |
| `menus` | `Menu` state: main, settings, credits and pause menus. |
| `theme` | Shared UI widgets, colours and button interaction sounds. |
| `asset_tracking` | Loads asset resources up front; the loading screen waits on them. |
| `audio` | `Music` and `SoundEffect` markers, and global volume. |
| `dev_tools` | Dev builds only: logs state changes, toggles the UI debug overlay with the backquote key. |

`Update` systems are ordered in `AppSystems` sets (`TickTimers`, `RecordInput`, `Update`). Gameplay systems that must stop while paused go in `PausableSystems`.

# Current state

Entering `Screen::Gameplay` spawns nothing yet. The voxel world goes there. Voxel storage and meshing live in the separate `nice-voxels-world` crate, which the game doesn't use yet; see [Voxel storage and meshing](/tech/voxel-storage.md).
