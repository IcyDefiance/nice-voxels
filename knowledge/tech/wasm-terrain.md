---
type: Technology
title: "Terrain as a wasm module"
description: "An experiment that ran today's hills as a wasm module: the voxels are identical, and loading and flying take the same time as native code if the game, not the module, keeps the height maps."
tags: [modding, wasm, terrain, performance]
status: draft
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/experiments/wasm-terrain
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T19:11:43Z"
---

# Summary

**Wasm is fast enough for terrain,** on two conditions:

1. The game keeps what is worth keeping between calls, such as height maps, and shares it between threads. If each module instance keeps its own, flying costs about 2.7 times the work and the instances take 1 GB together.
2. The module can answer for a chunk's outer layer without making the chunk. If the game can only ask for whole chunks, loading takes about four times as long.

This informs [issue 49](https://github.com/IcyDefiance/nice-voxels/issues/49). The maintainer has since [decided on wasm mods](/decisions/wasm-mods.md). The page is a draft because most of the interface below is a recommendation. Today's mods are described in [Mods, materials and generators](/decisions/mods.md).

# Setup

`experiments/wasm-terrain` is a Cargo workspace of its own. It includes the unchanged source of `crates/base/src/terrain.rs`, builds it for `wasm32-unknown-unknown`, and runs it with `wasmtime` 52.0.1. `crates/world`, `crates/modding` and `crates/base` compile to wasm as they are, Bevy included. The module is 65 KB and imports nothing. The wasm target was added to `rust-toolchain.toml`.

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

Decided by the maintainer on 2026-12-31, at least for now: **what mods share between threads never changes once it's stored.** The rest is recommended, not decided.

* **A cache that the game provides,** for any mod: the module asks for the bytes under a key, and if there are none, it calculates them and hands them over for every thread to use. This replaces the first idea, a separate function that makes data for a column of chunks, as mods can cache whatever they like in as many steps as they like. The experiment measured the first idea; the cache isn't built or measured.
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
* **Numbers from a module are untrusted:** check materials, lengths and addresses, as the host here does.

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
