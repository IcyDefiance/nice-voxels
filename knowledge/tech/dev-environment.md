---
type: Guide
title: "Development environment"
description: "How the Nix flake dev shell provides Rust, Bevy's runtime libraries and the GitHub CLI, and how to use it."
tags: [nix, tooling, setup]
resource: https://github.com/IcyDefiance/nice-voxels/blob/main/flake.nix
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-20T18:51:40Z"
---

# Overview

`flake.nix` at the repository root defines the dev shell. `.envrc` holds `use flake`, so with direnv the shell loads automatically on entering the folder. Without direnv, run `nix develop`.

The shell provides:

* **Rust**: the exact toolchain pinned in `rust-toolchain.toml`, built with `rust-overlay`, including rustfmt, clippy, rust-analyzer, rust-src and the cranelift backend. See [Pinned Rust toolchain](/decisions/pinned-toolchain.md).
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
