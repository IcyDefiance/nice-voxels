# Directory Update Log

## 2026-12-20

* **World rendering**: The game now draws the voxel world. Added [world rendering](/tech/world-rendering.md) with GPU measurements out to 16.4 km, and a recommendation to stay with ordinary Bevy meshes.
* **Decisions**: Added [view distance](/decisions/view-distance.md), [machine placement](/decisions/machine-placement.md) and [multiplayer](/decisions/multiplayer.md). Added a draft of a [server-authoritative design](/tech/server-authority.md).
* **Voxels**: Added the [two-scale building](/decisions/two-scale-building.md) decision (0.25 m voxels, building in 1 m blocks or single voxels) and [voxel storage and meshing](/tech/voxel-storage.md), with the 62³ chunk choice and the first benchmark results.
* **UI approach**: Added the [UI approach](/decisions/ui-approach.md) decision: built-in Bevy UI for the game, bevy_egui for tools, render-to-texture for screens on machines.
* **Initialization**: Created the bundle with the game vision, the native-only and pinned-toolchain decisions, and notes on the engine and development environment.
