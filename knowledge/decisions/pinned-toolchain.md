---
type: Decision
title: "Pinned Rust toolchain"
description: "The project uses one pinned Rust nightly, set in rust-toolchain.toml and used by the Nix dev shell, rustup and CI alike."
tags: [rust, toolchain, ci, decision]
resource: https://github.com/IcyDefiance/nice-voxels/blob/main/rust-toolchain.toml
generated:
  by: claude-code/claude-opus-5-5
  at: "2026-12-20T18:51:40Z"
---

# Decision

The Rust version is set in exactly one place: `rust-toolchain.toml` at the repository root. It currently pins `nightly-2026-05-28`.

Everything reads that file:

* **The Nix dev shell** builds the toolchain from it with `rust-overlay`. See [Development environment](/tech/dev-environment.md).
* **rustup** honours it automatically in this folder, for anyone not using Nix.
* **CI and release workflows** run `rustup toolchain install`, which installs the toolchain the file names.

# Why

Before this, local builds used whatever nightly rustup had installed, while CI pinned its own. Builds could pass locally and fail in CI, or break when a new nightly came out.

# Why this nightly

`bevy_lint` only works on one specific nightly. CI's Bevy lints job installs `bevy_lint` on the nightly that the [bevy_cli project pins](https://github.com/TheBevyFlock/bevy_cli/blob/main/rust-toolchain.toml). Keep this project's channel the same, or that job breaks.

# Upgrading

1. Change `channel` in `rust-toolchain.toml`, usually to match a new `bevy_lint` release.
2. Run `nix flake update rust-overlay` so the dev shell can see the new nightly.
3. Build, run clippy, and let CI confirm.
