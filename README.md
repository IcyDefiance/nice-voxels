# Nice Voxels

WIP voxel-based automation game: deep, GregTech-style progression trees with Satisfactory-style
factory building and presentation. Built with [Bevy](https://bevyengine.org).

Scaffolding started from the [Bevy New 2D](https://github.com/TheBevyFlock/bevy_new_2d) template.

## Running

```sh
bevy run            # native dev build
bevy run --release  # native release build
```

The title screen can host a game or join one by address. To run a server without the game:

```sh
cargo run --release -p nice-voxels-multiplayer --bin nice-voxels-server
```

## Knowledge

Design intent, decisions and technical notes live in [`knowledge/`](knowledge/index.md), an
[Open Knowledge Format](https://github.com/open-knowledge-format/open-knowledge-format) 0.3 bundle.
