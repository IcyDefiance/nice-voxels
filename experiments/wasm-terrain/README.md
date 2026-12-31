# Experiment: terrain as a wasm module

Runs the game's hills as a wasm module and compares them with the native ones, for [issue 49](https://github.com/IcyDefiance/nice-voxels/issues/49). The game doesn't use any of this.

| Folder | Contents |
| --- | --- |
| `hills` | The game's own terrain source, copied while building, so it can't drift apart |
| `guest` | The hills as a plain wasm module |
| `guest-component` | The same with the component model |
| `host` | Runs them and measures |

In the Nix dev shell, in this folder:

```sh
./build.sh
cargo run --release -p hills-host check
taskset -c 2,3 cargo run --release -p hills-host time
cargo run --release -p hills-host memory
cargo run --release -p hills-host load
```

The results and what they mean are in [`knowledge/tech/wasm-terrain.md`](../../knowledge/tech/wasm-terrain.md).
