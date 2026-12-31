# Tech

* [Engine](engine.md) - Bevy 0.20 with only the 3D, UI and audio features, and how the app is structured.
* [Development environment](dev-environment.md) - The Nix flake dev shell: Rust, runtime libraries and the GitHub CLI.
* [Voxel storage and meshing](voxel-storage.md) - 62³ paletted chunks, binary greedy meshing, LOD and editing, with benchmark results for a 2 km view and for edits.
* [World rendering](world-rendering.md) - How the game streams and draws the voxel world out to 16.4 km, with GPU measurements.
* [Server-authoritative design](server-authority.md) - One server owns the world, and single-player runs that same server locally.
* [Networking](networking.md) - Joining, edits, prediction, limits on untrusted input, measurements and known limits.
* [Player movement](player-movement.md) - How walking, collision, prediction and corrections work, what the server refuses, measurements and known limits.
* [Saving](saving.md) - How worlds are saved and loaded: files, crash safety, backups, versions, damaged files, measurements and known limits.
* [Writing a mod](writing-a-mod.md) - How to add materials and terrain with a Bevy plugin, and what must stay the same once players have worlds with it.
* [Terrain as a wasm module](wasm-terrain.md) - How fast the hills are as a wasm module, how to get chunks out of it, what limits cost, and what that means for the interface between the game and mods.
