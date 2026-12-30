---
type: Technology
title: "Player movement"
description: "How walking, collision, prediction and corrections work, what the server refuses, measurements and known limits."
tags: [player, movement, collision, multiplayer, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/world/src/player
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-30T03:04:27Z"
---

# Overview

The reasons are in [the decision](/decisions/player-movement.md).

| Where | Purpose |
| --- | --- |
| `player` in `nice-voxels-world` | The movement itself, without Bevy. `feel` has all sizes and speeds, `collision` the box against voxels, `walk` one tick, `place` finding room for a stuck or new player. |
| `movement` in `nice-voxels-multiplayer` | Prediction on the client, and repeating the ticks on the server. |
| `src/player` in the game | `controls` reads the keys, `camera` places and smooths the view. |

**To change how it feels,** edit `feel.rs`. Both sides must agree on it, so raise `PROTOCOL_VERSION` when releasing a change. The view's smoothing is `SMOOTHING` in `src/player/camera.rs`.

# One tick

`step(state, input, solids)` moves a player by 1/60 s, whatever the frame rate.

* **Voxels are read from `EditedWorld`, never from meshes.** Terrain comes from the seed and the edits are complete before play starts, so there is ground everywhere, even where nothing is drawn yet.
* **No tunnelling.** Each axis is swept through every layer of voxels it crosses.
* **Positions are `f64`.** At the edit limit of 1,000 km, `f32` is only accurate to about 6 cm. The code uses only basic operations and `sqrt`, like the terrain, so client and server get the same result.
* **Steps:** a player who is blocked tries again from up to 0.5 m higher. Climbing is limited to 8 m/s on average (`CLIMB_SPEED`); without that, sprinting went up near-vertical hills at about 30 m/s. On the way down, players follow the ground up to the same limits and fall beyond them.
* **Never stuck:** a tick that starts inside something solid first moves the player to the nearest free place, or up and out if there's none within 1.5 m. This covers blocks from other players, and owners saved while flying underground.

**Starting place:** the server picks the nearest column to the origin with open sky, room to stand and ground around it, within 2 m of the untouched ground's height. So it isn't in a pit or on a tower. If there's none within 64 m, it's the top of whatever is at the origin.

# Over the network

1. The client runs a tick and shows it. Every third tick, or at once with an edit, it sends the inputs since, the view, and where it got to.
2. The server queues them and repeats them in order. **Moves and edits share one ordered message type,** so it knows exactly where the player stood when they clicked. It checks reach and placement against that.
3. If it ends up more than 0.1 mm away from the client, it sends a `Correction` with the tick and the state, on the same channel as edits. The client goes back to it and repeats its later inputs, and the view glides over.

# What the server refuses

* **Speed:** ticks are handled no faster than time passes (1% more, as clocks differ), with two seconds to catch up at once after a delay. If more is waiting, it is dropped and the player is moved back.
* **Positions:** the reported one is only compared, never used.
* **Flying,** with `--no-flying`, for the server program and for a world played or hosted from the game. Flying input then counts as standing still. Flying is limited to 2,000 m/s.
* **Edits out of reach:** more than 4.5 m from the body's eye. The view may lag behind the body on steps, so the game checks what the player aims at against the body too, with the same function (`PlayerState::can_reach`). Clicks are sent in the frame they are made in, before the next tick. So both sides ask about the same moment, and no allowance is needed.
* **Placing into a walking player.** Flying players don't count, as they pass through everything.

# The view

The camera is blended between ticks. After a step, crouching or a correction it stays where it was and catches up, with a time constant of 0.06 s, and never lags more than 0.8 m (`VIEW_LAG`). Corrections of more than 3 m (`JUMP`) are shown at once.

While paused, keys are ignored but the body still falls, as the server's world doesn't stop.

# Measurements

Measured 2026-12-24 on a Ryzen 9 9950X3D, release build, while another program used about four cores:

```sh
cargo run --release -p nice-voxels-multiplayer --example measure_movement
```

| One tick of a player who sprints and jumps | Median | 99% within | Worst of 60,000 |
| --- | ---: | ---: | ---: |
| Generated ground | 0.3 µs | 1.0 µs | 0.2 ms |
| Ground with 20,000 edits | 0.6 µs | 1.5 µs | 0.4 ms |
| Straight on, over new ground | 0.3 µs | 1.1 µs | 0.6 ms |

* The worst ticks probably include generating a height map for new ground; this wasn't looked into.
* Coming out of the ground from 1 km down takes 0.6 ms, once. Choosing a starting place takes 13 µs.

| Whole update, 60 a second | Server, median | Server, 99% | A client, median | Received by each client |
| --- | ---: | ---: | ---: | ---: |
| 1 player standing | 67 µs | 0.45 ms | 58 µs | 0 |
| 1 player moving | 69 µs | 0.50 ms | 61 µs | 1.7 kB/s |
| 16 players standing | 89 µs | 0.26 ms | 63 µs | 0 |
| 16 players moving | 112 µs | 0.43 ms | 65 µs | 24 kB/s |

* So moving costs the server about 1.4 µs per player and update. A client's update includes no drawing.
* Each client sends 1.5 kB/s. Bytes are counted before QUIC adds its own, and everything ran in one process.
* **Frame times didn't change.** The [frame benchmark](/tech/world-rendering.md#measurements) at 16.4 km, three runs each on an RTX 5090 at 1440p: 2.4 to 2.5 ms standing still both before and after, and 2.3 to 2.5 ms flying at 200 m/s. The slowest frames varied more between runs than between versions. These runs can't be compared with the tables there, as the computer was busy.

# Known limits

* **Drawing and aiming still use `f32`,** so both get shaky far from the origin, although walking doesn't. See [travelling far](/tech/world-rendering.md#known-issues).
* **A client that stops sending ticks hangs where it is,** even in the air, until it sends more or is disconnected.
* **After lost messages, others see a player pause and catch up.** Places come every 50 ms, and bodies glide to each over 75 ms (`GLIDE` in `src/players.rs`), which only hides small delays.
* While the view glides over a step, reach on screen is off by as much as the view lags, mostly 0.25 m or less.
* **A changed client can edit through walls** within reach. The server checks the distance, but not whether something is in the way. See [the issue](https://github.com/IcyDefiance/nice-voxels/issues/10).

# Not tested

* How it feels. The tests check speeds, heights and smoothness in numbers; nobody has played it yet.
* Real internet connections. A test delays messages by up to 0.13 s each way, unevenly, without a single correction.
* Whether different processors agree on every position. A disagreement would only cause a correction.
