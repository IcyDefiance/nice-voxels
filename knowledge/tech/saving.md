---
type: Technology
title: "Saving"
description: "How worlds are saved and loaded: files, crash safety, backups, versions, damaged files, measurements and known limits."
tags: [saving, architecture, performance]
resource: https://github.com/IcyDefiance/nice-voxels/tree/main/crates/multiplayer/src/save
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-31T04:12:43Z"
---

# Overview

The server saves its world; [the decision](/decisions/saving.md) says why it works this way. The code is in the `save` module of `nice-voxels-multiplayer`:

| Module | Purpose |
| --- | --- |
| `format` | Turns a save and a journal into bytes and back, and checks them. |
| `files` | One world's folder: opening, adding to the journal, merging. |
| `backups` | Making backups, choosing which to delete, and restoring them. |
| `saver` | The thread that does the writing while the server runs. |
| `worlds` | The folder with all worlds: listing, creating and deleting. |

# Files

Worlds are in `nice-voxels/worlds` in the user's data folder: `~/.local/share` on Linux, `%LOCALAPPDATA%` on Windows, `~/Library/Application Support` on macOS. Each has a folder:

| File | Contents |
| --- | --- |
| `world.save` | The whole world at one moment: name, seed, relief, [the generator's id and fingerprint](/decisions/mods.md#generators), the ids of [the materials](/decisions/mods.md#materials) in the order of the numbers they had, the edited full-detail chunks as `ChunkDiff`s, and the owner's position. Never changed, only replaced. |
| `world.journal` | What happened since: `EditCommand`s in order, and the owner's position. |
| `backups/<UTC time>.save` | Earlier versions of `world.save`. |
| `backups/materials-<UTC time>-1/` | The save and journal as they were before [materials changed](#changed-materials). Never deleted by the game. |
| `backups/replaced-<UTC time>-1/` | The save and journal as they were before [a backup was restored](#restoring-a-backup). Never deleted by the game. |
| `lock` | Locked while a program has the world open, so a second one can't open it. The system releases it after a crash. |

Coarse chunks aren't saved; `EditedWorld::from_diffs` rebuilds them.

# Saving

* The server sends each edit it applied to the saver thread and carries on. The thread gathers edits for a second, writes them as one batch, and flushes it to the disk.
* The owner's position is saved once a minute if it changed, and when the server stops.
* Every half hour, counted across sessions, the thread merges: it replays the journal onto its own copy of the chunk differences and writes a new save. It never reads the server's world, so the server never waits for it.
* Stopping writes what's left. That covers quitting to the title, closing the window, Ctrl+C, `systemctl stop` and `docker stop`.
* If the server itself crashes, for example because of a mod, the world is still saved when its thread drops it. Only the owner's position may be up to a minute old. This needs panics to unwind, so don't set `panic = "abort"`.
* If writing fails, for example because the disk is full, the edits stay queued and it tries again every 5 seconds. The pause menu and the log say so. If only a merge or a backup fails, they say that the changes are saved, and it tries again every minute.

# Crash safety

* A new save is written to a temporary file, flushed, and renamed over the old one. Then a new journal starts.
* Each save has a random id (UUID v4), and each journal has the id of the save it continues. A journal of any other save is set aside, never used or deleted. If a crash comes between those two steps, that happens to the old journal too, although its contents are already in the new save. The two cases look the same, so the player is told about both.
* A crash can leave the last batch unfinished. It is dropped, the original journal is kept as a copy, and the pause menu says so. **A crash loses about the last second.**

# Damaged files and versions

* Every part has a checksum, and every value is checked before use, as files may come from someone else.
* Damage anywhere but in an unfinished last batch is an error. Nothing on the disk is changed, and the message says where the backups are and how to go back to one.
* The format version is `format::VERSION`. Other versions and unknown sections are refused, so an older game can't drop data it doesn't know.
* A world is also refused, with a message naming the cause, if the game doesn't have its generator, or if the generator makes different terrain now.
* **Raise the version when the layout changes, or when `EditedWorld::apply` does something else with the same edit,** as journals are replayed with it. The test `the_layout_stays_the_same` compares the written bytes with a stored checksum, and says what to do when it fails. It doesn't notice a change in `EditedWorld::apply`.

# Older versions

Worlds in an older format are refused, and their files are left alone. Until 1.0, [existing worlds needn't keep opening](/decisions/saving.md).

The game could convert version 1 until 2026-12-27. That code is in [`old.rs`](https://github.com/IcyDefiance/nice-voxels/blob/957322520e14873e0cb8cdb5427eb3a99db057b1/crates/multiplayer/src/save/old.rs) and its callers, for when worlds have to keep opening.

Version 3 stores the owner's position as it is in the game, where version 2 rounded it. It also gives saves ids instead of numbers that count up. Those repeated after going back to a backup, so a journal could be used with the wrong save.

# Changed materials

A material's number depends on the plugins, so a world may have been saved with other numbers than the game has now. If the save's list of ids isn't exactly the game's, `MaterialRegistry::renumber` changes every number in the chunks and the journal:

* **Materials that are still there** get their new number, and [renamed ones](/decisions/mods.md#renaming-a-material) that of their new id.
* **Materials whose plugin is gone** become [Missing](/decisions/mods.md#missing-materials), for good. The log lists them, and the pause menu shows the first few and where the original is.

This is safe to interrupt at any point. The new numbers are checked in memory by building the world, then the originals are copied to a folder in `backups`, and only then are the new save and an empty journal written. All of it happens before play starts, so a journal never holds a number that means something else in its save. This also happens if plugins only added materials or changed their order.

Edits in a journal are only renumbered and checked if it continues the save. Otherwise an older save couldn't be put back next to a journal with newer materials.

# Restoring a backup

The **Backups** button in the list of worlds opens a menu with a world's backups, newest first, and a Restore button for each, which asks before it does anything. Worlds that can't be played have it too, if they have backups. `Worlds::restore` does the work:

1. It locks the world, so a world that's open is refused, and checks the backup's checksums. If either fails, nothing changes. A file made to have the right checksums but impossible contents gets through, and is only refused when the world is opened.
2. It copies the save and journal to a `replaced-` folder, which is a backup like any other. Restoring that one undoes it. If this fails, for example because the disk is full, nothing changes either.
3. It moves files that can't be read to that folder too, so a failing disk doesn't prevent restoring.
4. It replaces the save, and then replaces or removes the journal. If this stops halfway, the originals are in the `replaced-` folder, and restoring can be repeated. The menu says so after an error.

The backup itself is only read, so it can be restored again. Those for each half hour of play can still be deleted later, as new ones are made.

By hand, for example for a server:

1. Stop the server.
2. Move `world.save` and `world.journal` to another folder. **Don't leave the journal:** the newest backup is often the same as the save, so the journal would continue it, and nothing would be restored.
3. Copy the chosen file from `backups` to `world.save`. From a `materials-` or `replaced-` folder, copy both files.
4. Start again.

# Running it

* **Play** on the title screen lists the worlds, with Play, Host, [Backups](#restoring-a-backup) and Delete for each. Deleting asks first, and deletes the backups too.
* `--world <name>` starts the game in that world, and `--host [port]` hosts it (`default` if no world is named). A world that doesn't exist is made.
* The server program takes `--world <name>` (`server` if not given) and `--worlds <folder>`. `--seed` and `--relief` are for new worlds, and give an error if an existing one has others.

Tests, benchmarks and examples use temporary folders or don't save at all. In the game's own tests, the usual folder is switched off.

# Measurements

Measured 2026-12-28 on a Ryzen 9 9950X3D and an NVMe drive with ext4, release build, while another program used about four cores:

```sh
cargo run --release -p nice-voxels-multiplayer --example measure_saving
```

| Edits | Spread over | Save | Journal, if not merged | Loading | Loading, all in the journal |
| ---: | ---: | ---: | ---: | ---: | ---: |
| 1,000 | 100 m | 17 KiB | 7 KiB | 7 ms | 12 ms |
| 100,000 | 100 m | 796 KiB | 666 KiB | 12 ms | 23 ms |
| 100,000 | 1 km | 1.6 MiB | 736 KiB | 0.31 s | 0.63 s |

* The edits are random single voxels and 1 m blocks near the ground, as in the [networking measurements](/tech/networking.md#measurements).
* **Writing a second of building** (20 edits) takes 0.37 ms, on the saver thread.
* **Merging half an hour of building** at one player's edit limit (36,000 edits) into the 1 km world takes 0.7 s, on a quarter of the threads.
* **Saving doesn't slow the server.** Updates of the 1 km world with 20 edits a second:

  | | Median | 99% within | Worst of 600 | Stopping |
  | --- | ---: | ---: | ---: | ---: |
  | Not saved | 0.21 ms | 1.0 ms | 1.4 ms | 24 ms |
  | Saved | 0.14 ms | 0.6 ms | 1.1 ms | 26 ms |
  | During a merge | 0.16 ms | 0.7 ms | 3.1 ms | 24 ms |

  The differences are noise. On a less busy computer, 99% were within 0.35 ms. Stopping includes writing the last edits.

# Known limits

* All edited chunks stay in memory, twice: once in the server's world and once as differences for the saver.
* Leaving during a merge waits for it to finish.
* A world hosted for others keeps only its owner's position.
* An owner who was flying starts walking when the world opens again.

# Not tested

* A real power cut. Tests stop a merge after each step, cut the journal at every byte, and kill the server program during edits.
* Windows and macOS. The code that saves when the system ends the program is only for Linux and macOS; on Windows, stop the server with Ctrl+C.
* The menus with a real mouse and keyboard. A program clicked through them once, and pictures of them were checked.
* Network drives, where locking may not work.
