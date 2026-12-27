---
type: Technology
title: "Voxel storage and meshing"
description: "62³ paletted chunks, meshed with binary-greedy-meshing, with LOD by halving resolution; benchmark results show a 2 km view fits comfortably on the CPU side."
tags: [voxels, storage, meshing, lod, performance]
status: draft
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/world
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-27T02:06:43Z"
---

# Summary

The `nice-voxels-world` crate ([`crates/world`](https://github.com/IcyDefiance/nice-voxels/tree/main/crates/world)) holds voxel storage, meshing and LOD, with no Bevy dependency. It started as a benchmark to check whether [two-scale building](/decisions/two-scale-building.md) at 0.25 m with a long view distance is practical. On the CPU side it is: see [Results](#results). The game draws it with [World rendering](/tech/world-rendering.md), which has the GPU measurements.

The page is a draft because the LOD scheme is a recommendation, not a decision.

# Chunks

* **Size: 62³ voxels (15.5 m). Decided.** `binary-greedy-meshing` stores each column as a `u64` bitmask: 62 voxels plus one neighbour voxel at each end. 64³ chunks would need `u128` columns or a separate border pass, either slower or more complex. 60³ would align with the 1 m grid but needs a custom mesher; it remains an option if 1 m blocks crossing chunk borders turn out costly.
* **Uniform chunks** (all air, all stone) are a single `u16`: 16 bytes in all.
* **Other chunks** store a palette of materials and packed indices at 1, 2, 4, 8 or 16 bits per voxel. Each 62-voxel row takes a whole number of `u64` words (about 3% spare bits), so rows unpack without straddling words. A chunk that drops back to one material collapses to uniform.
* **The world** is generated terrain plus the chunks that edits touched; see [Editing](#editing).
* **Positions** are, or hold, an `IVec3` from `glam`, the maths crate Bevy re-exports, so the crate needs no Bevy dependency. Its `glam` version must stay in step with Bevy's, or the two `IVec3`s are different types.

# Meshing

* For each chunk, the 62³ voxels are copied into a 64³ buffer, with a solid-voxel mask per column. The one-voxel border around them is only filled in the masks, from the outer layers of the six face neighbours. Then `fast_mesh` runs. Edge and corner border voxels are unused because there's no ambient occlusion yet.
* Output is 8-byte quads, grouped by face direction.
* All-air chunks, and solid chunks walled in by solid uniform neighbours, are skipped without meshing.
* Every non-air voxel is opaque; transparency isn't wired up yet.

# Level of detail

* A chunk at level k+1 covers 2×2×2 chunks of level k at half resolution. Chunk count per ring stays roughly constant while each ring doubles in radius.
* Each coarse voxel is solid if at least half the 2×2×2 voxels under it are, using the most common solid material. `lod::coarse_voxel` implements this, for the voxels above an edit.
* Far terrain is generated directly at its LOD level, not at full detail and then downsampled. The `ChunkSource` trait provides chunks at any level, and a [generator](/decisions/mods.md#generators) that a plugin registered is behind it. For now that's `Hills` in `crates/base`, a placeholder.
* `LodTree` chooses which chunks to draw at which level, and `border_masks` keeps levels from leaving gaps where they meet. [World rendering](/tech/world-rendering.md) explains both.

# Results

Measured 2026-12-20 on an AMD Ryzen 9 9950X3D (16 cores, 32 threads), release build. Run them again with:

```sh
cargo bench -p nice-voxels-world
cargo bench -p nice-voxels-base
cargo run -p nice-voxels-world --release --example report
```

## One chunk, with real neighbours

| Scene | Bytes | LZ4 bytes | Quads | Mesh time |
| --- | ---: | ---: | ---: | ---: |
| Air or stone | 16 | 8 | 0 | skipped |
| Terrain | 61,624 | 9,130 | 2,412 | 150 µs |
| House of 1 m blocks | 123,152 | 1,876 | 70 | 154 µs |
| Same house, carved at 0.25 m | 123,152 | 1,748 | 454 | 157 µs |
| 50% random noise (worst case) | 123,152 | 120,253 | 319,044 | 2.3 ms |

* **Measured again 2026-12-25** through `mesh`, as the game meshes: about 137 µs for a terrain chunk, against 151 µs with whole neighbours. The quads are the same.
* **Meshing time is mostly copying, not meshing.** `fast_mesh` takes about 36 µs; building the padded buffer takes about 115 µs, mostly unpacking palette indices. Keeping per-chunk column masks up to date on edit, or deriving them from packed indices, could cut this further.
* **Carving costs quads, not memory.** The carved house has 6.5× the quads of the plain one but the same storage size.
* **On 32 threads**, meshing runs at about 10 µs per terrain chunk, 14.7× one thread.

## Edits, including remeshing

| Edit | Time |
| --- | ---: |
| One voxel, inside a chunk | ~150 µs |
| One voxel, on a chunk face (2 chunks) | ~300 µs |
| A 1 m block where 8 chunks meet | ~1.2 ms |
| Setting a voxel, no remesh | ~5 ns |
| Placing a 1 m block, no remesh | ~0.3–1 µs |
| Adding a material that widens the palette (terrain, 2 → 4 bits) | ~350 µs |
| Downsampling 8 edited chunks into 1 LOD chunk | ~2 ms |

These first measurements used a plain chunk map with every neighbour stored, before the game could edit. That map was removed on 2026-12-25, and its edit benchmarks with it. [Editing](#editing) has the numbers for the way the game edits now.

The 8-chunk corner case is the main cost of 62³ chunks not aligning with the 1 m grid. Edits are rare enough that this is fine, but bulk tools (fill, paste) should batch remeshing.

## Whole view distance

The report counts chunks in LOD rings, assuming surface chunks hold 90% terrain and 5% each of the two houses, and that chunks away from the surface are uniform.

| View | Full detail to | Chunks | Surface chunks | Quads | Voxel RAM | Mesh all, 32 threads |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 512 m | 64 m | 2,303 | 402 | 1.2 M | 26 MiB | ~4 ms |
| 2,048 m | 256 m | 36,850 | 6,427 | 19 M | 417 MiB | ~67 ms |

Quads are 8 bytes each on the GPU: 145 MiB for the 2 km case. World generation isn't included.

# Editing

Every change to the world is an `EditCommand`, applied by `EditedWorld::apply` (see [Multiplayer](/decisions/multiplayer.md)).

* **Shapes:** one voxel, or one 1 m block (the 4×4×4 voxels of a cell on the 1 m grid). **Operations:** place a material, which fills only air, or remove.
* **Storage:** `EditedWorld` keeps the chunks an edit has touched, at every LOD level, on top of terrain generated from the seed. A full-detail chunk is generated and stored on its first edit. Untouched chunks are never stored.
* **Sending:** `ChunkDiff` holds the voxels of a chunk that differ from the generated terrain, as run lengths. `EditedWorld::from_diffs` rebuilds the world from them, at every level. It runs on [rayon](https://github.com/rayon-rs/rayon) rather than Bevy's task pools: the world crate stays without Bevy, and rayon was faster. That fits short bursts such as loading a world or merging a save, not work that goes on during play.
* **Coarser levels:** after the full-detail voxels change, each coarser level recomputes only the voxels above the edited box, and stops at the first level where nothing changed. A coarse voxel takes `coarse_voxel`'s rule of the eight voxels under it, unless that gives the same as it would for the untouched terrain, in which case it keeps the terrain as generated at that level. Generating a level directly and downsampling the level below can differ by one voxel, so this leaves no step where edited ground meets untouched ground, and removing what was placed restores the terrain exactly. It replaces downsampling 8 chunks (about 2 ms) for each level with a few voxels.
* **What to remesh:** `affected_meshes` lists every chunk whose mesh can depend on what changed, through `border_masks`; see [World rendering](/tech/world-rendering.md#edits).
* **Ray casts** for aiming step through voxels with `raycast` and read them with `ChunkSource::voxel`, which for terrain reads the cached height map instead of generating a chunk.

## Edit timings

Measured 2026-12-21 on the same Ryzen 9 9950X3D, release build, with terrain of 30 m relief. The crate rows run `cargo bench -p nice-voxels-base -- command` (the benchmarks moved there with the terrain); they apply the command, then remesh the affected full-detail chunks with border masks as the game does, but without building Bevy meshes. The game rows come from the benchmark's edit phase (`cargo run --release --no-default-features --features benchmark -- --benchmark --view 2048`, on the RTX 5090 at 2560×1440): 40 edits each, alternately placing and removing just above the ground, timed from applying the command to the frame that shows it.

| Edit | Chunks | Apply | Apply and remesh, 1 thread | Apply and remesh, all threads | Game: remesh | Game: shown after |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| One voxel, inside a chunk | 1 | 0.2 µs | 148 µs | 156 µs | 296 µs | 1.5 ms |
| One voxel, on a chunk face | 2 | 0.2 µs | 508 µs | 309 µs | 433 µs | 1.3 ms |
| A 1 m block where 8 chunks meet | 8 | 4 µs | 993 µs | 234 µs | 382 µs | 1.4 ms |

* Times are medians. **The 1 m block at an 8-chunk corner now takes 234 µs** to apply and remesh on all threads, against the 1 ms target; the game shows every edit in the next frame.
* "Shown after" includes waiting for the next frame, about 1.1 ms here. The slowest of the 40 edits showed after 1.9 to 3.1 ms.
* Measured again 2026-12-23, with single-player going through a local server: shown after 1.2 to 1.3, 1.2 to 1.3 and 1.4 ms (two runs). The server costs nothing noticeable; see [Networking](/tech/networking.md#measurements).
* **The first edit in a chunk is slower:** generating and storing the chunks took up to 0.7 ms for one voxel and 3 to 5 ms for a corner block, carried up the LOD levels.
* **Remeshing a neighbour with no edits of its own starts by generating it,** which is why the face edit is slower than the corner one on one thread. Generating a surface chunk took 640 µs; building chunks row by row instead of voxel by voxel brought it to 146 µs (`terrain::generate_surface_chunk`), which also speeds up streaming.
* **The game's remesh includes building the Bevy mesh.** Bevy's `compress_normals` and `quantize_colors` passes took 220 µs a chunk, more than meshing. The game now writes normals and colours already compressed, which a test checks against Bevy's own result; building a 4,000-quad mesh went from about 300 µs to 30 µs.
* Remeshing runs on Bevy's compute threads while the frame waits; on one thread the corner block would take about 1 ms.

# Not yet measured

* Speed of real world generation; the current terrain is a placeholder.
* Lighting.

Collision is measured in [Player movement](/tech/player-movement.md#measurements).
