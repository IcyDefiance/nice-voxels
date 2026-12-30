# Review checklist

Every Rust file, in review order: what a file builds on mostly comes before it. See [SKILL.md](SKILL.md) for how to use this list, and run `status.sh` for progress.

- `- [ ] path`: not reviewed
- ``- [~] path, next: `item` ``: in progress
- `- [x] path @ hash`: reviewed, with the start of the `git hash-object` of the reviewed contents

## World crate: storage

- [x] crates/world/src/lib.rs @ 201e4f135f11
- [x] crates/world/src/material.rs @ 233c025fcbaf
- [x] crates/world/src/packed.rs @ 495ed4400c2b
- [x] crates/world/src/chunk.rs @ 94757e42c24f
- [x] crates/world/src/positions.rs @ 88dec0bb99b2

## World crate: generators and meshing

- [x] crates/world/src/face_mask.rs @ 374701ad2ee5
- [x] crates/world/src/source.rs @ 987633d4957d
- [x] crates/world/src/generator.rs @ 43653a1d1940
- [x] crates/world/src/bumps.rs @ 14c40e18633c
- [x] crates/world/src/mesh.rs @ ebd73577f3b3
- [x] crates/world/src/lod.rs @ a3a0759264b7
- [x] crates/world/src/lod_tree.rs @ a05f7eb1b7d2

## World crate: editing

- [x] crates/world/src/edit.rs @ 3debfaab8da3
- [x] crates/world/src/diff.rs @ 2131e62b0bca
- [x] crates/world/src/edited.rs @ 074464f47f16
- [x] crates/world/src/replay.rs @ 7236608c6cd1
- [x] crates/world/src/raycast.rs @ 0c6aec05250d

## World crate: player movement

- [x] crates/world/src/player/mod.rs @ ee9846c90a34
- [x] crates/world/src/player/feel.rs @ 8e28bc4cf270
- [x] crates/world/src/player/collision.rs @ cb8a922e2dce
- [x] crates/world/src/player/walk.rs @ 141e84cd836b
- [x] crates/world/src/player/place.rs @ 39317fe47d30
- [x] crates/world/src/player/tests.rs @ 7b315505c61b

## World crate: benchmarks

- [x] crates/world/benches/scenes/mod.rs @ 3a26963c4924
- [x] crates/world/benches/world.rs @ f766cc23ebf9
- [x] crates/world/examples/report.rs @ e343fb30bceb

## Mods

- [x] crates/modding/src/lib.rs @ e262ec8fb1ef
- [x] crates/base/src/lib.rs @ dd9332538040
- [x] crates/base/src/blocks.rs @ 09dbd3287e74
- [ ] crates/base/src/terrain.rs
- [x] crates/base/benches/terrain.rs @ 41db324d9caf
- [x] crates/mods/src/lib.rs @ 92301973b52d

## Multiplayer crate: messages and connections

- [x] crates/multiplayer/src/lib.rs @ f6cfb5fad754
- [x] crates/multiplayer/src/protocol.rs @ 4b3cbba2f156
- [x] crates/multiplayer/src/replication.rs @ d85450c71b37
- [x] crates/multiplayer/src/link/mod.rs @ abd57581242c
- [x] crates/multiplayer/src/link/server.rs @ 4bade56941a3
- [x] crates/multiplayer/src/link/client.rs @ c5dd1a6eea23
- [x] crates/multiplayer/src/signals.rs @ 354804269881

## Multiplayer crate: saving

- [x] crates/multiplayer/src/save/mod.rs @ f41512060bd8
- [x] crates/multiplayer/src/save/format.rs @ 0120ee450698
- [x] crates/multiplayer/src/save/backups.rs @ 55908781c883
- [x] crates/multiplayer/src/save/files.rs @ a9ec70276423
- [x] crates/multiplayer/src/save/files/tests.rs @ 01ffde4fbb85
- [x] crates/multiplayer/src/save/files/tests/damage.rs @ 53c40689afac
- [x] crates/multiplayer/src/save/files/tests/materials.rs @ 63a06a15abed
- [x] crates/multiplayer/src/save/files/tests/restoring.rs @ 54d7c8fcad51
- [x] crates/multiplayer/src/save/saver.rs @ ccf2541c7171
- [x] crates/multiplayer/src/save/worlds.rs @ 51d55871d3e5

## Multiplayer crate: server and client

- [x] crates/multiplayer/src/movement.rs @ 682ca3da72ce
- [x] crates/multiplayer/src/prediction.rs @ bb01e1ec76a3
- [x] crates/multiplayer/src/server.rs @ 49ff19de2ff8
- [x] crates/multiplayer/src/server/joining.rs @ 4e934ecf29c6
- [x] crates/multiplayer/src/server/playing.rs @ b041b492a6ec
- [x] crates/multiplayer/src/server/thread.rs @ 65ab2b997abf
- [x] crates/multiplayer/src/server/world.rs @ 5e600a5339cf
- [x] crates/multiplayer/src/client.rs @ 5d83e2a79bca
- [x] crates/multiplayer/src/client/joining.rs @ 8d11a7fe13a3

## Multiplayer crate: integration tests and measurements

