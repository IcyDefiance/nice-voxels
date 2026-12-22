---
type: Technology
title: "Server-authoritative design"
description: "Draft: one server owns the world and checks every change, and single-player runs that same server locally."
tags: [multiplayer, networking, architecture]
status: draft
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-21T03:12:20Z"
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

# Not worked out yet

* The network library and protocol.
* Whether clients show their own edits before the server confirms them.
* How a factory simulation is kept in step on clients.
* Whether the local server runs on a thread, in a separate process or inside the game's own loop.
