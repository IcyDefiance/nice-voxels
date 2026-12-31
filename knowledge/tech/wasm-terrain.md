---
type: Technology
title: "Terrain as a wasm module"
description: "The hills are a wasm module: how the game builds and runs it, what happens when it fails, and the measurements behind the design, which is as fast as native code."
tags: [modding, wasm, terrain, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/wasm-host
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T20:51:16Z"
---

# Summary

**Wasm is fast enough for terrain,** on two conditions:

1. The game keeps what is worth keeping between calls, such as height maps, and shares it between threads. If each module instance keeps its own, flying costs about 2.7 times the work and the instances take 1 GB together.
2. The module can answer for a chunk's outer layer without making the chunk. If the game can only ask for whole chunks, loading takes about four times as long.

This was an experiment first, for [issue 49](https://github.com/IcyDefiance/nice-voxels/issues/49). Since then the maintainer [decided on wasm mods](/decisions/wasm-mods.md), and the game's hills are a wasm module.

# In the game

| Where | What |
| --- | --- |
| `mods/hills` | The hills. Only built for wasm. |
| `crates/wasm-guest` | What a wasm mod depends on: the `Terrain` trait, the `terrain!` macro that exports it, and the shared `Cache`. |
| `crates/wasm-host` | Runs modules without trusting them. Its rustdoc explains the limits, the cache and failures. |
| `crates/base` | Its build script builds the hills, and `terrain.rs` includes them as `base:hills`. |

* **Building:** `crates/base/build.rs` starts a second Cargo in the same workspace, always in release mode, with a target folder of its own in `OUT_DIR`. It replaces the outer Cargo's flags and removes Clippy's wrapper. Cargo's own artifact dependencies would need the unstable `bindeps` setting on every computer, and `.cargo/config.toml` isn't in the repository. It takes about 6 s, and only happens again when the hills or what they depend on change.
* **Limits:** 5 s for each call, 64 MiB and one small table for each instance, 128 MiB for the cache of each world, and 4 km between the lowest and highest surface. [There is no limit yet](https://github.com/IcyDefiance/nice-voxels/issues/52) for many slow calls in a row, such as when looking for the ground.
* **Failing:** a `ChunkSource` always answers, so a failed module answers with solid ground, and `ChunkSource::failure` says why. Whoever keeps something made from voxels asks it afterwards. The client then ends the session. The server stops, and saves no edits or positions from after the failure. A save isn't replaced, but its journal goes on. A generator's fingerprint is an error, so no world is made with a wrong one. It isn't tried again until the program restarts.
* **Always true, whatever the module says:** voxels above `surface_range` are air, and so are chunks entirely above it. `any_solid` finds something below it. Looking for the ground would never end otherwise.
* **The library keeps the last 16 cached values in the module.** Reading one from the game copies it, 15 KB for a height map.
* **The size of the cache matters a lot.** The first view needs 9,635 height maps, about 150 MB. With 64 MiB, up to half of them were made twice, and the first view took about 300 ms. With 256 MiB it takes about 205 ms.
* **Values that weren't used lately are dropped,** not those stored longest ago, as the maintainer decided. That's about 5% slower for the hills, whose height maps are read a few times and then never again. It's for mods whose values take long to make and stay in use.

Measured 2026-12-31 as [below](#playing), old native code against the game as it is now:

| | Native | Game |
| --- | ---: | ---: |
| First view | 270–305 ms | 214–224 ms |
| Terrain work per second of flying | 0.94–1.00 s | 0.76–0.78 s |
| Ground chunk, new column | 420 µs | 362 µs |
| Ground chunk, height map known | 247 µs | 175 µs |
| Chunk of only stone, among 400 columns | 18 ns | 320 ns |
| `face_mask`, among 400 columns | 840 ns | 1,720 ns |
| `voxel`, same column / among 400 columns | 18 / 18 ns | 18 / 310 ns |
| `any_solid`, for a player | 23 ns | 30 ns |

The 300 ns are for copying a height map that the instance didn't have. Everything from here on is the experiment as it was.

# Setup

The experiment is no longer in the repository, but [still in its history](https://github.com/IcyDefiance/nice-voxels/tree/c4d4b4c2acfed3255b40a7e62d40c37cb04bf294/experiments/wasm-terrain). It was a Cargo workspace of its own, with the unchanged source of the native hills, built for `wasm32-unknown-unknown` and run with `wasmtime` 52.0.1. `crates/world`, `crates/modding` and `crates/base` compiled to wasm as they were, Bevy included. The module was 65 KB and imported nothing.

Measured 2026-12-31 on a Ryzen 9 9950X3D, release build, 30 m relief, seed 1. Repeated runs mostly differed by a few percent, and by up to 10% on all threads. Only the hills were measured, on one computer. Other terrain, ARM and Windows were not.

# Results

## Playing

The first view of 16.4 km (4,976 chunks) and 2 km of flight at 200 m/s, with the game's chunk order, border masks and meshing on 16 threads, but without the graphics card. Limits are epochs and a memory limit.

| Terrain | First view | Terrain work per second of flying, all threads | Longest step in flight |
| --- | ---: | ---: | ---: |
| Native, as in the game | 285–308 ms | 1.0 s | 7 ms |
| **Wasm with SIMD and limits, game keeps heights** | **290–300 ms** | **1.05 s** | **7 ms** |
| Wasm with SIMD and limits, each instance keeps heights | 374–392 ms | 2.7 s | 13–14 ms |
| Wasm with SIMD and limits, game asks only for whole chunks | 1,120–1,160 ms | 4.6 s | 19–24 ms |
| Native, game asks only for whole chunks | 930–1,020 ms | 3.0 s | 14 ms |

16 threads have 16 s of work to give each second. The whole game took 470 ms for this view [with a graphics card](/tech/world-rendering.md#measurements).

## Single calls

One thread. "Reusing memory" is native code that keeps its voxel buffer, as the module does. The game's version gets 476 KB of new memory for each chunk, which costs about 80 µs, so it's the fairer comparison.

| Call | Native | Native, reusing memory | Wasm | Wasm with SIMD |
| --- | ---: | ---: | ---: | ---: |
| Ground chunk, new column | 425 µs | 343 µs | 431 µs | 372 µs |
| Ground chunk, height map known | 250 µs | 167 µs | 256 µs | 187 µs |
| Chunk of only air or stone, height map known | 18 ns | 24 ns | 26 ns | 26 ns |
| `voxel` | 18 ns | | 30 ns | |
| `any_solid`, for a player | 27 ns | | 42 ns | |
| `face_mask` | 870 ns | | 1,420 ns | |
| Nothing | | | 8 ns | |

From chunks that the game keeps, `voxel` takes 24 ns, `any_solid` 100 ns and `face_mask` 1,550 ns. So keeping chunks isn't faster than asking the module.

Ground chunks per second in new columns, native / native reusing memory / wasm with SIMD and limits: 2,600 / 3,300 / 3,000 on one thread, 41,000 / 46,800 / 41,800 on 16, and 54,000 / 56,300 / 49,400 on 32.

## Getting a chunk out

With SIMD, height map known:

| Form | Module makes it | Game checks and stores it |
| --- | ---: | ---: |
| 16-bit number for each voxel | 66 µs | 98 µs |
| Runs (7,089 in this chunk) | 146 µs | 98 µs |
| Palette, as the game stores chunks | 224 µs | 16 µs, but only copied and checked |

* **The plain array is best, and nothing needs copying:** the game reads it in the module's memory. Packing native voxels takes 74 µs, so checking the numbers and reading them there adds about 25 µs.
* **The component model** took 138 µs for the array without SIMD, against 135 µs for plain wasm, and 147 µs if the list is copied. A call that does nothing takes about 190 ns instead of 8.

## Limits

| Limit | Ground chunk, height map known | New column |
| --- | ---: | ---: |
| None | 256 µs | 430 µs |
| Epochs (a clock) | +8% | +7% |
| Fuel (counting instructions) | +53% | +38% |
| Memory | none | none |
| Making invalid floats (NaN) the same on every processor | none | +63% |

Epochs stopped an endless loop 1.05 s in with a limit of 1 s. A limit of 64 MiB held against a module that took all it could.

## Memory and starting

* Compiling takes 14 ms, loading an already compiled module 36 µs, and starting an instance 60 µs. `wasmtime`'s pool of instances made no difference.
* An instance has 1.6 MiB, of which about 0.5 MiB is really used, and stays there if the game keeps the height maps. If it keeps them itself, it grows to 62 MiB, so 990 MiB for 16 threads. The native cache is as large, but there's only one.
* Replacing instances gives their memory back, and takes about 0.2 ms.

## The same voxels

Exactly the same as native in 9,600 chunks, on 8 LOD levels, with 4 seeds and reliefs of 30 to 1,000 m, with and without SIMD. The generator's fingerprint is the same too. A module with 0.01% more relief fails the check.

# What it means for the interface

Decided by the maintainer on 2026-12-31, at least for now: **what mods share between threads never changes once it's stored.** The rest was recommended here, and then built.

* **A cache that the game provides,** for any mod: the module asks for the bytes under a key, and if there are none, it calculates them and hands them over for every thread to use. This replaces the first idea, a separate function that makes data for a column of chunks, as mods can cache whatever they like in as many steps as they like. The experiment measured the first idea; the numbers for the cache are [above](#in-the-game).
  * The game may drop anything at any time, so instances can still be replaced freely. Each mod has its own cache, with a limit.
  * A value may depend only on its key and the world's settings, or clients could get other terrain than the server. The game can't fully enforce this. A test mode could calculate values again and compare them.
  * Reading only a part of a value would keep copies small for large ones.
* **No memory that threads really share.** It would save copying values into the module, and allow changing a small part of a large one. For the hills there's little to gain: with all those copies, flying took about 5% more terrain work than native. In return, mods would need locks, results could depend on timing, and a mod stopped while holding a lock could block the other threads.
* **Requests:** a whole chunk as a plain array or one material, an outer layer as a mask, a single voxel, and whether a box has anything solid. Calls are cheap enough for all of them, thousands of times a frame. A library for mods can derive the last three from a mod's `voxel`, as `ChunkSource` does.
* **One instance for each thread,** thrown away after an error.
* **Epochs and a memory limit always on.** Fuel costs too much. Epochs stop at a slightly different moment each time, so stopping a mod must be an error, never a result.
* **SIMD on, relaxed SIMD off,** as its results depend on the processor.
* **NaNs:** their bits can differ between processors, which only matters to a mod that looks at them. The fingerprint may notice; forcing them to be the same costs too much for all terrain.
* **Plain wasm for chunks.** The component model is hardly slower for them, so choose it for how nice it is to use, but not for thousands of tiny calls per frame.
* **Numbers from a module are untrusted:** check materials, lengths and addresses, as `crates/wasm-host` does.

# Also learned

* The native terrain could make ground chunks with a known height map a third faster by reusing its voxel buffer. Loading the first view didn't get measurably faster.
* `terrain::generate_surface_chunk` now takes 215 µs, where [Voxel storage](/tech/voxel-storage.md#edit-timings) says 146 µs. The cause wasn't looked into.

# When to look at speed again

The maintainer plans to return to this with any of these:

* Terrain that's a lot more advanced than the hills.
* Doubling the resolution again, and possibly a larger view distance.
* An improved save format, which loads only the data needed at each LOD level.

# Open questions

* Terrain with caves or structures, where more depends on single voxels and less on height maps.
* Many small calls between the game and machines. The 8 ns for a call says little about the data they need.
* Slower computers. The proportions should be similar, but weren't measured.
