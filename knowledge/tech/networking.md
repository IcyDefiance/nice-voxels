---
type: Technology
title: "Networking"
description: "How the server and clients talk: joining, edits, prediction, limits on untrusted input, measurements and known limits."
tags: [multiplayer, networking, architecture, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/multiplayer
generated:
  by: claude-code/claude-opus-5-6
  at: "2027-01-01T19:59:42Z"
---

# Overview

The `nice-voxels-multiplayer` crate (`crates/multiplayer`) holds the server and the client's side of the connection. It depends on Bevy without rendering, so all of it runs in tests. The choices behind it are in [the networking decision](/decisions/networking.md).

| Module | Purpose |
| --- | --- |
| `protocol` | Messages, replicated components, version and limits. Client and server register them with the same function. |
| `link` | Carries replicon's messages over QUIC or through memory. |
| `server` | The server app, and `ServerThread` for running it inside the game. |
| `client` | Joining, the client's copy of the world, and sending moves and edits. |
| `prediction` | Shows the player's own edits early and corrects them. |
| `movement` | Moves the player on the client and again on the server; see [player movement](/tech/player-movement.md). |
| `save` | Saves and loads worlds; see [saving](/tech/saving.md). |
| `signals` | Stops properly when the system ends the program. |
| `mods` | Lets [mods](/tech/writing-a-mod.md#messages-and-components) register messages and components of their own. |
| `replication` | Checks replicon's own messages before a client reads them. |

The server program is a small crate of its own, `nice-voxels-server` (`crates/server`). In the game, `session` starts the server if needed and connects; `players` draws the others.

# Running it

* **Play** on the title screen lists the saved worlds, to play alone or host (UDP port 24250). **Join** asks for an address.
* `--host [port]`, `--world <name>` and `--join <address>` skip the menu, which helps when testing with two windows. See [saving](/tech/saving.md#running-it) for the choice of world. If the flags are wrong, the title screen says why. `--help` lists them all.
* `--no-flying`, for the game and the server program, makes everyone walk.
* The server alone, which prints its options with `--help`:

  ```sh
  cargo run --release -p nice-voxels-server
  ```

# Joining

1. The client says hello with the game's name and version, the protocol version and a hash of replicon's protocol. If the name differs, the player reads that the client wasn't made for this server; if anything else does, that it isn't the same version.
2. The server sends the seed, the relief, the [id and fingerprint](/decisions/mods.md#generators) of the world's generator, a hash of all [materials](/decisions/mods.md#multiplayer), and every edited full-detail chunk as the voxels that differ from the generated terrain (`ChunkDiff`). It also says where the player starts: the owner, in the server's own process, at their last position, and everyone else near the origin. At most 4 MiB is on its way at once; the client confirms what it got. A client that doesn't have that generator, whose own makes other terrain, or that has other materials, leaves at once with the same message as for another version.
3. Edits made meanwhile are sent straight away, on the same ordered channel. The client keeps them until the chunks are complete.
4. The client rebuilds the coarse chunks on all threads, applies the kept edits, and starts playing.

Raise `PROTOCOL_VERSION` when messages change, and [the game's version](/tech/writing-a-mod.md#playing-together) when mods do. `Hello` and `Goodbye` have to keep their channels and layout, or older versions can't be told why they are refused; a test checks the number of channels.

# Edits

* The client applies its own edit at once, records what it overwrote, and sends it with a number, in order with the player's moves.
* The server checks that the player joined, isn't too fast (20 a second, bursts of 40), that the edit is valid and its material one that players can place, that it's within reach of where the server has the player, and that it doesn't fill a walking player. It applies the edit and sends it to everyone, or tells the sender it was refused.
* If someone else's edit overlaps edits still waiting for an answer, the client takes those back, applies the server's edit, and applies its own again. So everyone ends up with the edits in the server's order.
* The server numbers the edits. If a client misses one, it disconnects rather than carry on with a different world.

# Players

Each player is an entity with `Player` and `PlayerPose`, which replicon sends to everyone. The server works out the pose from the inputs clients send 20 times a second; see [player movement](/tech/player-movement.md#over-the-network). Others appear as a coloured capsule with a dark box showing where they look.

# Untrusted input

* Messages from clients may be 1 KiB, and from the server 1 MiB. The server takes at most 256 messages per client per update, and 16 players by default.
* A client that says nothing for 10 s after connecting, or uses a channel that doesn't exist, is disconnected. So is one that goes silent for 10 s. A refused client is disconnected after half a second. Only the first hello of each connection counts, or refused clients could stay by saying it again and take the place of real players.
* Positions are never taken from clients, and directions that aren't real numbers count as standing still. Edits must be within 2²² voxels (about 1,000 km) of the origin.
* **At most 65,536 full-detail chunks can be edited in a world** (`MAX_EDITED_CHUNKS`). At about 60 kB each, that's 4 GB, plus the coarser chunks. It's also about 4 km by 4 km of ground where every chunk is edited; 100,000 random edits within 1 km touched 7,003. The server refuses edits that would touch another chunk, so a world can't grow so large that nobody can join it. Near the limit, checking takes about 0.2 ms for an edit in a new chunk. A client leaves if the server goes more than 1,024 chunks over it. Clients can have a few more than the server, as a refused edit leaves its chunk behind.
* While joining, a client keeps at most 262,144 edits to apply afterwards. If the server sends more, the client leaves.
* **Clients don't trust servers either.** Replicon 0.45 panics on some malformed replication messages: a wrong length, an unknown component number or a repeated component. Clients check that these messages contain only what this game and its mods replicate. **Register components with `replication::replicate`** (mods use `register_replicated`), never with replicon's own `replicate`; otherwise clients leave.
* **Large changes of components go over a channel of their own.** Replicon sends changed components in unreliable packets, again and again until the client confirms them, and can't split those of one entity. What doesn't fit in a packet would never arrive. So the server sends those reliably, and waits for the confirmation before it sends the next, or copies would pile up on a slow connection. The client hands them to replicon as if they had come the usual way.
* **Each changed entity gets a message of its own,** by telling replicon that packets are tiny. Otherwise it fills up large changes with small ones, such as the poses of players, which then wait too. That's fine while few entities change, but **has to be solved before there are hundreds of machines** ([issue 64](https://github.com/IcyDefiance/nice-voxels/issues/64)). Measured in a review on 2027-01-01, with entities that change 60 times a second:
  * From about 500 of them, clients fall behind, usually by 1 to 10 updates: quinnet keeps at most 150 messages until the client's next frame.
  * With 3,000, 1% loss and a round trip of 400 ms, 844 stayed wrong on the client until their next change. Replicon's 16-bit message numbers start over so soon that an old confirmation counts for a lost message. It takes loss, and about entities × 60 × round trip in seconds above 65,536.
  * With 1,000, it takes 44% more traffic.
  * The best fix is probably in replicon: never fill up a message that is larger than a packet. Then it can have the real packet size again. In a trial, that removed the delay. With 3% loss, 57 of 3,000 were still wrong after 5 s, which wasn't looked into.
* **Replicon waits 10 to 20 minutes for a confirmation,** instead of its usual 10 to 20 s. After that it ignores the confirmation and sends the change again, so a large one on a slow connection never stopped being sent.
* **Mods' messages are limited too.** The server drops those of clients that haven't joined, and more than the mod allows. What they contain is up to the mod. A bad server can still make a client keep endless messages for an update that never comes, as with [other replicon messages](https://github.com/IcyDefiance/nice-voxels/issues/43).
* Tests send random and altered bytes on every channel, in both directions. When this was written they also ran once with 300 different seeds, without a panic.

# Measurements

Measured 2026-12-28 on a Ryzen 9 9950X3D, release build, server and clients on the same computer over real QUIC, while another program used about five cores:

```sh
cargo run --release -p nice-voxels-multiplayer --example measure
```

| Edits before joining | Spread over | Chunks sent | Size | Joined after (median of 5) |
| ---: | ---: | ---: | ---: | ---: |
| 1,000 | 100 m | 76 | 17 KiB | 66 ms |
| 10,000 | 312 m | 690 | 159 KiB | 0.13 s |
| 100,000 | 1 km | 7,003 | 1.6 MiB | 0.97 s |
| 100,000 | 100 m | 86 | 796 KiB | 68 ms |

* The edits are random single voxels and 1 m blocks near the ground, which is close to the worst case for size. Real buildings should compress better.
* Joining excludes drawing the world. About a third of the 0.97 s is rebuilding on the client. Most of the rest is the server comparing the edited chunks with the terrain, to send only what's different. Both use all threads; when the server only used Bevy's background threads, at most four, joining took 1.6 s.
* **An edit reaches another player after 10 ms** (median of 300; 99% within 17 ms), mostly waiting for the server's next update, 60 times a second. Add the network's own delay for real play.
* **Single-player edits are as fast as before:** shown after 1.2 to 1.4 ms (medians of the three benchmark cases, two runs), against 1.3 to 1.5 ms without a server. See [edit timings](/tech/voxel-storage.md#edit-timings).

# Known limits

* **Clients can't tell which server they reached.** The connection is encrypted, but nothing proves the server's identity, and there are no accounts.
* **A hostile player can fill a world** by editing many places, up to the edit rate. Then only chunks that are edited already can be changed.
* A full world doesn't tell the player why an edit does nothing. Only the logs do.
* A bad server can still use up a client's memory with endless players.
* The server listens on IPv4 unless told otherwise (`--bind ::`). Others can only join over the internet if the port is forwarded.

# Not tested

* Two separate computers, real internet delay or packet loss. A test does delay messages at random, in memory.
* Windows and macOS.
* More than a few players at once.
