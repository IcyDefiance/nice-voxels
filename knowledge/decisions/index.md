# Decisions

* [Native desktop only](native-only.md) - The game targets Linux, Windows and macOS; web (wasm) builds were dropped.
* [Pinned Rust toolchain](pinned-toolchain.md) - One nightly, set in rust-toolchain.toml, used by the dev shell and CI alike.
* [UI approach](ui-approach.md) - Player UI on Bevy's built-in bevy_ui, widgets and BSN; bevy_egui for dev tools; machine screens render UI to a texture.
* [Two-scale building](two-scale-building.md) - 0.25 m voxels, four times Minecraft's resolution; players build in 1 m blocks or single voxels and switch at will.
* [View distance](view-distance.md) - The target view distance is 16.4 km, starting with full detail to 128 m and halving detail beyond.
* [Machine placement](machine-placement.md) - Machines snap to 1 m by default, or 0.25 m steps, with 90 degree rotations; ports connect only when they line up exactly.
* [Multiplayer](multiplayer.md) - Single-player and co-op, maybe larger servers later, with three rules from the start that keep it possible.
* [Networking](networking.md) - bevy_replicon over QUIC, own edits shown at once, the server on its own thread in single-player, and a server program.
* [Building controls](building-controls.md) - Locked cursor, left click removes, right click places, Tab switches 1 m / 0.25 m, keys 1-8 pick a material, 4.5 m reach, no undo yet.
* [Player movement](player-movement.md) - A 1.8 m player who steps up 0.5 m; the server simulates, clients predict; our own controller instead of a physics engine; flying is a server option.
* [Saving](saving.md) - The server saves each world as a full save plus a live journal of edits, with half-hourly backups; saves from another terrain generator are refused for now.
* [Changing the terrain generator](generator-changes.md) - Draft: old worlds keep the ground they were made with, while new ores can still be added to them wherever nobody has dug.
* [Mods, materials and generators](mods.md) - Bevy plugins register materials and terrain generators under permanent text ids, and worlds are adapted when the plugins change.
* [Mods as wasm modules](wasm-mods.md) - The engine stays native and all mods become wasm modules; also how they could use Bevy's entities and components, and which libraries exist.
