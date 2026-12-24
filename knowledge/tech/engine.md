---
type: Technology
title: "Engine"
description: "Nice Voxels runs on Bevy 0.20 with only its 3D, UI and audio features, structured as plugins with screen and menu states."
tags: [bevy, engine, architecture]
resource: https://bevyengine.org
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-24T02:06:32Z"
---

# Engine

The game uses [Bevy](https://bevyengine.org) `0.20.1`, with default features off and only these enabled:

* `3d`: rendering, a `Camera3d`, PBR.
* `ui`: menus and the HUD.
* `audio`: music and sound effects.
* `free_camera`: the temporary flying camera.

Dev builds (the default `dev_native` feature) also turn on dynamic linking, dev tools, UI debugging, location tracking and asset hot reloading. Release builds turn these off.

# App structure

The scaffold comes from the Bevy New 2D template, with its 2D demo removed. `src/main.rs` adds one plugin per module:

| Module | Purpose |
| --- | --- |
| `screens` | Top-level `Screen` state: `Title`, `Loading`, `Gameplay`. |
| `menus` | `Menu` state: main, join, settings, credits and pause menus. |
| `theme` | Shared UI widgets, colours and button interaction sounds. |
| `asset_tracking` | Loads asset resources up front; the loading screen waits on them and on joining the server. |
| `audio` | `Music` and `SoundEffect` markers, and global volume. |
| `session` | Starts the server for playing alone or hosting, connects to it or another, and returns to the title screen when that ends. The world and its edits come from the `nice-voxels-multiplayer` crate; see [Networking](/tech/networking.md). |
| `players` | Draws the other players. |
| `editing` | Aims at the world, holds the build mode and material, and turns clicks into edit commands. |
| `voxel_world` | Draws the voxel world during gameplay: chunk streaming, rebuilding edited chunks, light, sky, the flying camera and the locked cursor. |
| `dev_tools` | Dev builds only: logs state changes, toggles the UI debug overlay with the backquote key. |

`Update` systems are ordered in `AppSystems` sets (`TickTimers`, `RecordInput`, `Simulate`, `Update`). Gameplay systems that must stop while paused go in `PausableSystems`.

# Current state

Entering `Screen::Gameplay` shows a generated voxel world with a free-flying camera: the mouse turns it, WASD and Q/E move, Shift goes faster and the scroll wheel changes speed. Players can edit the world, alone or together, but there is no player character: others show as capsules. See [World rendering](/tech/world-rendering.md) for drawing, and [Voxel storage and meshing](/tech/voxel-storage.md) for the `nice-voxels-world` crate underneath.
