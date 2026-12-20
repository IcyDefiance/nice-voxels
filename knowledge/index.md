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

# Tech

* [Engine](/tech/engine.md) - Bevy 0.20 with only the 3D, UI and audio features, and how the app is structured.
* [Development environment](/tech/dev-environment.md) - The Nix flake dev shell: Rust, runtime libraries and the GitHub CLI.
* [Voxel storage and meshing](/tech/voxel-storage.md) - 62³ paletted chunks, binary greedy meshing and LOD, with benchmark results for a 2 km view.
