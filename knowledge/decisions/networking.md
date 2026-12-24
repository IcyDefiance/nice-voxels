---
type: Decision
title: "Networking"
description: "bevy_replicon over QUIC (bevy_quinnet) with our own link between them; own edits show at once and roll back if refused; single-player runs the server on its own thread; a small server program runs it alone."
tags: [multiplayer, networking, architecture, decision]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-24T20:58:07Z"
---

# Decision

Agreed with the maintainer on 2026-12-23, for the first networked version. [Networking](/tech/networking.md) describes how it works and what was measured.

* **Library:** [bevy_replicon](https://github.com/simgine/bevy_replicon) 0.45 for messages and replicated components, over [bevy_quinnet](https://github.com/Henauxg/bevy_quinnet) 0.24 (QUIC). The server is a Bevy app without graphics, as most game logic is expected to use Bevy's ECS.
* **Own edits show at once,** and are taken back if the server disagrees.
* **Single-player runs the server on its own thread** inside the game, connected through memory. It runs the same server code as hosting and the server program.
* **A server program,** `nice-voxels-server`, runs the server by itself. It is minimal for now.

The aim was a balance between being close to optimal and being easy to read.

# Why this library

Compared on 2026-12-23. All had releases for Bevy 0.20.

| Option | For | Against |
| --- | --- | --- |
| **bevy_replicon + bevy_quinnet** | Players, and later machines, sync as ordinary components. Visibility per client. QUIC brings encryption, congestion control and limits on size and connections. | Bevy upgrades wait for two crates. Chunks and edits need messages of our own. |
| quinn directly | Most control; no Bevy dependency. | Player and machine syncing, and async code, would be ours to write and maintain. |
| lightyear 0.31 | Built on bevy_replicon; adds component prediction with rollback, interpolation, synced ticks and inputs, and lockstep support. | Its own UDP transport has a bandwidth cap but, as far as its source shows, no congestion control. A much larger API. Its rollback covers components, not voxels. |
| renet 2 | Small and simple. | No documented congestion control. |

**`bevy_replicon_quinnet` isn't used.** Version 0.23 passes channel numbers from the network to a replicon function that panics on unknown ones, so from its source any connected client could stop the server. This wasn't reproduced or reported. Our own link checks the number, and was needed anyway to connect through memory.

**lightyear was looked at again** for walking with collision on 2026-12-24, and [passed over](/decisions/player-movement.md#staying-with-bevy_replicon). Look once more if the factory is to run in lockstep. Replicated components should mostly carry over, as it uses bevy_replicon too; the link, messages and connection code in the multiplayer crate would be rewritten.

# What this means for the factory

How the factory simulation stays in step is **not decided**. This choice rules none of these out: machine state as replicated components with visibility by distance, compact messages of our own, or sending only inputs. Replicon's cost with many thousands of machines hasn't been measured, and should be before choosing.

# See also

* [Multiplayer](/decisions/multiplayer.md), the rules this follows.
* [Server-authoritative design](/tech/server-authority.md).
