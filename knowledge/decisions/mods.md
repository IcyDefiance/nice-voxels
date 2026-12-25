---
type: Decision
title: "Mods, materials and generators"
description: "Draft: Bevy plugins register materials and terrain generators under permanent text ids; each world keeps its own table of numbers, and shows a placeholder for materials whose mod is gone."
status: draft
tags: [modding, materials, terrain, saving, multiplayer]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-25T03:36:27Z"
---

# Status

All but the last pull request under [the order of the work](#order-of-the-work) are done: plugins register materials and terrain generators, saves hold both by id, and a mod's materials can come, go and be renamed. The changes to joining aren't built. Until they are, clients pick the generator themselves, so a world can only be played if its generator is the default one. Decided by the maintainer on 2026-12-24:

* Mods are Bevy plugins compiled into the game, so there is no runtime loading or sandbox.
* A world whose mod was removed still loads, shows a placeholder and keeps the data. Players can remove placeholders, and what is removed is gone even if the mod returns.
* Servers and clients come in pairs, made from the same plugins. A mismatch only needs a general message, not a list of what differs.
* The work is split into small pull requests.
* Old saves are backed up and converted when opened, by a basic migration system.
* Ids start with `base:` for what basically every game on this platform will have, and with `nice:` for what belongs to Nice Voxels itself. Everything so far is `base:`.
* There won't be more materials to pick from until there is something like an inventory, so the controls stay as they are.

The rest is a proposal.

# Materials

* A plugin registers each material with a permanent text id such as `my_mod:copper_ore`, a display name, a colour, and whether players can place it.
* Voxels stay `u16`. **Each world has its own list of ids, and a material's number is its place in that list.** 0 is air. New materials go at the end. Nothing is ever removed or moved, so numbers already in chunks and edits stay right.
* A list, rather than pairs of number and id, can't have gaps or give one number to two materials. Only repeated ids need a check.
* An id is `mod:name`, in lower-case letters, digits and `_`, at most 64 bytes. A world has at most 8,192 materials, so the list fits in one network message. That limit can be raised later.

"Does it exist?" and "may a player place it?" become separate checks:

| Where | Check |
| --- | --- |
| An edit a client asks for | Placeable |
| Edits from the server, the journal, chunk differences | Exists in the world's list |

The journal needs the looser check. It can hold the placing of a material whose mod has since been removed, and today's check would call that journal damaged.

# Placeholder

Done. An id in the world's list that no plugin registered is a placeholder. It is solid, bright magenta, and called "Missing: my_mod:copper_ore". Players can remove it but not place it. Saving keeps its id and number, so it becomes the real material again when the mod is back. Its name isn't shown anywhere yet, as the game doesn't name what a player looks at; the log lists the ids that are missing.

# Generators

* A plugin registers a generator with a text id such as `base:hills`, the ids of the materials it uses, and a function that builds it from the seed, the relief and the material numbers. A generator looks its numbers up once, when it is built.
* **An id promises the same output forever.** A generator that changes after a release gets a new id, and the old one stays in the code. This fits the fixed shapes in [the generator draft](/decisions/generator-changes.md); its additions are not part of this work, and would be a new section in the save.
* **The fingerprint is worked out while running,** from sample chunks around the ground, instead of being typed in. It covers the generator's own order of materials, not their ids or a world's numbers, so renaming a material doesn't change it. It can't be forgotten, and it also notices two computers that calculate differently. It can miss a change to something rare that isn't in the samples. For today's hills it takes about 30 ms, once, when it's first needed.
* A world records its generator's id and fingerprint. If the generator is missing or its fingerprint differs, the world is refused with a message naming it, and its files stay as they are. A placeholder can't help here: the save holds only what differs from the terrain.
* New worlds use the default generator, set in the list of mods. Choosing one in the menu can wait until there are several.

# Registering

* `app.register_material(..)` and `app.register_generator(..)`, in the plugin's `build`. The registry is a plain struct in the world crate; these are a thin wrapper.
* It is frozen when Bevy calls `finish`, after every plugin's `build`. So plugins can come in any order. Their order only decides the order of materials in the palette and the numbers in new worlds.
* A repeated or badly formed id, a generator using an unregistered material, or registering too late stops the program at startup with a message naming the id.
* **The game and the server are separate Bevy apps,** even when playing alone. Both add the same list of mods, so later a mod can also add systems to the server. Colours are plain data, so the server needs no rendering.

# Where the code goes

| Crate | Contents |
| --- | --- |
| `crates/world` | Voxels, plus the registry and a world's material list. No Bevy, and no built-in materials or terrain. |
| `crates/modding` (done) | The two `register` functions and the freezing: what a mod depends on. |
| `crates/base` (done) | Two plugins: base blocks (today's eight materials) and base terrain (today's hills). |
| `crates/mods` (done, except name and version) | What the game is made of: its name, version, list of plugins and default generator. Adding a mod means adding a line here. |
| `crates/server` (done) | The server program, moved out of `crates/multiplayer`. |

The server program moved because it needs every mod, and a mod with machines will need `crates/multiplayer`. Cargo doesn't allow that circle. The world crate's own tests get a small bumpy generator to replace the hills.

# Saving

* Save format 2 (done) adds a section with the material list, and the generator's id in the header.
* **New numbers reach the disk before they are used.** Done: if opening a world adds materials to its list, the old save is backed up and a new one written before play starts. Otherwise a crash could leave a journal with numbers whose meaning is lost.

# Migrations

Done for the first step; [saving](/tech/saving.md#older-versions) says how it works and how to add another.

* Each old format version keeps its own reader, and one function that turns its contents into the next version's. Opening an old world runs them in order, so a new format only needs one new step.
* The steps run in memory, on the save and its journal together. Only if the whole world loads is the original backed up and the new save written. If anything fails, the files stay as they are.
* The list of worlds reads old headers the same way. Old backups can be restored too, as they are converted when opened.
* A small save and journal of every old version are kept in the repository, and a test opens each.
* A save from a newer version of the game is still refused.
* **The first step, 1 to 2:** numbers 1 to 8 get the ids of today's materials (`base:stone`, `base:dirt`, `base:grass`, `base:snow`, `base:wood`, `base:brick`, `base:white`, `base:dark_grey`), and today's fingerprint becomes `base:hills`. Version 1 saves from earlier hills have another fingerprint, so they are still refused.

# Renaming a material

Done. A plugin says `app.rename_material("my_mod:old", "my_mod:new")`. When a world is opened, the old id in its list is replaced, and the world is saved again after a backup, as for any migration. Chunks and edits hold only numbers, so they usually stay as they are.

* **No version number is needed.** The rename does nothing if the old id isn't in the list, so it can run every time and stay in the plugin for good. The save format's version belongs to the game, and mods come and go independently of it.
* **Both ids may be in the list,** if the world was opened with the new material before the plugin declared the rename. Then the old number is changed to the new one in every chunk and journaled edit. The old number stays in the list with an empty id, unused, because later numbers can't move. It isn't given to another material later.
* Renames can follow each other, as in a to b to c. A circle, a new id that isn't registered, or an old id that still is stops the program at startup.
* Everything saved later, such as items and machines, should refer to materials by number too. Then one rename covers all of it.
* A mod that saves data of its own will need numbered migrations for that data. That can wait until one does.

# Multiplayer

* **The client's hello carries the game's name and version,** next to the protocol version and replicon's own hash that it has today. Materials and generators aren't compared one by one.
* If the name differs, the player reads "This client wasn't made for this server." If anything else does, "This client is not the same version as the server."
* **Changing a game's plugins means raising its version.** Between two development builds with the same version, a missing material shows as a placeholder. Different terrain would be worse, as players would walk on ground others don't see. So the server also sends the id and fingerprint of the world's generator, which the save has anyway, and a client that can't match them leaves with the second message.
* The server sends the world's material list (done), as the numbers differ between worlds. The client treats ids it doesn't know as placeholders, just as the server does.
* This changes the layout of the hello, so builds from before it can't be told why they are refused. There have been no releases yet, so this is the time to do it.

# Untrusted lists

From a save or a server: at most 8,192 ids, each well formed and at most 64 bytes, and none twice, except that a renamed material's unused place is empty. Every number in chunks and edits must be in the list. Anything else refuses the world or ends the connection.

# Order of the work

Seven pull requests, each working by itself and building on the one before. Mods other than `base` are safe to add and remove after the fifth when playing alone, and after the last when playing with others.

1. **Server program:** this page, and moving the program to `crates/server`. Nothing changes for players.
2. **Materials:** the registry, a world's list, the split checks, and the new crates with base blocks. Saves and messages stay the same, as the eight keep their numbers.
3. **Terrain:** generators are registered, hills move to `crates/base`, and the fingerprint is worked out while running.
4. **Save format 2:** the material list, the generator's id, and the migration from version 1. An unknown id is still refused.
5. **Changing mods:** placeholders, and adding new materials to existing worlds. The server also sends the world's material list, as clients would show the wrong materials otherwise, even when playing alone.
6. **Renames** of materials.
7. **Joining:** the game's name and version, and the generator. Also a page on writing a mod.

# Open questions

* Settings of a generator's own, beyond seed and relief.
* Textures and other rendering for materials.
