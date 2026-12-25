---
type: Technology
title: "Saving"
description: "How worlds are saved and loaded: files, crash safety, backups, versions, damaged files, measurements and known limits."
tags: [saving, architecture, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/multiplayer/src/save
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-25T02:14:47Z"
---

# Overview

The server saves its world; [the decision](/decisions/saving.md) says why it works this way. The code is in the `save` module of `nice-voxels-multiplayer`:

| Module | Purpose |
| --- | --- |
| `format` | Turns a save and a journal into bytes and back, and checks them. |
| `files` | One world's folder: opening, adding to the journal, merging. |
| `backups` | Making backups and choosing which to delete. |
| `saver` | The thread that does the writing while the server runs. |
| `worlds` | The folder with all worlds: listing, creating and deleting. |

# Files

Worlds are in `nice-voxels/worlds` in the user's data folder: `~/.local/share` on Linux, `%LOCALAPPDATA%` on Windows, `~/Library/Application Support` on macOS. Each has a folder:

| File | Contents |
| --- | --- |
| `world.save` | The whole world at one moment: name, seed, relief, [generator fingerprint](/decisions/mods.md#generators), the edited full-detail chunks as `ChunkDiff`s, and the owner's position. Never changed, only replaced. |
| `world.journal` | What happened since: `EditCommand`s in order, and the owner's position. |
| `backups/<UTC time>.save` | Earlier versions of `world.save`. |
| `lock` | Locked while a program has the world open, so a second one can't open it. The system releases it after a crash. |

Coarse chunks aren't saved; `EditedWorld::from_diffs` rebuilds them.

# Saving

* The server sends each edit it applied to the saver thread and carries on. The thread gathers edits for a second, writes them as one batch, and flushes it to the disk.
* The owner's position is saved once a minute if it changed, and when the server stops.
* Every half hour, counted across sessions, the thread merges: it replays the journal onto its own copy of the chunk differences and writes a new save. It never reads the server's world, so the server never waits for it.
* Stopping writes what's left. That covers quitting to the title, closing the window, Ctrl+C, `systemctl stop` and `docker stop`.
* If writing fails, for example because the disk is full, the edits stay queued and it tries again every 5 seconds. The pause menu and the log say so.

# Crash safety

* A new save is written to a temporary file, flushed, and renamed over the old one. Then a new journal starts.
* Each journal names the save it continues. If a crash comes between those two steps, the old journal is ignored, as its contents are already in the new save.
* A crash can leave the last batch unfinished. It is dropped, the original journal is kept as a copy, and the pause menu says so. **A crash loses about the last second.**

# Damaged files and versions

* Every part has a checksum, and every value is checked before use, as files may come from someone else.
* Damage anywhere but in an unfinished last batch is an error. Nothing on the disk is changed, and the message says where the backups are.
* The format version is `format::VERSION`. Other versions and unknown sections are refused, so an older game can't drop data it doesn't know.
* **Raise the version when the layout changes, or when `EditedWorld::apply` does something else with the same edit,** as journals are replayed with it. The test `the_layout_stays_the_same` compares the written bytes with a stored checksum, and says what to do when it fails. It doesn't notice a change in `EditedWorld::apply`.

# Restoring a backup

This is done by hand:

1. Close the game or stop the server.
2. Copy the chosen file from `backups` over `world.save`.
3. Start again. The journal belongs to a newer save, so it is set aside under another name rather than used.

# Running it

* **Play** on the title screen lists the worlds, with Play, Host and Delete for each. Deleting asks first, and deletes the backups too.
* `--world <name>` starts the game in that world, and `--host [port]` hosts it (`default` if no world is named). A world that doesn't exist is made.
* The server program takes `--world <name>` (`server` if not given) and `--worlds <folder>`. `--seed` and `--relief` are for new worlds, and give an error if an existing one has others.

Tests, benchmarks and examples use temporary folders or don't save at all. In the game's own tests, the usual folder is switched off.

# Measurements

Measured 2026-12-24 on a Ryzen 9 9950X3D and an NVMe drive with ext4, release build:

```sh
cargo run --release -p nice-voxels-multiplayer --example measure_saving
```

| Edits | Spread over | Save | Journal, if not merged | Loading | Loading, all in the journal |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 100 m | 17 KiB | 7 KiB | 19 ms | 30 ms |
| 100,000 | 100 m | 796 KiB | 666 KiB | 0.13 s | 0.15 s |
| 100,000 | 1 km | 1.6 MiB | 736 KiB | 1.1 s | 1.4 s |

* The edits are random single voxels and 1 m blocks near the ground, as in the [networking measurements](/tech/networking.md#measurements).
* **Writing a second of building** (20 edits) takes 0.36 ms, on the saver thread.
* **Merging half an hour of building** at one player's edit limit (36,000 edits) into the 1 km world takes 0.6 s, on a quarter of the threads.
* **Saving doesn't slow the server.** Updates of the 1 km world with 20 edits a second:

  | | Median | 99% within | Worst of 600 | Stopping |
  | --- | ---: | ---: | ---: | ---: |
  | Not saved | 0.22 ms | 0.30 ms | 0.89 ms | 26 ms |
  | Saved | 0.21 ms | 0.35 ms | 0.58 ms | 6 ms |
  | During a merge | 0.20 ms | 0.31 ms | 0.77 ms | 5 ms |

  The differences are noise. Stopping includes writing the last edits.

# Known limits

* All edited chunks stay in memory, twice: once in the server's world and once as differences for the saver.
* Leaving during a merge waits for it to finish.
* A world hosted for others keeps only its owner's position.
* The owner's position is stored as the eye, in `f32`, as it was before players could walk. That kept the format at version 1. Far from the origin it is rounded, and the player is moved to the nearest free place when the world opens. Whether they were flying isn't saved.

# Not tested

* A real power cut. Tests stop a merge after each step, cut the journal at every byte, and kill the server program during edits.
* Windows and macOS. The code that saves when the system ends the program is only for Linux and macOS; on Windows, stop the server with Ctrl+C.
* The menus with a real mouse and keyboard. A program clicked through them once, and pictures of them were checked.
* Network drives, where locking may not work.
