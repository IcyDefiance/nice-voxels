# Decisions

* [Native desktop only](native-only.md) - The game targets Linux, Windows and macOS; web (wasm) builds were dropped.
* [Pinned Rust toolchain](pinned-toolchain.md) - One nightly, set in rust-toolchain.toml, used by the dev shell and CI alike.
* [UI approach](ui-approach.md) - Player UI on Bevy's built-in bevy_ui, widgets and BSN; bevy_egui for dev tools; machine screens render UI to a texture.
