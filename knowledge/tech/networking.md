---
type: Technology
title: "Networking"
description: "How the server and clients talk: joining, edits, prediction, limits on untrusted input, measurements and known limits."
tags: [multiplayer, networking, architecture, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/multiplayer
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-24T15:53:27Z"
---

# Overview

The `nice-voxels-multiplayer` crate (`crates/multiplayer`) holds the server and the client's side of the connection. It depends on Bevy without rendering, so all of it runs in tests. The choices behind it are in [the networking decision](/decisions/networking.md).

| Module | Purpose |
| --- | --- |
| `protocol` | Messages, replicated components, version and limits. Client and server register them with the same function. |
| `link` | Carries replicon's messages over QUIC or through memory. |
| `server` | The server app, and `ServerThread` for running it inside the game. |
| `client` | Joining, the client's copy of the world, and sending edits. |
| `prediction` | Shows the player's own edits early and corrects them. |
| `save` | Saves and loads worlds; see [saving](/tech/saving.md). |
| `signals` | Stops properly when the system ends the program. |
| `replication` | Checks replicon's own messages before a client reads them. |

In the game, `session` starts the server if needed and connects; `players` draws the others.

# Running it

* **Play** on the title screen lists the saved worlds, to play alone or host (UDP port 24250). **Join** asks for an address.
* `--host [port]`, `--world <name>` and `--join <address>` skip the menu, which helps when testing with two windows. See [saving](/tech/saving.md#running-it) for the choice of world.
* The server alone, which prints its options with `--help`:

  ```sh
  cargo run --release -p nice-voxels-multiplayer --bin nice-voxels-server
  ```

# Joining

1. The client says hello with the protocol version, the fingerprint of the terrain generator (`TERRAIN_FINGERPRINT`) and a hash of replicon's protocol. If one differs, the server says which and disconnects, and the title screen shows it.
2. The server sends the seed, the relief, and every edited full-detail chunk as the voxels that differ from the generated terrain (`ChunkDiff`). The world's owner, in the server's own process, also gets their last position. At most 4 MiB is on its way at once; the client confirms what it got.
3. Edits made meanwhile are sent straight away, on the same ordered channel. The client keeps them until the chunks are complete.
4. The client rebuilds the coarse chunks on all threads, applies the kept edits, and starts playing.

Raise `PROTOCOL_VERSION` when messages change. `Hello` and `Goodbye` have to keep their channels and layout, or older versions can't be told why they are refused; a test checks the number of channels.

# Edits

* The client applies its own edit at once, records what it overwrote, and sends it with a number and the position of the player's eye.
* The server checks that the player joined, isn't too fast (20 a second, bursts of 40), that the edit is valid and that it's within reach. It applies the edit and sends it to everyone, or tells the sender it was refused.
* If someone else's edit overlaps edits still waiting for an answer, the client takes those back, applies the server's edit, and applies its own again. So everyone ends up with the edits in the server's order.
* The server numbers the edits. If a client misses one, it disconnects rather than carry on with a different world.

# Players

Each player is an entity with `Player` and `PlayerPose`, which replicon sends to everyone. Clients send their position 20 times a second. Others appear as a coloured capsule with a dark box showing where they look.

# Untrusted input

* Messages from clients may be 1 KiB, and from the server 1 MiB. The server takes at most 256 messages per client per update, and 16 players by default.
* A client that says nothing for 10 s after connecting, or uses a channel that doesn't exist, is disconnected. So is one that goes silent for 10 s.
* Positions that aren't real numbers or are outside the world are ignored. Edits must be within 2²² voxels (about 1,000 km) of the origin.
* **Clients don't trust servers either.** Replicon 0.45 panics on some malformed replication messages: a wrong length, an unknown component number or a repeated component. Clients check that these messages contain only what this game replicates. **When replicating another component, add it in `replication.rs`;** otherwise clients leave.
* Tests send random and altered bytes on every channel, in both directions. When this was written they also ran once with 300 different seeds, without a panic.

# Measurements

Measured 2026-12-23 on a Ryzen 9 9950X3D, release build, server and clients on the same computer over real QUIC:

```sh
cargo run --release -p nice-voxels-multiplayer --example measure
```

| Edits before joining | Spread over | Chunks sent | Size | Joined after (median of 5) |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 100 m | 76 | 17 KiB | 73 ms |
| 10,000 | 312 m | 690 | 159 KiB | 0.24 s |
| 100,000 | 1 km | 7,003 | 1.6 MiB | 2.3 s |
| 100,000 | 100 m | 86 | 796 KiB | 0.19 s |

* The edits are random single voxels and 1 m blocks near the ground, which is close to the worst case for size. Real buildings should compress better.
* Joining excludes drawing the world. About half of the 2.3 s is rebuilding on the client. Rebuilding one chunk at a time took 6.3 s; all threads take 1.2 s.
* **An edit reaches another player after 9.5 ms** (median of 300; 99% within 17 ms), mostly waiting for the server's next update, 60 times a second. Add the network's own delay for real play.
* **Single-player edits are as fast as before:** shown after 1.2 to 1.4 ms (medians of the three benchmark cases, two runs), against 1.3 to 1.5 ms without a server. See [edit timings](/tech/voxel-storage.md#edit-timings).

# Known limits

* **Clients can't tell which server they reached.** The connection is encrypted, but nothing proves the server's identity, and there are no accounts.
* **Reach is checked against the position the client reports.** Players fly without collision, so their movement isn't checked either.
* **A hostile player can use up the server's memory** by editing many places, up to the edit rate.
* The server listens on IPv4 unless told otherwise (`--bind ::`). Others can only join over the internet if the port is forwarded.

# Not tested

* Two separate computers, real internet delay or packet loss. A test does delay messages at random, in memory.
* Windows and macOS.
* More than a few players at once.
