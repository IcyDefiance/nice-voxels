---
type: Decision
title: "UI approach"
description: "Player UI uses Bevy's built-in bevy_ui, bevy_ui_widgets and BSN; developer tools use bevy_egui; screens on machines render UI to a texture."
tags: [ui, bevy, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-20T22:30:31Z"
---

# Decision

| Use | Approach |
| --- | --- |
| Player-facing UI: menus, HUD, inventories, machine panels, tooltips | Bevy's built-in `bevy_ui` for layout, `bevy_ui_widgets` for headless widgets, BSN to declare UI trees, styled by the game's own `theme` module. |
| Developer tools: inspectors, tuning sliders, debug overlays | [`bevy_egui`](https://github.com/vladbat00/bevy_egui), in dev builds only. |
| Screens on machines in the world | `bevy_ui` rendered to a texture and applied to the machine's mesh. |

# Why

* Since Bevy 0.18, much of what third-party UI crates offered is built into Bevy. Staying on the built-in stack means no waiting for a crate to catch up after each Bevy release, roughly every six months.
* UI nodes are ordinary ECS entities, so panels can query game state directly and react with observers.
* `bevy_ui_widgets` handles behaviour and accessibility but has no look, so the game keeps its own style.
* `bevy_egui` is quick for tools but hard to make look like part of the game, and it sits outside the ECS, so it stays out of the player UI.
* Feathers, Bevy's styled widget set, is built for the future Bevy editor and has an editor look. It is an option for internal tools, not for the game's own UI.

# Alternatives considered

As of December 2026:

* [`bevy_lunex`](https://github.com/bytestring-net/bevy_lunex): retained layouts with world-space UI. The main alternative for screens on machines, if render-to-texture turns out too limited.
* [`haalka`](https://github.com/databasedav/haalka): reactive, signal-based UI. Not chosen; the built-in stack covers the need.
* `quill`: no sign of recent maintenance.
* [`bevy_cobweb_ui`](https://github.com/UkoeHB/bevy_cobweb_ui): archived in January 2026.

# Screens on machines

Bevy's [`render_ui_to_texture` example](https://github.com/bevyengine/bevy/blob/v0.20.1/examples/ui/render_ui_to_texture.rs) shows the pattern:

1. Create a texture with `Image::new_target_texture`.
2. Spawn a `Camera2d` with `RenderTarget::Image(handle)` and a negative `order`, so it draws before the main 3D camera.
3. Add `UiTargetCamera(camera)` to the root `Node` of the screen's UI tree.
4. Use the texture as the machine material's `base_color_texture` or emissive texture.
5. Forward the mouse: cast a ray from the cursor, take the hit's texture (UV) position, and report it as a custom pointer (`PointerId::Custom`). Hover, click and drag then work on the screen. This system is written once for all screens.

Each screen costs a camera, a render pass and a texture, so live screens on every machine won't scale. Ways to keep it cheap:

* Activate a screen's camera only when its contents change or the player is near.
* Show distant machines with an emissive status colour or a cached last frame.
* Share one texture between machines showing the same thing, such as "idle" or "no power".
* Keep resolution low: 128–256 px is enough for small screens.
* Keep the machine's screen a simple status readout, and open the detailed panel on interaction.

# Practices

* Don't rebuild whole panels every frame. Update only the entities that changed, driven by observers or `Changed<T>` filters. This matters once inventories have hundreds of slots.
* BSN syntax changed in 0.20 (scene references need an `@` prefix). Use examples written for the Bevy version the game is on.

# Open questions

* Which machines get screens, and what they show.
* Whether detailed machine panels open on the in-world screen or as 2D UI over the game.
* Whether tools use `bevy_egui` alone or Feathers as well.
