---
type: Technology
title: "Voxel storage and meshing"
description: "62³ paletted chunks in a sparse map, meshed with binary-greedy-meshing, with LOD by halving resolution; benchmark results show a 2 km view fits comfortably on the CPU side."
tags: [voxels, storage, meshing, lod, performance]
status: draft
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/world
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-21T03:12:29Z"
---

# Summary

The `nice-voxels-world` crate ([`crates/world`](https://github.com/IcyDefiance/nice-voxels/tree/main/crates/world)) holds voxel storage, meshing and LOD, with no Bevy dependency. It started as a benchmark to check whether [two-scale building](/decisions/two-scale-building.md) at 0.25 m with a long view distance is practical. On the CPU side it is: see [Results](#results). The game draws it with [World rendering](/tech/world-rendering.md), which has the GPU measurements.

The page is a draft because the LOD scheme is a recommendation, not a decision.

# Chunks

* **Size: 62³ voxels (15.5 m). Decided.** `binary-greedy-meshing` stores each column as a `u64` bitmask: 62 voxels plus one neighbour voxel at each end. 64³ chunks would need `u128` columns or a separate border pass, either slower or more complex. 60³ would align with the 1 m grid but needs a custom mesher; it remains an option if 1 m blocks crossing chunk borders turn out costly.
* **Uniform chunks** (all air, all stone) are a single `u16`: 16 bytes in all.
* **Other chunks** store a palette of materials and packed indices at 1, 2, 4, 8 or 16 bits per voxel. Each 62-voxel row takes a whole number of `u64` words (about 3% spare bits), so rows unpack without straddling words. A chunk that drops back to one material collapses to uniform.
* **The world** is a hash map from chunk position to chunk. A missing chunk is air.
* **Positions** are `IVec3` from `glam`, the maths crate Bevy re-exports, so the crate needs no Bevy dependency. Its `glam` version must stay in step with Bevy's, or the two `IVec3`s are different types.

# Meshing

* For each chunk, the 62³ voxels plus a one-voxel border from the six face neighbours are copied into a 64³ buffer, with a solid-voxel mask per column. Then `fast_mesh` runs. Edge and corner border voxels are unused because there's no ambient occlusion yet.
* Output is 8-byte quads, grouped by face direction.
* All-air chunks, and solid chunks walled in by solid uniform neighbours, are skipped without meshing.
* Every non-air voxel is opaque; transparency isn't wired up yet.

# Level of detail

* A chunk at level k+1 covers 2×2×2 chunks of level k at half resolution. Chunk count per ring stays roughly constant while each ring doubles in radius.
* Each coarse voxel is solid if at least half the 2×2×2 voxels under it are, using the most common solid material. `lod::downsample` implements this for edited chunks.
* Far terrain is generated directly at its LOD level, not at full detail and then downsampled. The `ChunkSource` trait provides chunks at any level, and `Terrain` is the placeholder generator behind it.
* `LodTree` chooses which chunks to draw at which level, and `border_masks` keeps levels from leaving gaps where they meet. [World rendering](/tech/world-rendering.md) explains both.

# Results

Measured 2026-12-20 on an AMD Ryzen 9 9950X3D (16 cores, 32 threads), release build. Run them again with:

```sh
cargo bench -p nice-voxels-world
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

The 8-chunk corner case is the main cost of 62³ chunks not aligning with the 1 m grid. Edits are rare enough that this is fine, but bulk tools (fill, paste) should batch remeshing.

## Whole view distance

The report counts chunks in LOD rings, assuming surface chunks hold 90% terrain and 5% each of the two houses, and that chunks away from the surface are uniform.

| View | Full detail to | Chunks | Surface chunks | Quads | Voxel RAM | Mesh all, 32 threads |
| --- | --- | ---: | ---: | ---: | ---: | ---: |
| 512 m | 64 m | 2,303 | 402 | 1.2 M | 26 MiB | ~4 ms |
| 2,048 m | 256 m | 36,850 | 6,427 | 19 M | 417 MiB | ~67 ms |

Quads are 8 bytes each on the GPU: 145 MiB for the 2 km case. World generation isn't included.

# Not yet measured

* Speed of real world generation; the current terrain is a placeholder.
* Lighting, collision and saving.
