---
type: Guide
title: "Writing a mod"
description: "How to add materials, terrain, networked things and saved data to the game with a Bevy plugin, and what must stay the same once players have worlds with it."
tags: [modding, materials, terrain, networking, saving]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/modding
generated:
  by: claude-code/claude-opus-5-6
  at: "2027-01-01T21:07:41Z"
---

# Overview

A mod is a crate with a Bevy plugin, compiled into the game and the server program. It can register materials, terrain generators, [what it sends over the network](#messages-and-components), and [what it saves](#saving). [The decision](/decisions/mods.md) says why it works this way. `crates/base`, with the game's own materials and hills, is a complete example.

# A small mod

This one adds a material, and flat terrain made of it. `crates/plains/Cargo.toml`:

```toml
[package]
name = "plains"
version = "0.1.0"
edition = "2024"

[dependencies]
nice-voxels-base = { path = "../base" }
nice-voxels-modding = { path = "../modding" }
nice-voxels-world = { path = "../world" }
bevy = { version = "0.20.1", default-features = false, features = ["std"] }
```

`crates/plains/src/lib.rs`:

```rust
use bevy::prelude::*;
use nice_voxels_base::blocks::STONE;
use nice_voxels_modding::{Generator, Material, MaterialId, RegisterExt};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, Voxel, VoxelPos, position,
};

pub const CLAY: MaterialId = MaterialId::new("plains:clay");

/// The id of the terrain.
pub const PLAINS: &str = "plains:flat";

pub fn plugin(app: &mut App) {
    app.register_material(Material::new(CLAY, "Clay", [170, 110, 80]))
        .register_generator(plains());
}

fn plains() -> Generator {
    Generator::new(PLAINS, [STONE, CLAY], |_seed, _relief, [stone, clay]| {
        Plains { stone, clay }
    })
}

/// Flat ground at height 0: stone under a metre of clay.
struct Plains {
    stone: Voxel,
    clay: Voxel,
}

impl ChunkSource for Plains {
    fn chunk(&self, level: u32, pos: ChunkPos) -> Chunk {
        let at = |i| pos.origin() + position(i).as_ivec3();
        let voxels: Vec<Voxel> = (0..CHUNK_VOLUME)
            .map(|i| self.voxel(level, at(i)))
            .collect();
        Chunk::from_dense(&voxels)
    }

    fn voxel(&self, level: u32, p: VoxelPos) -> Voxel {
        // A voxel of this level is 2^level voxels wide.
        match p.y << level {
            ..-4 => self.stone,
            -4..0 => self.clay,
            0.. => AIR,
        }
    }

    fn surface_range(&self) -> std::ops::Range<i32> {
        0..1
    }
}

#[test]
fn the_terrain_stays_the_same() {
    let fingerprint = plains().fingerprint();
    assert_eq!(fingerprint, 0x973E_5F66_AEF6_2489, "{fingerprint:#x}");
}
```

To put it in the game:

1. Add `"crates/plains"` to the workspace's members in the root `Cargo.toml`.
2. In `crates/mods/Cargo.toml`, add `plains = { path = "../plains" }` to the dependencies, and raise the version.
3. In `crates/mods/src/lib.rs`, add `plains::plugin` to the list of plugins. The order decides the order of materials in the game.
4. To use its terrain for new worlds, set `default_generator` to `plains::PLAINS` there. Worlds that exist keep theirs.

The new material goes into worlds that exist too. There's no way yet to pick any but the first eight materials in the game.

# Using things of other mods

Depend on the mod's crate, and use its constants, as this one does with `STONE`. A wrong or badly formed id then doesn't compile. So give each of your own things a public constant too.

* The other mod's plugin also has to be in the list in `crates/mods/src/lib.rs`. Depending on its crate doesn't add it. If it's missing, the game stops at startup.
* Two mods can't depend on each other. Put what both need in a third crate.
* To support a mod that may not be there, make the dependency optional, with a Cargo feature.

# Messages and components

A mod can send messages between clients and the server, and show entities of the server on every client. It depends on `nice-voxels-multiplayer` for that, and registers its types in its plugin's `build`:

```rust
app.register_client_message::<SwitchLamp>(5) // 5 a second from each client, on average
    .register_server_message::<LampBroke>()
    .register_replicated::<Lamp>();
```

The docs at the top of [`mods.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/crates/multiplayer/src/mods.rs) have a complete example, and say what arrives in which order. A larger example is the test mod in [`lamps.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/crates/multiplayer/tests/common/lamps.rs). In short:

* **The server decides.** Clients ask with a message, and the server checks whether they may. Any value that the type can hold may arrive, and must not cause a panic.
* **A message type only goes one way.** A question and its answer need two types.
* **There's no order between types.** If it matters, use one type with several variants.
* **Use replicated components for what things are like now,** as players who join later get them too. Messages only reach those who are there.
* **There are size limits,** also when playing alone: 1 KiB for a message from a client, and 1 MiB for one from the server. Everything replicated together has to fit in 1 MiB, or [nobody can join](https://github.com/IcyDefiance/nice-voxels/issues/63). What changes often on one entity is best kept below 1 KiB, as it then fits in one packet. A component is always sent whole, so split up large things that change often.
* **The server drops messages above the limit,** so choose one well above what players need.
* **Don't read messages in systems that wait for `SimWorld`.** They can arrive while the world loads, and are gone by then.
* **Replicating doesn't save anything.** That's [separate](#saving).

# Saving

A mod can save components with the world. They come back with their entities when the server starts again:

```rust
impl SavedComponent for Furnace {
    const ID: &str = "my_mod:furnace";

    fn material_numbers(&mut self) -> Vec<&mut Voxel> {
        vec![&mut self.ore]
    }
}

app.register_saved::<Furnace>();
```

The docs at the top of [`components.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/crates/multiplayer/src/save/components.rs) have complete examples. In short:

* **All fields of the component are saved,** whatever they hold.
* **List every material number in `material_numbers`.** They change when the game's mods do. One that's missing there may become another material.
* **Change a machine's blocks and its components in the same update.** They're then saved together, and a crash can't separate them. A crash loses about a second.
* **Only registered components come back.** `#[require(Replicated)]` on one makes its entity appear on clients again.
* **Don't save an `Entity` or a resource.** An entity is another one after loading, and a resource is refused. Use a component on an entity instead.
* **Wrap what you need from Bevy's components.** Rust doesn't let a mod implement `SavedComponent` for `Transform`, for example. Save a component of your own with the position.
* **Don't put saved components on a player's entity.** Players aren't recognised when they come back, so the component would return on an entity without a player.
* **Only spawn what wasn't loaded.** Otherwise, something that's spawned at every start and also saved is there once more after each restart.
* **Read and change loaded components from `OnEnter(ServerState::Running)` on.** Before that, observers may see default values, and changes may not be saved.
* **Try out every kind of value in a debug build.** The server then crashes with the component's id if a value couldn't be loaded again. In a release build, the world is saved and can't be opened afterwards. The check doesn't notice a value that is read as another one. The docs list the types that don't work.
* **Save when something started, instead of how far it is,** if you can. What changes all the time is written every second, and fills the journal.
* **Any value that the type can hold may be loaded,** as worlds can come from someone else. It must not cause a panic.

# What must stay the same

Players' worlds refer to a mod's things by id, and hold only what differs from the generated terrain.

* **Ids** have the form `my_mod:name`, with lower-case letters, digits and `_`, and at most 64 bytes. `base:` and `nice:` belong to the game.
* **A material's id** can only change together with a rename, which stays in the plugin for good:

  ```rust
  app.rename_material("plains:clay", RED_CLAY);
  ```

  The old id is text, as its constant is gone by then.

  Its name, its colour and whether players can place it can change at any time.
* **Removing a material** turns it into a magenta one called "Missing" in worlds that have it, for good. Players can remove that. The original world is kept with its backups.
* **The id of a saved component** can never change. If its fields or their types change, raise its `VERSION` and keep a conversion from the old type:

  ```rust
  app.convert_saved(1, |old: FurnaceV1| Furnace::from(old));
  ```

  Without that, saved ones are misread, and nothing may notice. Keep a test that compares the bytes of an example, such as `postcard::to_stdvec(&furnace)`, with a stored copy. If it fails, the format has changed.
* **Removing a saved component** deletes it from worlds that have it, for good. The original world is kept with its backups.
* **A generator must give the same voxels forever** for the same seed, relief and position, on every computer. To change it, register the new one under a new id and keep the old one. A world whose generator is gone or has changed can't be opened.
  * Use only basic arithmetic and `sqrt` on floats. Functions such as `sin` and `powf` may differ between computers.
  * `voxel` and `chunk` must agree, or players bump into things they can't see. The easiest way is to build the chunk from `voxel`, as above. If your `chunk` has a faster way, test that both give the same, like `single_voxels_match_chunks` in `crates/base`.
  * `voxel` must be fast, as walking, aiming and meshing read many voxels, many times a second. Don't build a chunk in it.
  * Keep a test like the one above. To get the number, run it with a wrong one. If it fails later, the terrain has changed.
  * It may use the materials of other mods, as long as they are in the game too.

# Playing together

* **Raise the version in `crates/mods/Cargo.toml` with every release that changes a mod.** A client can only join a server of the same game and version, and without a new version, players can't tell which build they have. Builds with other materials or terrain can't join each other in any case.
* A game made from other mods needs a name of its own, in `crates/mods/src/lib.rs`. The name must not change afterwards.

# Two apps

The game and its server are separate Bevy apps, even when playing alone. Both add every mod's plugin, and the server program has no window, graphics or sound. So a plugin must not assume that they exist.

# If something is wrong

The game and the server stop at startup with a message naming the id if one is badly formed, registered twice or registered too late, or if a generator or rename refers to a material that isn't there. It also stops if a saved component is a resource, or has two conversions for a version, or one for a version that isn't older.
