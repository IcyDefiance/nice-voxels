---
type: Decision
title: "Mods, materials and generators"
description: "Bevy plugins register materials and terrain generators under permanent text ids; worlds are renumbered when they are opened, and materials whose mod is gone are replaced for good."
tags: [modding, materials, terrain, saving, multiplayer]
generated:
  by: claude-code/claude-opus-5-6
  at: "2027-01-01T21:07:41Z"
---

# Status

All of this is built: first in the seven pull requests under [the order of the work](#order-of-the-work), then changed as described in [the first design](#the-first-design). [Writing a mod](/tech/writing-a-mod.md) explains how to use it. Decided by the maintainer on 2026-12-24:

* Mods are Bevy plugins compiled into the game, so there is no runtime loading or sandbox. Decided again on 2026-12-31, after [trying wasm modules](/decisions/wasm-mods.md).
* A world whose mod was removed still loads. Its materials are replaced by one called "Missing", which players can remove. They don't come back if the mod returns; only the copy of the original world still has them.
* Clients must have the same materials as the server. Refusing any other build is fine.
* Servers and clients come in pairs, made from the same plugins. A mismatch only needs a general message, not a list of what differs.
* The work is split into small pull requests.
* Old saves are backed up and converted when opened, by a basic migration system. This was built, and [removed](#migrations) on 2026-12-27.
* Ids start with `base:` for what basically every game on this platform will have, and with `nice:` for what belongs to Nice Voxels itself. Everything so far is `base:`.
* There won't be more materials to pick from until there is something like an inventory, so the controls stay as they are.

The rest was proposed in this page, and merged with those pull requests.

# Materials

* A plugin registers each material with a permanent text id such as `my_mod:copper_ore`, a display name, a colour, and whether players can place it.
* Voxels stay 16 bits, in a type of their own, `Voxel`, so a plain number can't be used as a material by accident. **A material's number is its place in the registry,** so it follows from the plugins and their order. 0 is air, and 1 is [Missing](#missing-materials).
* A save has the list of ids that its numbers stood for. If that differs from the registry when the world is opened, [every number in it is changed](/tech/saving.md#changed-mods).
* An id is `mod:name`, in lower-case letters, digits and `_`, at most 64 bytes. There can be at most 16,383 materials. Their numbers take two bytes in a message, and with three, the changes in a single chunk might not fit in one.

**Mods refer to each other's materials with constants,** such as `blocks::STONE`, and depend on each other's crates for that. Decided by the maintainer on 2026-12-31, so that a typo doesn't compile. Before, they typed the ids, and a mistake showed at startup. `MaterialId` is a type of its own that checks its form when compiling. Saves still hold text, and a mod's plugin can still be missing from the game, so the check at startup stays.

"Does it exist?" and "may a player place it?" become separate checks:

| Where | Check |
| --- | --- |
| An edit a client asks for | Placeable |
| Edits from the server, the journal, chunk differences | Exists |

The journal needs the looser check. It can hold the placing of a material that players could place then but can't now, and the strict check would call that journal damaged.

# Missing materials

Every registry has the material `base:missing`: solid, bright magenta, and not for players to place. When a world is opened, it replaces every material that no plugin registered. All of them become the same one, so nothing has to be kept or sent for them. The original world is copied first, and the player is told which materials were replaced and where the copy is.

The risk is opening a world by mistake with a build that lacks a mod. The copy has everything, but not what is built afterwards. If that turns out to happen, the game could ask first.

# Generators

* A plugin registers a generator with a text id such as `base:hills`, the ids of the materials it uses, and a function that builds it from the seed, the relief and the numbers of those materials.
* **An id promises the same output forever.** A generator that changes after a release gets a new id, and the old one stays in the code. This fits the fixed shapes in [the generator draft](/decisions/generator-changes.md); its additions are not part of this work, and would be a new section in the save.
* **The fingerprint is worked out while running,** from the voxels of sample chunks around the ground, instead of being typed in. How chunks are stored makes no difference. It covers the generator's own order of materials, not their ids or numbers, so renaming a material doesn't change it. It can't be forgotten, and it also notices two computers that calculate differently. It can miss a change to something rare that isn't in the samples. For today's hills it takes about 23 ms, once, when it's first needed.
* A world records its generator's id and fingerprint. If the generator is missing or its fingerprint differs, the world is refused with a message naming it, and its files stay as they are. A replacement can't help here: the save holds only what differs from the terrain.
* New worlds use the default generator, set in the list of mods. Choosing one in the menu can wait until there are several.

# Registering

* `app.register_material(..)` and `app.register_generator(..)`, in the plugin's `build`. The registry is a plain struct in the world crate; these are a thin wrapper.
* It is frozen when Bevy calls `finish`, after every plugin's `build`. So plugins can come in any order. Their order decides the order of materials in the palette, and their numbers. Changing it only means that worlds are renumbered when they are next opened.
* A repeated or badly formed id, a generator using an unregistered material, or registering too late stops the program at startup with a message naming the id.
* **The game and the server are separate Bevy apps,** even when playing alone. Both add the same list of mods, so later a mod can also add systems to the server. Colours are plain data, so the server needs no rendering.

# Where the code goes

| Crate | Contents |
| --- | --- |
| `crates/world` | Voxels, plus the registry. No Bevy, no built-in terrain, and no materials but Missing. |
| `crates/modding` | The functions that register content, and the freezing: what a mod depends on. |
| `crates/multiplayer` | The server and the client's side of the connection. Mods that send something depend on it too. |
| `crates/base` | Two plugins: base blocks (today's eight materials) and base terrain (today's hills). |
| `crates/mods` | What the game is made of: its name, version, list of plugins and default generator. Adding a mod means adding a line here. |
| `crates/server` | The server program, moved out of `crates/multiplayer`. |

The server program moved because it needs every mod, and a mod with machines will need `crates/multiplayer`. Cargo doesn't allow that circle. The world crate's own tests get a small bumpy generator to replace the hills.

# Saving

* Save format 2 adds a section with the material list, and the generator's id in the header.
* **New numbers reach the disk before they are used.** If opening a world changes its numbers, the old save is backed up and a new one written before play starts. Otherwise a crash could leave a journal with numbers that mean something else in its save.

# Migrations

There are none until 1.0, as [existing worlds needn't keep opening](/decisions/saving.md) before that. A save in another format is refused.

The first design converted each old version to the next one when a world was opened, and did so for version 1. The maintainer had it removed on 2026-12-27; [Saving](/tech/saving.md#older-versions) says where the code is.

# Renaming a material

A plugin says `app.rename_material("my_mod:old", NEW)`. When a world is opened, the old id in its list leads to the new material's number.

* **No version number is needed.** The rename does nothing if the old id isn't in the list, so it can run every time and stay in the plugin for good. The save format's version belongs to the game, and mods come and go independently of it.
* **Both ids may be in the list,** if the world was played with both materials. They become one.
* Renames can follow each other, as in a to b to c. A circle, a new id that isn't registered, or an old id that still is stops the program at startup.
* Everything saved later, such as items and machines, should refer to materials by number too, and be renumbered in the same step. Then one rename covers all of it.
* What mods save has [versions](#data-of-mods) instead, as its id never changes.

# Data of mods

Decided by the maintainer on 2027-01-01, for [issue 58](https://github.com/IcyDefiance/nice-voxels/issues/58). [Writing a mod](/tech/writing-a-mod.md#saving) explains how to use it.

* **Mods save components,** as they already keep their things on entities to replicate them. Each kind has its own id, so there's no section for a mod as a whole.
* **Saving and replicating are separate.** A component can do both, either or neither.
* **The data of a removed mod is deleted,** after a copy of the world is made, like its materials. If it were kept, its material numbers would go out of date.
* **An id never changes, and the format has a version number.** Giving a new format a new id would need no versions, and work like renaming a material. But ids may be used elsewhere later, such as in scripts that players write for something like command blocks, and those would break.
* **Each old version is converted straight to the current one,** by one function. Steps from each version to the next would need every old type to stay complete, and a mod can still do that inside its function.
* **Each component lists its material numbers,** in a function that has no default, so it can't be forgotten. Finding them automatically would take a wrapper around all of serde, or Bevy's reflection on every type.
* **References to entities can't be saved yet.** Mods use positions or ids of their own, as in messages. It can be added later without changing what's there.
* **Resources are refused.** In Bevy 0.20 they're components too, but Bevy drops a loaded one if the plugin already added its own. An entity does the same job.
* **Values that can't be loaded again crash debug builds** when they're saved. Checking in release builds too would mean reading every saved component again, for mistakes that a mod's author can find.

# Multiplayer

* **The client's hello carries the game's name and version,** next to the protocol version and replicon's own hash.
* If the name differs, the player reads "This client wasn't made for this server." If anything else does, "This client is not the same version as the server."
* **Changing a game's plugins means raising its version.** Two development builds may differ and still have the same version, though. So the server also sends the id and fingerprint of the world's generator, and a hash of all its materials. A client that can't match them leaves with the second message.
* With that, client and server have the same numbers, and no list has to be sent.
* This changed the layout of the hello, so builds from before it can't be told why they are refused. There had been no releases yet. It must not change again.

## Messages and components of mods

Built on 2026-12-31, for [issue 56](https://github.com/IcyDefiance/nice-voxels/issues/56). [Writing a mod](/tech/writing-a-mod.md#messages-and-components) explains how to use it.

* **Registering only fills a queue,** which is emptied when the app finishes. Replicon numbers channels in the order of registration, so this keeps the numbers of `Hello` and `Goodbye`, whatever the order of the plugins. It also lets mods register before replicon is there. Panicking if a mod is added too early was considered on 2027-01-01, but `registered_by` runs the mods without any networking, so they would panic there too.
* **They're Bevy messages and components,** used with replicon's own types, which `mods.rs` exports again. A layer of our own would hide replicon, but every mod would have to learn it.
* **The mod gives a limit per second for each message from clients,** so nobody forgets it. A client can send 5 seconds' worth at once, as a slow connection can deliver many together. The server drops the rest and logs it once, instead of disconnecting the client.
* **Sizes are checked in memory too,** not only over QUIC, so that a mod can't work alone and fail with others.
* **Several mods may replicate the same component,** such as one of Bevy's, as it means the same thing each time. A message belongs to one mod.
* **Each type has a channel of its own,** so there's no order between types. One channel for everything would keep the order, but needs a format of our own, and a large message would hold up all others. There can be about 250 types in each direction.
* **Mods' messages are always reliable.** Unreliable ones would suit voice chat, or where a player aims many times a second. But they get lost, arrive in the wrong order and must fit in a packet, and such mistakes don't show on one's own computer. An option for it can be added once a mod needs it, without breaking others.

# Untrusted lists

From a save: at most 16,383 ids, each well formed and at most 64 bytes, and none twice. An id may be empty, for a number that isn't used; [the first design](#the-first-design) wrote those. Every number in chunks and edits must be in the list, or the world is refused. A server sends no list, but every number it sends must be in the registry.

# Order of the work

Seven pull requests, each working by itself and building on the one before. Mods other than `base` are safe to add and remove after the fifth when playing alone, and after the last when playing with others.

1. **Server program:** this page, and moving the program to `crates/server`. Nothing changes for players.
2. **Materials:** the registry, a world's list, the split checks, and the new crates with base blocks. Saves and messages stay the same, as the eight keep their numbers.
3. **Terrain:** generators are registered, hills move to `crates/base`, and the fingerprint is worked out while running.
4. **Save format 2:** the material list, the generator's id, and the migration from version 1. An unknown id is still refused.
5. **Changing mods:** placeholders, and adding new materials to existing worlds. The server also sends the world's material list, as clients would show the wrong materials otherwise, even when playing alone.
6. **Renames** of materials.
7. **Joining:** the game's name and version, and the generator. Also a page on writing a mod.

# The first design

Until a review on 2026-12-24, each world kept its own numbers. New materials went to the end of its list, a missing material kept its id and number behind a placeholder until its mod returned, and the server sent the list to clients. That was built first, and step 5 above describes it.

Clients are made from the same plugins as the server, so all that kept them from knowing the numbers was each world's history. Renumbering a world when it's opened removes that. Adding, renaming and removing materials became one step, and the list no longer has to fit in a message. In return, changing the plugins rewrites each world once, and missing materials are lost.

# Open questions

* Settings of a generator's own, beyond seed and relief.
* Textures and other rendering for materials.
