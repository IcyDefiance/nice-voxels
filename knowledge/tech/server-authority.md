---
type: Technology
title: "Server-authoritative design"
description: "One server owns the world and checks every change, and single-player runs that same server locally."
tags: [multiplayer, networking, architecture]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-25T01:48:31Z"
---

# Design

Built on 2026-12-23. [Networking](/tech/networking.md) explains how it works, and [the networking decision](/decisions/networking.md) why it was built this way.

* The server owns the world. Clients send commands such as "place this block", and the server checks them, applies them and sends out the result.
* Single-player runs the same server on the player's own computer, so there is one version of the game logic rather than two.
* The server runs without graphics.
* The server also decides where players are: it repeats their inputs instead of believing their positions. See [player movement](/tech/player-movement.md).

# Why

* Clients can't corrupt or cheat the world, which matters most on public servers.
* Single-player and multiplayer can't drift apart, because they share the code.

# What editing showed

In-game editing (2026-12-21) followed this design before there was a network, which is why adding one changed little:

* **Commands are plain data.** An `EditCommand` is a shape (one voxel, or one 1 m block) and an operation (place a material, or remove). It is `Copy` and holds no references, so it can be sent or saved as it is.
* **One function changes the world.** `EditedWorld::apply` in the `nice-voxels-world` crate. The server runs it for every client, and each client applies the commands the server sends back with the same function, to its own copy.
* **Checks are split.** `EditCommand::validate` checks what must hold for any edit, also one read from a save: the place is in the world and the material exists. `validate_request` also checks that players can place the material, for edits a client asks for. Reach needs the player's position, so the client checks it while aiming and the server checks it again, against its own position for the player.
* **Only edits are stored.** `EditedWorld` keeps the chunks edits have touched, on top of terrain generated from the seed.
* **Coarse levels depend only on the full-detail voxels,** not on the order of the commands that made them; tests check both this and that replaying commands gives identical chunks. So a joining client or a saved game needs only the edited full-detail chunks (or the commands); the stored coarse chunks are a cache, which `EditedWorld::from_diffs` rebuilds from them and the seed. [Saving](/tech/saving.md) uses both: a save holds the chunks, and its journal the commands since.
* **Edits show one frame after they are applied** in single-player, because meshes are rebuilt at once and swapped in the next frame. With a local server the client still shows its own edits at once, so this hasn't changed.

# Not worked out yet

* How a factory simulation is kept in step on clients.
