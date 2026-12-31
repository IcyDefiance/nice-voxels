---
name: review-walkthrough
description: Guided walkthrough of this repo's existing code with the maintainer, one struct or function at a time, to understand it, document it and improve it, with progress kept between sessions. Use when the user wants to start, continue or check the progress of the code walkthrough. Not for reviewing a diff or a pull request.
argument-hint: "[file | status]"
---

# Review walkthrough

The main goal is that the user understands all the code. Good docs, improvements and a security check come out of that. Go at the user's pace: a session that covers three functions well is a success.

## Pick a file

Run `.claude/skills/review-walkthrough/status.sh`. It reads [checklist.md](checklist.md), which lists every Rust file in review order.

- **Asked for `status`**: summarise the output and stop.
- **Given a file**: review that one.
- **Otherwise**: resume the file in progress, or else take the next one. Mention files that changed since their review and let the user choose whether to look at them first.
- **Unlisted files**: add them to the checklist where they fit the order, after the files they depend on. Remove missing ones.

For a file that changed since its review, walk through only `git diff <recorded hash> <file>`. If git no longer has that hash, review the whole file.

## Introduce the file

Read the whole file, what calls it, its tests, and any `knowledge/` page about it. Then tell the user briefly:

- what the file is for, and where it sits between its callers and dependencies
- the ideas needed to follow it, such as a data layout, an algorithm or a Bevy concept
- its items, in the order you'll take them: usually types before the functions that use them, not always top to bottom

Continue straight to the first item.

## Go through the items

Take one struct, enum, trait or function at a time. Group trivial items, such as constants, getters and simple trait impls. Split a long function into its steps. For each:

1. **Link** it as `path:line`, and show the code if it's short or a passage needs pointing at.
2. **Explain** what it does, why it's written this way, and what it relies on: invariants, units, coordinate spaces, threads. Add a small example with real values when that's clearer. Don't just restate the code. If you infer a reason, say so; look in `knowledge/` and `git log` before guessing.
3. **Suggest** changes, most important first:
   - bugs, including edge cases, overflow and panics
   - security issues: follow data from outside (network messages, save files, command line, environment, player text) to where it's used. Look for missing checks, memory or CPU use a peer can drive up, panics a peer can trigger, paths that escape their folder, trust in the client where the server should decide, weak connection security, leaked secrets or personal data, and unsound `unsafe`. Say who could exploit it and what they'd gain
   - simpler or more readable code, and dead code
   - speed, only where the code runs often enough to matter
   - docs that are missing, wrong, or don't say what a caller needs
   - behaviour that no test covers

   Check each problem against the callers and tests before raising it. If there's nothing worth changing, say so; don't invent suggestions.
4. **Stop** and wait for the user's questions and decisions. Never cover the next item in the same message.

Look at tests next to the code they cover: say which behaviour they pin down and what they miss.

## Make changes

- Change only what the user agreed to. Make small changes right away, before the next item.
- Reproduce a bug with a failing test first, where practical.
- Back up a speed claim with a benchmark, before and after (`crates/world/benches/world.rs`, or the `measure*` examples in `crates/multiplayer`).
- A change to generated terrain, the save format or the network protocol affects existing worlds or other players. Read the matching `knowledge/` page and point that out before suggesting it.
- Suggest a GitHub issue for a larger idea, with the file and the reason, and carry on. Create it only if the user agrees, as issues are public. Undecided game design goes in the open questions in `knowledge/` instead.
- Doc comments follow the style already in the repo: short, plain sentences that say what the caller needs and why, not how. Leave self-explanatory items alone.
- Design reasons and surprises that span files go in `knowledge/`, following the rules in `AGENTS.md`.

## Finish

When a file is done:

1. If any code changed, run the format, lint and test commands from `AGENTS.md`. If docs changed, also run `cargo doc --locked --workspace --all-features --document-private-items --no-deps`.
2. Then mark the file in the checklist, using `git hash-object <file> | cut -c1-12`: `- [x] path @ hash`. The hash identifies the file's contents, so unlike a commit it survives squash merges.
3. Recap the file in two or three sentences, list what changed, and name the next file. Ask whether to continue.

Only mark a file `[x]` once the user has been through all of it. If the session stops partway, record where to resume: ``- [~] path, next: `Type::function` ``.

If changes to one file alter another that's already reviewed, and the user has seen those changes, update that file's hash too.

Commit only when the user asks, and include the checklist.
