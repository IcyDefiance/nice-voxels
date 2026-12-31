---
type: Guide
title: "Writing a mod"
description: "How to add materials and terrain to the game with a Bevy plugin, and what must stay the same once players have worlds with it."
tags: [modding, materials, terrain]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/modding
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T19:47:11Z"
---

# Overview

A mod is a crate with a Bevy plugin, compiled into the game and the server program. It can register materials and terrain generators so far. [The decision](/decisions/mods.md) says why it works this way. `crates/base` has the game's own materials and hills.

**This will change:** all mods will become [wasm modules](/decisions/wasm-mods.md). Terrain can be one already, as the hills in `mods/hills` are; see [below](#terrain-as-a-wasm-module).

# A small mod

This one adds a material, and flat terrain made of it. `crates/plains/Cargo.toml`:

```toml
[package]
name = "plains"
version = "0.1.0"
edition = "2024"

[dependencies]
nice-voxels-modding = { path = "../modding" }
nice-voxels-world = { path = "../world" }
bevy = { version = "0.20.1", default-features = false, features = ["std"] }
```

`crates/plains/src/lib.rs`:

```rust
use bevy::prelude::*;
use nice_voxels_modding::{Generator, Material, RegisterExt};
use nice_voxels_world::{
    AIR, CHUNK_VOLUME, Chunk, ChunkPos, ChunkSource, Voxel, VoxelPos, position,
};

pub fn plugin(app: &mut App) {
    app.register_material(Material::new("plains:clay", "Clay", [170, 110, 80]))
        .register_generator(plains());
}

fn plains() -> Generator {
    let materials = ["base:stone", "plains:clay"];
    Generator::new("plains:flat", materials, |_seed, _relief, [stone, clay]| {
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
    let fingerprint = plains().fingerprint().unwrap();
    assert_eq!(fingerprint, 0x973E_5F66_AEF6_2489, "{fingerprint:#x}");
}
```

To put it in the game:

1. Add `"crates/plains"` to the workspace's members in the root `Cargo.toml`.
2. In `crates/mods/Cargo.toml`, add `plains = { path = "../plains" }` to the dependencies, and raise the version.
3. In `crates/mods/src/lib.rs`, add `plains::plugin` to the list of plugins. The order decides the order of materials in the game.
4. To use its terrain for new worlds, set `default_generator` to `"plains:flat"` there. Worlds that exist keep theirs.

The new material goes into worlds that exist too. There's no way yet to pick any but the first eight materials in the game.

# Terrain as a wasm module

`mods/hills` is the example, and the docs of `crates/wasm-guest` explain the rest. In short:

* The crate is a `cdylib` that depends on `nice-voxels-wasm-guest`, not on Bevy. It implements `Terrain` and says `terrain!(MyTerrain);`.
* `crates/base/build.rs` shows how to build it with the game, and `crates/base/src/terrain.rs` how to register it: `Program::new(module)`, then `program.generator(id, materials)`.
* Each thread has a copy of the terrain. Put what takes long to work out in a `Cache`, which all of them share.
* If it panics or takes more than 5 s to answer, the game closes the world and says why.

# What must stay the same

Players' worlds refer to a mod's things by id, and hold only what differs from the generated terrain.

* **Ids** have the form `my_mod:name`, with lower-case letters, digits and `_`, and at most 64 bytes. `base:` and `nice:` belong to the game.
* **A material's id** can only change together with a rename, which stays in the plugin for good:

  ```rust
  app.rename_material("plains:clay", "plains:red_clay");
  ```

  Its name, its colour and whether players can place it can change at any time.
* **Removing a material** turns it into a magenta one called "Missing" in worlds that have it, for good. Players can remove that. The original world is kept with its backups.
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

The game and the server stop at startup with a message naming the id if one is badly formed, registered twice or registered too late, or if a generator or rename refers to a material that isn't there.
