---
type: Guide
title: "Development environment"
description: "How the Nix flake dev shell provides Rust, Bevy's runtime libraries and the GitHub CLI, and how to use it."
tags: [nix, tooling, setup]
resource: https://github.com/IcyDefiance/nice-voxels/blob/main/flake.nix
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T19:47:11Z"
---

# Overview

`flake.nix` at the repository root defines the dev shell. `.envrc` holds `use flake`, so with direnv the shell loads automatically on entering the folder. Without direnv, run `nix develop`.

The shell provides:

* **Rust**: the exact toolchain pinned in `rust-toolchain.toml`, built with `rust-overlay`, including rustfmt, clippy, rust-analyzer, rust-src and the cranelift backend. See [Pinned Rust toolchain](/decisions/pinned-toolchain.md).
* **The `wasm32-unknown-unknown` target**, also from `rust-toolchain.toml`, for [mods that are wasm modules](/tech/wasm-terrain.md#in-the-game). `cargo build` builds those by itself. The game doesn't run on the web.
* **Bevy's runtime libraries**: ALSA, udev, Vulkan, Wayland and X11 libraries, on `LD_LIBRARY_PATH` too, because Bevy loads them by name at run time.
* **pkg-config**, for building crates that link system libraries.
* **gh**, the GitHub CLI, for issues, pull requests and releases. The repository is [IcyDefiance/nice-voxels](https://github.com/IcyDefiance/nice-voxels).

The platform is `x86_64-linux` only.

# Editors

For the editor to use the pinned rust-analyzer, it must load the dev shell. Use the direnv extension in VS Code or the direnv plugin in JetBrains IDEs, or start the editor from a terminal inside the repository.

# Running

```sh
bevy run            # native dev build
bevy run --release  # native release build
cargo run           # also works
```

The `bevy` CLI is installed outside the flake, with cargo, in `~/.cargo/bin`.

# CI build settings

The `ci` profile in `Cargo.toml` optimizes our own code and the twelve dependencies the tests spend the most time in, all at level 1. Measured 2026-12-24 on two cores (four threads) of a Ryzen 9 9950X3D, to resemble a GitHub runner. "Before" compiled everything without optimization, with cranelift:

| Optimized | Build everything | Run all tests |
| --- | ---: | ---: |
| Nothing (before) | 137 s | 524 s |
| Our code | 166 s | 140 s |
| **Our code and twelve dependencies** | **158 s** | **110 s** |
| Our code and every dependency | 464 s | 82 s |

* GitHub's runners are slower: the tests took 19 minutes there before this.
* CI usually has the dependencies in its cache, but not after a change of toolchain, so building everything quickly still matters.
* If a new dependency does a lot of work in the tests, add it to the list.
