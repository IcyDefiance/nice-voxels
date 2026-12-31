---
type: Decision
title: "Native desktop only"
description: "Nice Voxels ships for Linux, Windows and macOS only; web (wasm) builds were removed."
tags: [platforms, build, decision]
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-20T18:51:40Z"
---

# Decision

The game is built for native desktop only: Linux, Windows and macOS. There is no web (wasm32) build. Mods are a separate matter: they [become wasm modules](/decisions/wasm-mods.md) that the native game runs.

# Why

A large voxel automation game needs lots of memory, CPU threads and fast file access, all of which a browser restricts. Without a web target, the code can use native-only crates and threads freely, and CI doesn't need to check a wasm build.

# What was removed

The project came from the Bevy New 2D template, which supports the web. These parts were removed:

* The Bevy CLI web settings and the `web-release` profile in `Cargo.toml`.
* The "Check web" CI job.
* The web build and GitHub Pages deployment in the release workflow.
* The web run tasks for VS Code and JetBrains.
* Web-only code: the hidden Exit button, `fit_canvas_to_parent`, and `AssetMetaCheck::Never`.

itch.io deployment was kept, because itch.io hosts desktop builds too.

# Revisiting

Bringing web support back would mean re-adding the above, and keeping the game's code free of things wasm can't do (native threads, direct file access).
