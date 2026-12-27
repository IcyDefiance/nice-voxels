# Review checklist

Every Rust file, in review order: what a file builds on mostly comes before it. See [SKILL.md](SKILL.md) for how to use this list, and run `status.sh` for progress.

- `- [ ] path`: not reviewed
- ``- [~] path, next: `item` ``: in progress
- `- [x] path @ hash`: reviewed, with the start of the `git hash-object` of the reviewed contents

## World crate: storage

- [x] crates/world/src/lib.rs @ 7f351cb06bdb
- [x] crates/world/src/material.rs @ 2aa1c3098f61
- [x] crates/world/src/packed.rs @ 495ed4400c2b
- [x] crates/world/src/chunk.rs @ fc853a6534e4
- [x] crates/world/src/positions.rs @ 11b0ef6c6fbe

## World crate: generators and meshing

- [x] crates/world/src/face_mask.rs @ 1c05b8ec479f
- [x] crates/world/src/source.rs @ 133f8b41330b
- [x] crates/world/src/generator.rs @ 06402af5c3fe
- [x] crates/world/src/bumps.rs @ be97ae9d0d54
- [x] crates/world/src/mesh.rs @ 3ccba6b6d66b
- [x] crates/world/src/lod.rs @ a3a0759264b7
- [x] crates/world/src/lod_tree.rs @ b4fc957b4bea

## World crate: editing

- [x] crates/world/src/edit.rs @ b77f9f9366e6
- [x] crates/world/src/diff.rs @ 2131e62b0bca
- [x] crates/world/src/edited.rs @ 551d3875adf5
- [x] crates/world/src/replay.rs @ 85f4a2cd56ec
- [x] crates/world/src/raycast.rs @ d18cf74e85fb

## World crate: player movement

- [x] crates/world/src/player/mod.rs @ ee9846c90a34
- [x] crates/world/src/player/feel.rs @ 8e28bc4cf270
- [x] crates/world/src/player/collision.rs @ 9596821e3247
- [x] crates/world/src/player/walk.rs @ c9641877c3a4
- [x] crates/world/src/player/place.rs @ 88da24ce8c1e
- [x] crates/world/src/player/tests.rs @ f9eaaeb82d00

## World crate: benchmarks

- [ ] crates/world/benches/scenes/mod.rs
- [ ] crates/world/benches/world.rs
- [ ] crates/world/examples/report.rs

## Mods

- [ ] crates/modding/src/lib.rs
- [ ] crates/base/src/lib.rs
- [ ] crates/base/src/blocks.rs
- [ ] crates/base/src/terrain.rs
- [ ] crates/base/benches/terrain.rs
- [ ] crates/mods/src/lib.rs

## Multiplayer crate: messages and connections

- [ ] crates/multiplayer/src/lib.rs
- [ ] crates/multiplayer/src/protocol.rs
- [ ] crates/multiplayer/src/replication.rs
- [ ] crates/multiplayer/src/link.rs
- [ ] crates/multiplayer/src/signals.rs

## Multiplayer crate: saving

- [ ] crates/multiplayer/src/save/mod.rs
- [ ] crates/multiplayer/src/save/format.rs
- [ ] crates/multiplayer/src/save/old.rs
- [ ] crates/multiplayer/src/save/backups.rs
- [ ] crates/multiplayer/src/save/files.rs
- [ ] crates/multiplayer/src/save/files/tests.rs
- [ ] crates/multiplayer/src/save/saver.rs
- [ ] crates/multiplayer/src/save/worlds.rs

## Multiplayer crate: server and client

- [ ] crates/multiplayer/src/movement.rs
- [ ] crates/multiplayer/src/prediction.rs
- [ ] crates/multiplayer/src/server.rs
- [ ] crates/multiplayer/src/client.rs

## Multiplayer crate: integration tests and measurements

- [ ] crates/multiplayer/tests/common/mod.rs
- [ ] crates/multiplayer/tests/movement.rs
- [ ] crates/multiplayer/tests/saving.rs
- [ ] crates/multiplayer/tests/untrusted.rs
- [ ] crates/multiplayer/tests/worlds.rs
- [ ] crates/multiplayer/examples/measure.rs
- [ ] crates/multiplayer/examples/measure_movement.rs
- [ ] crates/multiplayer/examples/measure_saving.rs

## Server program

- [ ] crates/server/src/main.rs
- [ ] crates/server/tests/stopping.rs

## Game: app and shared parts

- [ ] src/main.rs
- [ ] src/asset_tracking.rs
- [ ] src/audio.rs
- [ ] src/dev_tools.rs
- [ ] src/theme/mod.rs
- [ ] src/theme/palette.rs
- [ ] src/theme/interaction.rs
- [ ] src/theme/widget.rs

## Game: world and players

- [ ] src/session.rs
- [ ] src/voxel_world/mod.rs
- [ ] src/voxel_world/chunk_mesh.rs
- [ ] src/voxel_world/streaming.rs
- [ ] src/voxel_world/environment.rs
- [ ] src/voxel_world/benchmark.rs
- [ ] src/player/mod.rs
- [ ] src/player/controls.rs
- [ ] src/player/camera.rs
- [ ] src/players.rs
- [ ] src/editing/mod.rs

## Game: screens and menus

- [ ] src/screens/mod.rs
- [ ] src/screens/title.rs
- [ ] src/screens/loading.rs
- [ ] src/screens/gameplay.rs
- [ ] src/menus/mod.rs
- [ ] src/menus/main.rs
- [ ] src/menus/worlds.rs
- [ ] src/menus/join.rs
- [ ] src/menus/pause.rs
- [ ] src/menus/settings.rs
- [ ] src/menus/credits.rs

## Ideas for later

- `crates/multiplayer/src/save/old.rs`: drop the conversion of version 1 saves, its stored world and its tests, as worlds needn't keep opening before 1.0. Decide it when reviewing the saving files.
- `crates/world/src/face_mask.rs`: once `u64::deposit_bits` and `extract_bits` are stable in Rust, they can replace `spread_bits` and `compact_bits`.
- `crates/world/src/mesh.rs`: `ChunkMesher::quads` returns its lists in the order of the meshing library. Asking for the quads of a `Face` would be clearer. Decide it when reviewing `src/voxel_world/chunk_mesh.rs`, which uses them most.
- Lower `MAX_JOIN_CHUNKS` in `protocol.rs`: a bad server can send about a million chunks with one
  changed voxel each, and each takes about 58 KB once it's built. It also limits how much players can
  build on honest servers.
