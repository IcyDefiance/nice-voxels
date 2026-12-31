# Nice Voxels

WIP voxel-based automation game: deep, GregTech-style progression trees with Satisfactory-style
factory building and presentation. Built with [Bevy](https://bevyengine.org).

Scaffolding started from the [Bevy New 2D](https://github.com/TheBevyFlock/bevy_new_2d) template.

## Running

```sh
bevy run            # native dev build
bevy run --release  # native release build
```

The title screen lists your saved worlds, to play alone or host, and can join someone else's by address. To run a server without the game:

```sh
cargo run --release -p nice-voxels-server
```

## Contributing

[`CODE_STANDARDS.md`](CODE_STANDARDS.md) says how we write code here.

## Knowledge

Design intent, decisions and technical notes live in [`knowledge/`](knowledge/index.md), an
[Open Knowledge Format](https://github.com/open-knowledge-format/open-knowledge-format) 0.3 bundle.
