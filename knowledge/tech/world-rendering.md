---
type: Technology
title: "World rendering"
description: "The game streams voxel chunks on background threads in rings of falling detail out to 16.4 km, one ordinary Bevy mesh per chunk; measurements show a custom packed-quad pipeline isn't needed yet."
tags: [rendering, voxels, lod, streaming, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/src/voxel_world
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-22T03:10:47Z"
---

# Summary

The `voxel_world` module draws the world during gameplay. It uses one ordinary Bevy `Mesh` per chunk and reaches the 16.4 km [view distance](/decisions/view-distance.md) target even on a small integrated GPU.

**Recommendation: don't build a custom packed-quad pipeline yet.** See [Recommendation](#recommendation) for what would change that.

# How it works

## Choosing chunks

* Chunks nest: one chunk covers exactly 2×2×2 chunks of the next finer level. The drawn chunks are the leaves of octrees, so they never overlap. `LodTree` in the `nice-voxels-world` crate holds this logic, with no Bevy dependency.
* Level k is used out to 128 m × 2ᵏ, so 16.4 km needs levels 0 to 7. Distance is measured in 3D.
* Chunks merge 15% further out than they split, so hovering at a boundary doesn't reload anything.
* Drawn chunks that touch differ by at most one level. The full-detail radius must be at least 64 m for this to hold.

## No gaps between levels

* A surface differs slightly between levels, so a face hidden at one level may be needed at another. A chunk draws a border face unless the neighbour is solid there at its own level, one finer **and** one coarser.
* That costs a few hidden faces, but a mesh never has to be rebuilt because its neighbour changed level.
* While loading, a chunk stays until everything that replaces it is on the GPU, and then they swap in the same frame. The world loads coarse first, so only the first moments show empty space.
* Tests check this for every border voxel, and check the tree through random flights. Test flights against a magenta sky showed no gaps at the borders between levels.

## Threads

* Generating and meshing run on Bevy's `AsyncComputeTaskPool`, set to half the CPU's threads instead of Bevy's limit of four.
* Each frame the main thread takes finished meshes up to 8 MiB, applies swaps, and queues new jobs. The queue is deep (32 jobs per thread) because many chunks are all air or stone and finish at once. With 4 per thread, fast flight over mountains left thousands of chunks waiting.
* Workers drop the voxels once a chunk is meshed. The renderer never holds world data, which keeps it separate from the simulation as [Multiplayer](/decisions/multiplayer.md) requires.

## Edits

* The renderer draws an `EditedWorld`: terrain plus edits, behind the same `ChunkSource` trait. See [Voxel storage and meshing](/tech/voxel-storage.md#editing).
* An edit reports every chunk it changed, at every level. `affected_meshes` turns that into every chunk whose mesh can depend on them: the changed chunks, plus the chunks whose border masks read a changed outer layer at the same, finer or coarser level. A test rebuilds every chunk around a set of edits at levels 0 to 3 and checks that each mesh that changed was on the list.
* The loaded chunks among those are rebuilt at once, on Bevy's compute threads while the frame waits, and spawned hidden. Jobs already running for them are restarted, since they may have read the old voxels.
* The next frame, once the GPU has them, all of an edit's new meshes replace the old ones together. Swapping one chunk before its neighbour could open a gap for a frame.
* Edited chunks, and the chunks around them, are loaded whatever their height, so blocks built above the highest terrain or holes dug below it show.
* Timings are in [Voxel storage and meshing](/tech/voxel-storage.md#edit-timings): every edit so far showed in the next frame, 1.3 to 1.5 ms after it was applied (median) on the RTX 5090 machine.

## Mesh format

92 bytes per quad: exact `f32` positions, with Bevy's built-in compression for normals, colours and indices. Bevy can compress positions too, for 76 bytes, but it rounds them relative to each mesh's bounds, so neighbouring chunks could show hairline gaps.

Normals and colours are written already in Bevy's compressed formats rather than compressed afterwards; Bevy's passes took about 220 µs a chunk, more than meshing. A test checks the result is identical to Bevy's.

# Measurements

Measured 2026-12-20 with a release build on a Ryzen 9 9950X3D, drawing offscreen. The terrain is the placeholder with 30 m of relief, with shadows to 300 m, unless noted. Run them again with:

```sh
cargo run --release --no-default-features --features benchmark -- --benchmark --view 16384
```

The options are listed in [`benchmark.rs`](https://github.com/IcyDefiance/nice-voxels/blob/main/src/voxel_world/benchmark.rs).

## Radeon 610M at 1920×1080

This is the graphics built into the CPU, with only two compute units, so it stands in for the slowest hardware. A game was running on the other GPU and using about 6 CPU cores. Identical settings varied by up to about 25% between runs.

| View | Meshes | Quads | Mesh buffers | Load | Frame, standing still | Frame, flying at 200 m/s (median / 99%) |
| --- | ---: | ---: | ---: | ---: | ---: | ---: |
| 512 m | 1,312 | 2.79 M | 336 MiB | 0.4 s | 26.8 ms | 26.8 / 29.0 ms |
| 1 km | 1,768 | 3.65 M | 502 MiB | 0.5 s | 30.7 ms | 29.4 / 31.5 ms |
| 2 km | 2,224 | 4.39 M | 530 MiB | 0.7 s | 31.9 ms | 30.6 / 33.1 ms |
| 4.1 km | 2,680 | 5.03 M | 604 MiB | 0.8 s | 38.7 ms | 36.6 / 39.5 ms |
| 8.2 km | 2,956 | 5.19 M | 604 MiB | 0.8 s | 37.9 ms | 36.3 / 38.7 ms |
| 16.4 km | 3,184 | 5.19 M | 604 MiB | 0.9 s | 38.4 ms | 37.0 / 40.5 ms |
| 16.4 km, 300 m relief | 3,044 | 5.54 M | 604 MiB | 1.0 s | 40.7 ms | 35.6 / 38.4 ms |
| 16.4 km, no shadows | 3,184 | 5.19 M | 604 MiB | 0.6 s | 20.6 ms | 22.1 / 24.3 ms |
| 16.4 km, full detail to 256 m | 10,207 | 17.8 M | 1,872 MiB | 5.3 s | 55.2 ms | 34.9 / 60.7 ms |
| 16.4 km, full detail to 512 m | 34,275 | 63.9 M | 5,857 MiB | 32 s | 92.5 ms | 47.3 / 74.5 ms |

The last two rows can't keep up at 200 m/s: thousands of chunks are still waiting to load, so their flying times come from an incomplete view.

## RTX 5090 at 2560×1440

Nothing else was using the GPU. "GPU time" adds up the render passes; the rest of the frame is CPU work and waiting.

| View | Load | Frame, standing still (median / 99%) | GPU time | Frame, flying at 200 m/s (median / 99% / worst) |
| --- | ---: | ---: | ---: | ---: |
| 512 m | 0.25 s | 1.2 / 2.1 ms | 0.67 ms | 1.5 / 2.9 / 3.8 ms |
| 1 km | 0.33 s | 1.0 / 1.7 ms | 0.63 ms | 1.5 / 2.8 / 4.7 ms |
| 2 km | 0.36 s | 1.1 / 1.9 ms | 0.70 ms | 1.5 / 2.8 / 4.7 ms |
| 4.1 km | 0.39 s | 1.1 / 1.9 ms | 0.75 ms | 1.5 / 2.8 / 6.3 ms |
| 8.2 km | 0.44 s | 1.1 / 1.9 ms | 0.79 ms | 1.6 / 2.9 / 3.9 ms |
| 16.4 km | 0.47 s | 1.2 / 2.1 ms | 0.75 ms | 1.6 / 2.9 / 4.1 ms |
| 16.4 km, 300 m relief | 0.59 s | 1.3 / 2.2 ms | 0.92 ms | 1.7 / 3.4 / 6.1 ms |
| 16.4 km, no shadows | 0.46 s | 0.8 / 1.4 ms | 0.48 ms | 1.3 / 2.5 / 3.7 ms |
| 16.4 km, full detail to 256 m | 1.5 s | 1.8 / 2.7 ms | 1.27 ms | 2.2 / 4.2 / 6.9 ms |
| 16.4 km, full detail to 512 m | 5.3 s | 3.7 / 4.8 ms | 2.77 ms | 7.9 / 11.7 / 15.6 ms |

* Meshes, quads and mesh buffers match the Radeon table. All programs' GPU memory together grew by about 1.2 to 1.5 GiB for the 128 m rows, 2.5 GiB at 256 m and 7.2 GiB at 512 m.
* The slowest frame while flying at 50 m/s was 3 to 8 ms, apart from a single 17 ms frame at 4.1 km and 11 ms at 512 m of full detail.
* Loading kept up at 200 m/s in every row.

# What the numbers say

* **Distance is cheap.** Going from 512 m to 16.4 km covers 1,024 times the area for less than twice the quads.
* **The full-detail radius is what costs.** Doubling it takes about 3.5 times the quads and memory.
* **Pixels matter more than quads on a slow GPU.** At 16.4 km, a quarter of the pixels (960×540) took the main pass from about 19 ms to 10 ms. At that size, going from 512 m to 16.4 km added only about 2 ms to it, for almost twice the quads. The table shows a bigger rise at 1080p (12 ms for the whole frame), but an earlier pair of runs showed 4 ms, so part of it is variation between runs. Packing quads wouldn't help with the pixel part.
* **Shadows are the most expensive single feature,** at nearly half the frame on the Radeon and a third on the RTX 5090.
* **Bevy's default mesh buffer sizes are best.** Fixed 8, 32 and 128 MiB buffers avoid a copy when buffers grow (about 15 ms on the 5090 while it was busy with a game), but made every frame slower or used much more memory.

# Recommendation

Stay with ordinary meshes, and spend the effort on editing and networking. At 16.4 km they take about 600 MiB and draw at about 26 fps on a two-unit integrated GPU, and in about 1.2 ms on an RTX 5090. A mid-range card has very roughly 20 times the computing power of the integrated one, so 60 fps at 1440p looks well within reach. That's an estimate, not a measurement.

Look at packed quads (8 bytes instead of 92) again if:

* the full-detail radius should grow to 256 m or more, where meshes take 1.9 GiB and up;
* real terrain, with caves, trees and player buildings, has several times the quads of these hills;
* mesh memory crowds out textures and machines on an 8 GB card.

If a slow GPU needs help before then, start with shadow distance, antialiasing and resolution.

# Known issues

* **Sparkles.** Greedy meshing leaves stray pixels where quads of different sizes meet, about 70 in a 1080p frame. They are hard to see against a normal sky.
* **Travelling far.** Positions are `f32` metres, accurate to 1–2 mm at 16 km from the origin and worse beyond. Travelling much further needs a moving origin. `transform` in `streaming.rs` is the one place chunk positions become floats.
* **Terrain is a height map.** Chunks entirely above or below `surface_range` are never loaded unless an edit touched them or a neighbour. Caves will need more than that.
* **Edits can leave a one-voxel step at a distance.** Coarse chunks recompute only the voxels above an edit; the voxels around keep the terrain generated at that level, which can differ by a voxel from the downsampled edit beside it.
* **Level changes pop.** There is no blending when a chunk changes level, and it's noticeable in play.
* **The distance shimmers** when the camera moves. The likely cause, not confirmed, is that distant voxel steps are thinner than a pixel, so their light tops and dark sides flicker. Ideas to try: temporal antialiasing, softer contrast between faces with distance, or a larger full-detail radius.
* **Distant ground looks darker,** because coarse voxels show more of their unlit sides.
* **Shadows stop at 300 m.**
