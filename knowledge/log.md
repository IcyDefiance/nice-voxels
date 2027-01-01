# Directory Update Log

## 2027-01-01

* **Saving**: The docs of [`files.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/crates/multiplayer/src/save/files.rs) explain in which order a world's files are written, and [why a crash is safe](/tech/saving.md#crash-safety). On Windows, [a power cut might not be](/tech/saving.md#known-limits).
* **Saving**: Mods can [save components](/tech/writing-a-mod.md#saving). [Why it works this way](/decisions/mods.md#data-of-mods), also when a mod is removed or changes its format.
* **Saving**: A crash of the server loses about [the last second](/decisions/saving.md#decision), so that edits and what mods save always match. Journals above 64 MiB are merged early.
* **Code**: Docs in the code explain how it works. Why another library or design wasn't chosen goes in this folder, as [CODE_STANDARDS.md](https://github.com/IcyDefiance/nice-voxels/blob/main/CODE_STANDARDS.md) now says.
* **Modding**: Messages of mods are always reliable for now. [Why, and when to change that](/decisions/mods.md#messages-and-components-of-mods).

## 2026-12-31

* **Modding**: Mods can send [messages and components of their own](/tech/writing-a-mod.md#messages-and-components) between the server and clients.
* **Modding**: Mods refer to materials with [constants](/decisions/mods.md#materials) from the crate of the mod that adds them, instead of typing the ids.
* **Modding**: Mods stay Bevy plugins. Running them as wasm modules was tried with the hills and [dropped](/decisions/wasm-mods.md): it was fast enough, but not worth the effort.
* **Code**: The rules for writing code, from the walkthrough of all existing code, are in [CODE_STANDARDS.md](https://github.com/IcyDefiance/nice-voxels/blob/main/CODE_STANDARDS.md).
* **Vision**: Whether machines run with no player near, and whether they belong to players or teams, are [open questions](/vision/game-vision.md#open-questions).
* **Saving**: Single backups can be [deleted from the menu](/tech/saving.md#restoring-a-backup), also damaged ones.

## 2026-12-30

* **Saving**: Backups can be [restored from the list of worlds](/tech/saving.md#restoring-a-backup), also for a world that can't be played. The world as it was becomes a backup too, and files that can't be read aren't in the way. The steps for doing it by hand now move the journal away, as restoring the newest backup next to it changed nothing.
* **Saving**: A backup that someone named by hand, without the usual zeros in its time, no longer makes every later backup report a failure.

## 2026-12-29

* **Networking**: A world can have at most [65,536 edited chunks](/tech/networking.md#untrusted-input). The server refuses edits in further chunks, instead of letting the world get too large to join.
* **Building**: Clicks only edit while the cursor is locked, so clicking on the game's window to return to it [no longer digs](/decisions/building-controls.md).
* **Player movement**: Other players [move evenly](/tech/player-movement.md) instead of speeding up and slowing down with each update. Corrections of your own place by more than 3 m show at once.
* **Engine**: Wrong command-line flags are explained on the title screen. Esc cancels loading, and [every menu](/tech/engine.md#app-structure) goes back in the same way.
* **Engine**: Menu buttons only react to the left mouse button, and report it with Bevy's `Activate` event. A missing asset no longer keeps the [loading screen](/tech/engine.md#app-structure) open forever.
* **Networking**: The server program reads its flags with `clap`, so a flag without its value is an error instead of taking the next flag as the value.

## 2026-12-28

* **Networking**: Joining a world with many edits is [about 40% faster](/tech/networking.md#measurements), as the server compares chunks with the terrain on all threads.
* **Saving**: The [measurements](/tech/saving.md#measurements) are up to date. Loading takes a third to a tenth of the time it took on 24 December.
* **Networking**: Refused clients can no longer stay connected by [saying hello again](/tech/networking.md#untrusted-input). A client keeps a limited number of edits while joining, and applies them on other threads instead of freezing the game.

## 2026-12-27

* **Saving**: Worlds in save format 1 are [no longer converted](/tech/saving.md#older-versions) but refused, as worlds needn't keep opening until 1.0.
* **Saving**: Save format 3 stores the owner's position without rounding, has no unused material numbers, and gives each save a random id. A journal can no longer be used with the wrong save after going back to a backup. Worlds in format 2 are refused.
* **Saving**: Logging out no longer cuts off the last save. It sends two signals, and the second one ended the program at once.
* **Saving**: Backups are real copies. They used to be hard links to `world.save`, so copying an older backup over it also changed the newest one.
* **Saving**: A backup can be [put back](/tech/saving.md#restoring-a-backup) next to a damaged journal, and links in a world's folder no longer make the game write into other files.
* **Saving**: A failed backup is tried again every minute, while new saves go on as usual. A disk error right after a new save replaced the old one no longer sends later edits to the old journal.
* **Saving**: The pause menu no longer says that the world isn't being saved when only a backup failed.
* **Saving**: `--world` no longer makes a new world when the existing one can't be read, or when the name has spaces around it.
* **Saving**: After a crash of the server, the title screen says whether the world was saved. It used to say that the last changes were lost, though they weren't.
* **Player movement**: After up to two seconds without a connection, the server [catches up at once](/tech/player-movement.md). After more than one second, it used to stay behind for up to 100 seconds.

## 2026-12-26

* **Voxels**: Loading a world and merging saves [run on rayon](/tech/voxel-storage.md) instead of threads of our own. Loading 100,000 edits within 100 m takes about 33 instead of 160 ms, as each chunk now works out the coarse voxels above it by itself. Rebuilding a joined world also needs far less memory when whole chunks were changed: 0.2 instead of 2.6 GB for 300 of them.

## 2026-12-25

* **Voxels**: `Voxel` is a type of its own instead of another name for `u16`, so material numbers can't be mixed up with others; see [materials](/decisions/mods.md#materials). Saves, messages and speed stay the same.
* **Voxels**: `ChunkPos` is a type of its own instead of another name for `IVec3`, so chunk and voxel positions can't be mixed up. `VoxelPos` stays a plain vector, as it's mostly used for vector maths.
* **Voxels**: Removed `World`, a plain map of chunks that only tests and benchmarks used, and its own way of meshing. The [benchmarks](/tech/voxel-storage.md#results) now mesh as the game does.
* **Voxels**: The sides of a chunk are a `Face` with named methods, instead of numbers from 0 to 5.
* **Voxels**: `FaceMask` is a type of its own instead of an array of numbers. `FaceMask::from_fn` makes one from a test for each voxel, so generators don't need to know how it's stored.
* **Voxels**: The size of a voxel is written once, as `VOXEL_SIZE` in the world crate, instead of in three places.
* **Rendering**: A chunk that loads late is no longer drawn next to one that's [two levels finer](/tech/world-rendering.md), which could leave gaps for a moment.
* **Mods**: Terrain generators must [read single voxels themselves](/tech/writing-a-mod.md#what-must-stay-the-same). The method used to build a whole chunk for each voxel if a generator left it out, so with the guide's example, one walking player took 14 ms of every 16.7 ms tick.
* **Mods**: Finding what is solid around a chunk reads single voxels by default instead of building up to 33 whole chunks. With the guide's example that takes 0.05 to 0.18 ms instead of 1.2 to 4.1 ms.
* **Saving**: Until 1.0, changes may [stop existing worlds from opening](/decisions/saving.md). The first one: a generator's [fingerprint](/decisions/mods.md#generators) is now a hash of voxels instead of stored chunks, so storage can change freely. Worlds saved in format 2 before this are refused.

## 2026-12-24

* **CI**: Tests run with light optimization, which makes them several times as fast; see [the measurements](/tech/dev-environment.md#ci-build-settings).
* **Mods**: Added a [design for mods](/decisions/mods.md): plugins register materials and terrain generators under permanent text ids, and each world keeps its own list of material numbers. The server program moved to its own crate, `crates/server`, and plugins now register materials and terrain generators: today's eight materials and hills are in `crates/base`. Whether a material exists and whether players can place it are separate checks.
* **Walking**: Players walk, jump and crouch, with gravity and collision, and flying is a toggle that a server can forbid. Added the [player movement decision](/decisions/player-movement.md) (the server simulates and clients predict, our own controller, staying with bevy_replicon) and [how it works](/tech/player-movement.md), with measurements and known limits. Reach is now checked against the server's own positions, and placing into a walking player is refused. Flying stays and becomes a permission later, and players should come to block each other.
* **Mods**: Added [a guide to writing a mod](/tech/writing-a-mod.md). Joining a server now needs the same game and version, and works with any generator that both sides have. With that, [the mods design](/decisions/mods.md) is complete and no longer a draft.
* **Mods**: Worlds keep working when a mod's materials [come, go or are renamed](/tech/saving.md#changed-mods). Missing ones show as magenta placeholders, and the server sends clients the world's material list.
* **Mods**: A material's number is now [the same in every world](/decisions/mods.md#materials) and follows from the plugins. A world saved with other numbers is [renumbered when it's opened](/tech/saving.md#changed-mods), and its original is kept. Materials whose mod is gone are replaced by "Missing" for good, instead of placeholders that could come back. The server sends a hash of the materials instead of a list.
* **Saving**: Save format 2 holds a world's materials and generator by id. Worlds in format 1 are [converted when opened](/tech/saving.md#older-versions), and their originals are kept.
* **Saving**: Worlds are saved by the server, and can be created, chosen and deleted from the menu or by name on the command line. Added the [saving decision](/decisions/saving.md) (a full save plus a live journal, half-hourly backups, only the owner's position) and [how it works](/tech/saving.md), with measurements, known limits and how to restore a backup. How machines are saved is an open question there.
* **Terrain**: Added a [draft on changing the generator](/decisions/generator-changes.md), so that updates can add ores to existing worlds without moving the ground.

## 2026-12-23

* **Multiplayer**: Players can host, join by address, or run a server program, and see each other and each other's edits. Single-player uses the same server. Added the [networking decision](/decisions/networking.md) (bevy_replicon over QUIC, own edits shown at once) and [how it works](/tech/networking.md), with measurements and known limits. The [server-authoritative design](/tech/server-authority.md) is no longer a draft.
* **Voxels**: Edits no longer leave a one-voxel step in distant terrain. A coarse voxel keeps the generated terrain wherever edits make no difference to it; see [voxel storage](/tech/voxel-storage.md#editing). Coarse chunks now depend only on the full-detail voxels, which settles what a joining client or a save needs in the [server-authoritative draft](/tech/server-authority.md).

## 2026-12-21

* **Editing**: The world can be edited in the game, in 1 m blocks and 0.25 m voxels. Added the [building controls](/decisions/building-controls.md) decisions (locked cursor, left click removes, right click places, Tab, keys 1-8, 4.5 m reach, placing fills only air, no undo yet).
* **Voxels**: Added [editing](/tech/voxel-storage.md#editing) to voxel storage, with edit timings: a 1 m block at an 8-chunk corner applies and remeshes in 234 µs on all threads, and every edit shows in the next frame. Chunk generation and mesh building got faster on the way.
* **Rendering and multiplayer**: [World rendering](/tech/world-rendering.md#edits) explains how edits remesh without gaps. [Multiplayer](/decisions/multiplayer.md) and the [server-authoritative draft](/tech/server-authority.md) record the single command path and what editing showed about it.

## 2026-12-20

* **World rendering**: The game now draws the voxel world. Added [world rendering](/tech/world-rendering.md) with GPU measurements out to 16.4 km, and a recommendation to stay with ordinary Bevy meshes.
* **Decisions**: Added [view distance](/decisions/view-distance.md), [machine placement](/decisions/machine-placement.md) and [multiplayer](/decisions/multiplayer.md). Added a draft of a [server-authoritative design](/tech/server-authority.md).
* **Voxels**: Added the [two-scale building](/decisions/two-scale-building.md) decision (0.25 m voxels, building in 1 m blocks or single voxels) and [voxel storage and meshing](/tech/voxel-storage.md), with the 62³ chunk choice and the first benchmark results.
* **UI approach**: Added the [UI approach](/decisions/ui-approach.md) decision: built-in Bevy UI for the game, bevy_egui for tools, render-to-texture for screens on machines.
* **Initialization**: Created the bundle with the game vision, the native-only and pinned-toolchain decisions, and notes on the engine and development environment.
