---
type: Decision
title: "Changing the terrain generator"
description: "Draft: old worlds keep the ground they were made with, while new ores can still be added to them wherever nobody has dug."
status: draft
tags: [saving, terrain, world-generation]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-25T02:14:47Z"
---

# Problem

A save holds only what players changed; the rest comes from the generator. If the generator changes, the ground moves under existing factories. But if an old world kept its old generator entirely, an update's new ore could never appear in it, and neither could anything made from it.

# Idea

The maintainer liked this on 2026-12-23. It is meant for the work on real world generation, and nothing of it is built. The generator is split in two:

* **Shape** (ground, caves): fixed when a world is made. Released versions stay in the code.
* **Additions** (ores and similar): layers that only replace untouched rock. An update can add a new layer to an existing world. Layers a world already has keep their version.

The new ore then appears everywhere nobody has dug, even close to a factory. Dug-out space stays empty, because the save holds it.

# Known flaw

Stone put back exactly where stone was dug counts as untouched, as nothing differs from the generated terrain. A new ore could appear in it.

# Until then

A save records the generator's [fingerprint](/decisions/mods.md#generators), a hash of sample terrain. If it differs, the world is refused with a message, and its files stay as they are.
