---
type: Decision
title: "Building controls"
description: "How players edit the world for now: a locked cursor, left click removes and right click places, Tab switches 1 m / 0.25 m, keys 1-8 pick a material, 4.5 m reach, no undo."
tags: [building, controls, editing, decision]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-30T03:10:28Z"
---

# Decision

Decided by the maintainer on 2026-12-21, for the first version of in-game editing.

* **Cursor:** during play the cursor is locked in the middle of the screen with a crosshair, and the mouse always turns the camera. Pausing (Esc or P) frees it, and so does switching to another window. Clicks only edit while it is locked, so the click that returns to the game does nothing.
* **Mouse:** left click removes, right click places.
* **Modes:** Tab switches between 1 m blocks (the default) and 0.25 m voxels. See [Two-scale building](/decisions/two-scale-building.md).
* **Materials:** keys 1 to 8 pick from a placeholder palette: stone, dirt, grass and snow from the terrain, plus wood, brick, white and dark grey. All are plain opaque colours until there are real materials. They are the first eight that players can place, in the order [the plugins register them](/decisions/mods.md).
* **Moving,** since 2026-12-24: WASD walks, Shift sprints, Space jumps, left Ctrl crouches, and F switches flying on and off. While flying, E and Q go up and down, Shift goes faster and the scroll wheel changes the speed. See [Player movement](/decisions/player-movement.md).
* **Reach:** 4.5 m from the player's eye, as in Minecraft, because it feels right. The server checks it too. Tools and machines may build faster and further later.
* **Nobody is walled in:** placing into a walking player is refused, and the outline turns red. Decided on 2026-12-24.
* **Placing a 1 m block fills only the air in its cell.** It never destroys terrain or 0.25 m detail already there. Removing in 1 m mode clears the whole cell.
* **No undo** for now. The client already records what its unconfirmed edits overwrote, but in multiplayer an undo is a command of its own that the server must check, since someone else may have built there since.

# How it works

* The target comes from a ray cast through the voxel data, not the meshes, from the camera along its view.
* A white outline shows what a left click would remove; a faint yellow one shows where a right click would place, in the cell across the face aimed at.
* Clicks become edit commands; see [Multiplayer](/decisions/multiplayer.md) and [Server-authoritative design](/tech/server-authority.md).

# Open questions

* Whether the reach should differ between the two modes.
* How the palette grows into real materials and an inventory. The maintainer's thinking on 2026-12-24, not decided: at first players only hold things in their hands and set them down, then make a basket, a backpack, and later carts and maybe vehicles. Keys 1 to 8 stay until something like that exists.