- [x] crates/multiplayer/tests/common/mod.rs @ ae56d59ac5c4
- [x] crates/multiplayer/tests/movement.rs @ dacb96910fdc
- [x] crates/multiplayer/tests/saving.rs @ 15f999088667
- [x] crates/multiplayer/tests/untrusted.rs @ a821ed96c2ed
- [x] crates/multiplayer/tests/worlds.rs @ f95009b47730
- [x] crates/multiplayer/examples/measure.rs @ 990f7385bfc5
- [x] crates/multiplayer/examples/measure_movement.rs @ 8925197508e8
- [x] crates/multiplayer/examples/measure_saving.rs @ bcd3230a9db2

## Server program

- [x] crates/server/src/main.rs @ 630ba41b8de6
- [x] crates/server/tests/stopping.rs @ b4b37efa0236

## Game: app and shared parts

- [x] src/main.rs @ 78b1ab098620
- [x] src/flags.rs @ 7726b9e0310e
- [x] src/asset_tracking.rs @ b7f2c2d21979
- [x] src/audio.rs @ 487cebacacbe
- [x] src/dev_tools.rs @ a65af3cd38dc
- [x] src/theme/mod.rs @ d46d64e57b04
- [x] src/theme/palette.rs @ 6d8ae22ecd38
- [x] src/theme/interaction.rs @ da9a02ee6235
- [x] src/theme/widget.rs @ 6bcf1fd0e845

## Game: world and players

- [x] src/session.rs @ eb369ac129ce
- [x] src/voxel_world/mod.rs @ a9d8f0a65652
- [x] src/voxel_world/chunk_mesh.rs @ d4cbc7a8e01e
- [x] src/voxel_world/streaming.rs @ 805eaf556a11
- [x] src/voxel_world/environment.rs @ 315ec05b405a
- [x] src/voxel_world/benchmark.rs @ 98eae7e2a43d
- [x] src/player/mod.rs @ ff6d0d9e4cdf
- [x] src/player/controls.rs @ 9a3ea4dd2db1
- [x] src/player/camera.rs @ c9498c7cb1af
- [x] src/players.rs @ 895153c0557e
- [x] src/editing/mod.rs @ 99667cb737a0
- [x] src/editing/hud.rs @ 493cb51b1466

## Game: screens and menus

- [x] src/screens/mod.rs @ 3d549b46eb85
- [x] src/screens/title.rs @ b379aeaf3b95
- [x] src/screens/loading.rs @ be441aed8dc0
- [x] src/screens/gameplay.rs @ 4b9c737514f3
- [x] src/menus/mod.rs @ 734361580a4e
- [x] src/menus/main.rs @ 0258d10631fd
- [x] src/menus/worlds.rs @ db961f696d71
- [x] src/menus/join.rs @ b6ac2f5fd46e
- [x] src/menus/pause.rs @ 500f73fb9737
- [x] src/menus/settings.rs @ 906097e9b239
- [x] src/menus/credits.rs @ 3102ddf1c050

## Ideas for later

- `crates/world/src/face_mask.rs`: once `u64::deposit_bits` and `extract_bits` are stable in Rust, they can replace `spread_bits` and `compact_bits`.
- `crates/multiplayer/src/client.rs`: a bad server can fill a client's memory once it's playing: with edits in new places all the time, or with valid replicon messages such as endless players, or new values for a tick that never comes, which replicon keeps. The edits need a limit on the size of a whole world, so decide it together with `MAX_JOIN_CHUNKS` (below).
- Make everything a mod, including things like the world crate.
- `crates/world/src/player/`: maybe make it a crate and a mod of its own.
- `crates/base/src/terrain.rs`: probably make it a crate of its own. It's a mod already. The terrain will be replaced soon, so its review is skipped.
- Only load the edits in view, and on the server those in view of any player. Now every edited chunk is always in memory: in the server's world, again as differences for saving, and in each client's world, as joining sends all of them however far away. Far away, only the coarse levels are needed, but those are worked out from full detail and aren't saved. So this needs a save that can be read in parts, and sending chunks as players move. Saving every level of detail as well would let the server read from the disk only the levels that some player can see. Consider a database such as SQLite for finding and replacing single chunks in a file; each chunk in it can still be encoded with postcard. `knowledge/decisions/saving.md` has measurements of redb, which was hardly faster than rewriting the save and made a file five times as big.
- Machines should keep running when no player is near. Ideally the server loads only the logical machine, without its mesh or its whole chunk.
- Machines could belong to a player or a team, so that a server can pause them while nobody of the team is logged in. That needs accounts.
- `MAX_JOIN_CHUNKS` in `crates/multiplayer/src/protocol.rs`: find out how reasonable it is, and whether servers are likely to have that many edited chunks. Loading only the edits in view (above) would remove the need for it, or make it much smaller.
- Restore a backup from the list of worlds, instead of copying files by hand as `knowledge/tech/saving.md` describes. It could show when each backup was made, set the current save and journal aside first so that it can be undone, and offer it when a world is damaged and won't open. `backups::list` already returns the times.
- Consider other UI libraries for the menus, such as `bevy-react`, before building much more UI, like restoring backups (above).
- `src/menus/settings.rs`: save the settings, as they're forgotten when the game closes. Best done once there are more of them, such as mouse speed and view distance. It needs a decision on where to keep the file.
