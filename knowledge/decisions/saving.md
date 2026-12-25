---
type: Decision
title: "Saving"
description: "The server saves each world as a full save plus a live journal of edits, with half-hourly backups; saves from another terrain generator are refused for now."
tags: [saving, architecture, decision]
generated:
  by: claude-code/claude-opus-5-6
  at: "2026-12-25T21:28:13Z"
---

# Decision

Agreed with the maintainer on 2026-12-23 and 2026-12-24. [Saving](/tech/saving.md) describes how it works and what was measured.

* **The server saves,** so playing alone, hosting and the server program share the code. A client of someone else's server saves nothing.
* **A full save plus a live journal.** Edits are added to the journal about once a second. Every half hour both are merged into a new save.
* **Backups:** each merge makes one. The newest 20 are kept, plus the last one of each of the 7 most recent days that have any.
* **Only the world owner's position** is saved: the player in the server's own process. Guests start at the spawn point, as there are no accounts to recognise them by.
* **A save from another terrain generator is refused** for now, and left untouched. See [changing the generator](/decisions/generator-changes.md) for the plan.
* **Before 1.0, worlds may stop opening** after any change, and it needs no conversion. Decided by the maintainer on 2026-12-25.

# Why a journal

Measured on 2026-12-24 with 100,000 edits spread over 1 km (7,003 chunks), saving 20 new edits, and 1,200:

| Layout | 20 edits | 1,200 edits | Notes |
| --- | ---: | ---: | --- |
| Journal of edits | 0.4 ms | 0.4 ms | 154 B and 9 KB written |
| Rewriting the whole save | 5.4 ms | 261 ms | Most of it is comparing the changed chunks with the terrain |
| [redb](https://github.com/cberner/redb), an embedded database | 4.4 ms | 249 ms | The same comparing; its file grew to 8.7 MiB, against 1.6 MiB |

* The journal holds the edits themselves, about 7 bytes each, rather than the changed chunks.
* It is only ever added to, so a crash can't damage what's already in it. A second full copy edited in place could be left half-changed.
* Each batch has a checksum instead of an end marker. A disk may write the end of a batch before its middle, so after a power cut a marker could be there with a gap before it.
* **Whole chunks** would take 66 MiB instead of 1.6 MiB in that world, even compressed. **Compressing** the differences with LZ4 only halves an already small file, so it was left out.

# Bevy's DynamicWorld

Bevy can turn chosen entities and components into data and back. It isn't used now, and is a candidate for machines. Checked in Bevy 0.20.1's source on 2026-12-23:

* It covers only the conversion. Files, crash safety, versions and backups would still be ours.
* Today there is one position to save, which takes a few lines with `serde`. It would add Bevy's asset and camera crates to the server program.
* Its strength is that references between entities are right after loading, which machines will need.
* It names components by their Rust path, so renaming or moving a type breaks old saves without a migration. One unknown type fails the whole load. It copies components one by one while holding the world, which has to be measured with many machines.

# Open questions

* How machines are saved: with `DynamicWorld` or our own format. The save file has room for either, as a new section with a new format version.
* How often to save machines. They change constantly, so they can't be logged like edits.
* How to keep machines in step with edits after a crash, when the journal is newer than the last saved machines.
* How a guest gets their own position and belongings back. This needs a way to recognise players.
