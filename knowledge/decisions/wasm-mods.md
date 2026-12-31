---
type: Decision
title: "No wasm mods"
description: "Mods stay Bevy plugins compiled into the game; running them as wasm modules was built for the hills and measured, then dropped as not worth the effort."
tags: [modding, wasm, terrain, performance, bevy]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T21:56:37Z"
---

# Decision

Decided by the maintainer on 2026-12-31: **mods stay [Bevy plugins compiled into the game](/decisions/mods.md).** For most of that day the plan was a native engine with all mods as wasm modules.

The main benefit would have been that players don't need another client for each modpack. The maintainer finds that not important enough for what it takes:

* Mods would need a replacement for what plugins get for free, such as sharing types with each other and using Bevy's entities and components.
* Getting the most speed out of it, for example with memory that threads share, would be a lot of work.

It also means that servers can't send mods to players, and that mods aren't contained: players have to trust a modpack like any other program.

# What was tried

The hills ran as a wasm module in the game, with everything around it: a library for mods, limits, and ending the session when a mod fails. It worked, but [the pull request](https://github.com/IcyDefiance/nice-voxels/pull/51) was closed without merging. The code is in [its last commit](https://github.com/IcyDefiance/nice-voxels/tree/4f4c7fd0454346bdd398fe9b5628e318d3c3f92a), with [all measurements](https://github.com/IcyDefiance/nice-voxels/blob/4f4c7fd0454346bdd398fe9b5628e318d3c3f92a/knowledge/tech/wasm-terrain.md) and [notes on Bevy's ECS](https://github.com/IcyDefiance/nice-voxels/blob/4f4c7fd0454346bdd398fe9b5628e318d3c3f92a/knowledge/decisions/wasm-mods.md).

**Speed wasn't the reason to drop it.** Measured 2026-12-31 on a Ryzen 9 9950X3D, for the hills with 30 m of relief:

| | Native | Wasm |
| --- | ---: | ---: |
| First view, on 16 threads | 270–305 ms | 214–224 ms |
| Terrain work per second of flying, all threads | 0.94–1.00 s | 0.76–0.78 s |
| Ground chunk, new column | 420 µs | 362 µs |
| `voxel`, same column / among 400 columns | 18 / 18 ns | 18 / 310 ns |

Wasm only wins the first two because its cache of height maps was larger, see [below](#useful-for-the-native-terrain).

# If this comes up again

* **Every thread needs its own copy of a module,** as copies can't see each other's memory. If each kept its own height maps, flying took 2.7 times the work. So the game kept them, and copied them in. That costs 0.3 µs for the 15 KB of a height map.
* **Not solved:** how this scales to values of several MB, and to dozens of mods with a copy in every thread. Limiting one call to 5 s doesn't stop a mod that's slow in thousands of calls.
* **Memory shared by all threads** is off by default in `wasmtime` 52, which issues no security warnings for it. Its time limit doesn't stop a thread that waits for a lock.
* **Bevy's ECS** can be used without knowing the types when compiling, but components have to be copied in and out. [Wasvy](https://github.com/wasvy-org/wasvy) 0.0.11 does this. It had no limits on time, memory or network access.
* **A launcher** that downloads the right build for each server could also spare players from installing clients by hand. Nobody has decided or tried that.

# Useful for the native terrain

* **A larger cache of height maps makes loading much faster.** The first view needs almost 10,000 of them, about 150 MB. With the native hills, keeping 8,192 instead of 4,096 took it from about 675 to 375 ms at 300 m of relief, and keeping 16,384 to about 332 ms. [This pull request](https://github.com/IcyDefiance/nice-voxels/pull/55) does the first.
* Heights take 4 bytes, but 2 would be enough, which halves that memory, and is about 3% slower.
* Reusing the voxel buffer makes a ground chunk with a known height map a third faster, but loading the first view didn't get measurably faster.
