---
type: Decision
title: "Mods as wasm modules"
description: "The engine stays native and all mods become wasm modules, the base game's too; how they would use Bevy's entities and components is researched but not decided."
tags: [modding, wasm, bevy, ecs]
status: draft
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T19:47:11Z"
---

# Status

Decided by the maintainer on 2026-12-31: **a native engine, with all mods as wasm.** [The terrain is](/tech/wasm-terrain.md#in-the-game); it was the first step. Everything else still works as in [Mods, materials and generators](/decisions/mods.md). The goal is [issue 49](https://github.com/IcyDefiance/nice-voxels/issues/49): players can safely join any server and get its mods.

Also decided, at least for now: what a mod shares between threads never changes once stored. See [Terrain as a wasm module](/tech/wasm-terrain.md), which has the measurements.

Proposed when the maintainer decided, but not confirmed one by one:

* Native: the voxel world, drawing, networking, saving and player movement. Wasm: blocks, terrain, machines and items.
* The order: run the hills as wasm in the game, let modules register materials and generators, choose mods for each world instead of at startup, send mods to players, then documentation and tools for authors. The first two come before the new terrain and machines.
* The interface isn't promised to be stable before terrain and machines have been built with it.

# Using Bevy's ECS from a mod

Researched 2026-12-31, by reading documentation and source code. Nothing was tried or measured.

A mod can't hold a reference to a component, as it only reaches its own memory. So components have to be copied in, and changes copied back. Apart from that, much is possible. Bevy 0.20 supports all of this while running, without knowing the types when compiling:

* components with a given size and layout (`ComponentDescriptor::new_with_layout`), so mods can add their own
* queries (`QueryBuilder`, `FilteredEntityMut`) and systems with such queries (`QueryParamBuilder`), which Bevy still runs in parallel where their access allows it
* whole slices of a component for queries of known types (`Query::contiguous_iter`)

## Libraries

[Wasvy](https://github.com/wasvy-org/wasvy) 0.0.11 is the only one found that fits: wasm mods for Bevy 0.20 with `wasmtime` and the component model. Mods add systems, query components, change them, and spawn entities. Its README calls it experimental. **As it is, it doesn't fit untrusted mods or thousands of machines:**

* It gives every mod access to the network (`inherit_network` in `WasmHost::new`), with no setting for it there.
* Its code uses no limits on time or memory.
* Each component of each entity is a call of its own, with the value as JSON by default. The format can be replaced.
* Every run of a system starts a new instance. Its authors say that costs more than JSON, and that speed comes after a stable interface.
* Mods can't use resources yet, and a mod that panics can panic the game.

It's a good example of building Bevy systems for mods while the game runs. Others: `bevy_mod_scripting` 0.24 is for Lua and Rune, not wasm. `bevy_wasm` was last released in 2023. Rune (`runeengine`) is a whole engine that uses Wasvy, and days old.

## Recommendation

Not decided:

* **A small layer of our own** on Bevy's dynamic queries and `wasmtime`.
* **Mods say what they read and write when they start.** The game then calls them once per tick with all matching components as arrays, and copies back what they may change. That's one call instead of one for each component.
* **Only components that we mark as open to mods,** made of plain numbers, and of our own types. If mods used Bevy's types directly, each Bevy update could break them. It also decides what an untrusted mod can see.
* **Entities are handles,** and spawning and removing goes through a list of commands, as in Bevy.

# Open questions

* Whether machines are entities at all, or data in a structure of their own. This needs an experiment with thousands of machines, comparing arrays with single calls.
* How components that mods add are saved and sent to players. `bevy_replicon` is set up with types known when compiling.
* What happens to components that mods added when a player leaves for a server with other mods.
