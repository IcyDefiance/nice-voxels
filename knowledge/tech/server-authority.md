---
type: Technology
title: "Server-authoritative design"
description: "Draft: one server owns the world and checks every change, and single-player runs that same server locally."
tags: [multiplayer, networking, architecture]
status: draft
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-24T00:33:54Z"
---

# Status

This is a draft. The maintainer said the approach makes sense but hasn't settled on it. The rules that are decided are in [Multiplayer](/decisions/multiplayer.md).

# Proposal

* The server owns the world. Clients send commands such as "place this block", and the server checks them, applies them and sends out the result.
* Single-player runs the same server on the player's own computer, so there is one version of the game logic rather than two.
* The server runs without graphics.

# Why

* Clients can't corrupt or cheat the world, which matters most on public servers.
* Single-player and multiplayer can't drift apart, because they share the code.

# What editing showed

In-game editing (2026-12-21) follows this design without a network yet:

* **Commands are plain data.** An `EditCommand` is a shape (one voxel, or one 1 m block) and an operation (place a material, or remove). It is `Copy` and holds no references, so it can be sent or saved as it is.
* **One function changes the world.** `EditedWorld::apply` in the `nice-voxels-world` crate. In the game, the `simulation` module reads `EditRequest` messages, checks them and applies them, then sends `WorldChanged` messages to the renderer. A server would run the same system; a client would apply the commands the server sends back with the same function, to its own copy.
* **Checks are split.** `EditCommand::validate` checks what doesn't depend on the player, such as the material. Reach needs the player's position, so for now the client checks it while aiming; a server will have to check it again.
* **Only edits are stored.** `EditedWorld` keeps the chunks edits have touched, on top of terrain generated from the seed.
* **Coarse levels depend only on the full-detail voxels,** not on the order of the commands that made them; tests check both this and that replaying commands gives identical chunks. So a joining client or a saved game needs only the edited full-detail chunks (or the commands); the stored coarse chunks are a cache that could be rebuilt from them and the seed (no code does that yet).
* **Edits show one frame after they are applied** in single-player, because meshes are rebuilt at once and swapped in the next frame. A local server on its own thread would add little to that.

# Not worked out yet

* The network library and protocol.
* Whether clients show their own edits before the server confirms them.
* How a factory simulation is kept in step on clients.
* Whether the local server runs on a thread, in a separate process or inside the game's own loop.
