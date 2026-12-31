---
okf_version: "0.3"
title: "Nice Voxels knowledge"
description: "Design intent, decisions and technical setup for Nice Voxels, a voxel-based automation game; read this before changing the game's direction or its tooling."
---

# Vision

* [Game vision](/vision/game-vision.md) - What Nice Voxels is meant to be: a voxel automation game with deep progression and polished factory building.

# Decisions

* [Native desktop only](/decisions/native-only.md) - The game targets Linux, Windows and macOS; web (wasm) builds were dropped.
* [Pinned Rust toolchain](/decisions/pinned-toolchain.md) - One nightly, set in rust-toolchain.toml, used by the dev shell and CI alike.
* [UI approach](/decisions/ui-approach.md) - Player UI on Bevy's built-in bevy_ui, widgets and BSN; bevy_egui for dev tools; machine screens render UI to a texture.
* [Two-scale building](/decisions/two-scale-building.md) - 0.25 m voxels, four times Minecraft's resolution; players build in 1 m blocks or single voxels and switch at will.
* [View distance](/decisions/view-distance.md) - The target view distance is 16.4 km, starting with full detail to 128 m and halving detail beyond.
* [Machine placement](/decisions/machine-placement.md) - Machines snap to 1 m by default, or 0.25 m steps, with 90 degree rotations; ports connect only when they line up exactly.
* [Multiplayer](/decisions/multiplayer.md) - Single-player and co-op, maybe larger servers later, with three rules from the start that keep it possible.
* [Networking](/decisions/networking.md) - bevy_replicon over QUIC, own edits shown at once, the server on its own thread in single-player, and a server program.
* [Building controls](/decisions/building-controls.md) - Locked cursor, left click removes, right click places, Tab switches 1 m / 0.25 m, keys 1-8 pick a material, 4.5 m reach, no undo yet.
* [Player movement](/decisions/player-movement.md) - A 1.8 m player who steps up 0.5 m; the server simulates, clients predict; our own controller instead of a physics engine; flying is a server option.
* [Saving](/decisions/saving.md) - The server saves each world as a full save plus a live journal of edits, with half-hourly backups; saves from another terrain generator are refused for now.
* [Changing the terrain generator](/decisions/generator-changes.md) - Draft: old worlds keep the ground they were made with, while new ores can still be added to them wherever nobody has dug.
* [Mods, materials and generators](/decisions/mods.md) - Bevy plugins register materials and terrain generators under permanent text ids, and worlds are adapted when the plugins change.
* [Mods as wasm modules](/decisions/wasm-mods.md) - The engine stays native and all mods become wasm modules; also how they could use Bevy's entities and components, and which libraries exist.

# Tech

* [Engine](/tech/engine.md) - Bevy 0.20 with only the 3D, UI and audio features, and how the app is structured.
* [Development environment](/tech/dev-environment.md) - The Nix flake dev shell: Rust, runtime libraries and the GitHub CLI.
* [Voxel storage and meshing](/tech/voxel-storage.md) - 62³ paletted chunks, binary greedy meshing, LOD and editing, with benchmark results for a 2 km view and for edits.
* [World rendering](/tech/world-rendering.md) - How the game streams and draws the voxel world out to 16.4 km, with GPU measurements.
* [Server-authoritative design](/tech/server-authority.md) - One server owns the world, and single-player runs that same server locally.
* [Networking](/tech/networking.md) - Joining, edits, prediction, limits on untrusted input, measurements and known limits.
* [Player movement](/tech/player-movement.md) - How walking, collision, prediction and corrections work, what the server refuses, measurements and known limits.
* [Saving](/tech/saving.md) - How worlds are saved and loaded: files, crash safety, backups, versions, damaged files, measurements and known limits.
* [Writing a mod](/tech/writing-a-mod.md) - How to add materials and terrain with a Bevy plugin, and what must stay the same once players have worlds with it.
* [Terrain as a wasm module](/tech/wasm-terrain.md) - How fast the hills are as a wasm module, how to get chunks out of it, what limits cost, and what that means for the interface between the game and mods.
