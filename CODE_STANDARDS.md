# Code standards

How we write code in Nice Voxels. Clippy and `rustfmt` check what they can; this is the rest.

The code should be easy to read first. Speed comes first only where it has been measured to matter. These are defaults, not laws: break one when the code gets clearer, not just shorter.

## Layout

- **Imports are one block**, sorted by `rustfmt`, without blank lines between groups. Many files still have groups; change them when you work on the file anyway.
- **An `impl` comes directly after its type.** A type that only supports another one comes before it.
- **Put a blank line between the steps of a function.**
- **Order methods by what belongs together,** not by visibility.

## Names and types

- **Use names that say what something is.** `p` or `l` is only fine where its meaning is obvious at a glance.
- **Prefer a type to a plain number** when values could be mixed up, or when it can hold the logic. `Voxel`, `Face` and `FaceMask` are examples. Don't add one if it causes more conversions than mistakes it prevents: `LocalPos` is only an alias.
- **Return a small struct instead of a tuple** if the fields could be confused, such as two `usize` or two `Vec<u8>`.
- **Use an enum or `EnumSet`** instead of numbered cases, bit flags or several `bool`s.
- **Create vectors with the short functions,** such as `vec3(x, y, z)`. Clippy checks this. For a position in a chunk, use `local_pos(x, y, z)`.
- **A tuple struct with one obvious value is fine.** Write `.0` rather than stacking `*`.

## Functions

- **No side effects in closures** that are passed to things like `map` or `unwrap_or_else`. Use `match`, `if` or a loop:

  ```rust
  // Not this:
  let index = known.unwrap_or_else(|| {
      palette.push(voxel);
      palette.len() - 1
  });

  // But this:
  let index = match known {
      Some(index) => index,
      None => {
          palette.push(voxel);
          palette.len() - 1
      }
  };
  ```

- **Use `if` for a yes-or-no question.** Save `match` for telling several cases apart.
- **Take only what callers really vary.** If every caller passes the same thing, look it up inside.
- **Let a type do its own work.** If a caller takes something out of a value only to pass it back in, that belongs in a method.
- **Don't build a list only to throw most of it away.** Filter first.
- **Split a function where it has clear steps,** but not if the pieces only make sense together.

## Docs and comments

- **Doc comments say what an item does** and what a caller needs to know. They don't say where it's used, as nobody keeps that up to date.
- **Comments say why,** when the code can't. Leave out what the code already says.
- **Explain how something works in rustdoc,** at the top of its module: the ideas, the steps, and what happens when they fail. `save/backups.rs` is an example. `knowledge/` holds notes for AI agents, so don't expect people to read it.
- **Don't list a module's contents in its docs.** `rustdoc` does that. Explain how they work together instead.
- **Leave out why we didn't choose another library or design.** That goes in `knowledge/decisions/`.
- **Use short, plain sentences.**

To read the docs of this project alone:

```sh
cargo doc --workspace --no-deps --document-private-items --open
```

## Errors

- **Derive errors with `thiserror`.** Many of the messages reach the player, so write them for the player.
- **Don't use `{:?}` in messages that players may see.** It's meant for debugging, and doubles the backslashes in Windows paths, for example. Write the quotes yourself, as in `#[error("\"{0}\" is registered twice")]`. In logs, `{:?}` is fine, and better for text from outside, as it shows hidden characters.
- **Only panic for mistakes in our own code.** Anything that can go wrong from outside, such as files, the network or what a player types, returns an error. If something can't fail, first look for a way to write it without `expect`. Otherwise, say why it can't: `.expect("there's always another number")`. Use `unwrap` only in tests.
- **After a failure, say what state things are in.** If something may be half done, the error says so, and trying again should work.

## Untrusted input

Network messages, save files and anything else from outside may be made to do harm.

- **Check it where it comes in,** and refuse what makes no sense. It must never cause a panic.
- **Limit everything a peer can make grow:** sizes, counts, and work per message.
- **The server decides.** A client only asks.

## Tests

- **Don't make the game's code more complex for tests.** No parameters that only tests need. Tests choose the time with `save/clock.rs`, for example.
- **Tests must not depend on how fast they run,** on the date, or on the time zone.
- **Reproduce a bug with a failing test** before fixing it, where that's practical.
- **Check that a new test can fail:** break the code on purpose and see that it notices.
- **Don't test what can't go wrong,** such as whether the client and server lay out a message the same way. They're built from the same code.

## Speed

- **Measure before and after,** with `crates/world/benches` or the `measure*` examples in `crates/multiplayer`. Make sure that nothing else is keeping the computer busy.
- **If two versions are about equally fast, take the simpler one.**

## Libraries and shared code

- **Use a good library instead of writing our own,** if it makes the code simpler. We use `thiserror` for errors, `rayon` for spreading work over threads, `jiff` for time, `uuid` for ids and `enumset` for sets of enum values.
- **There's no crate for general utilities.** Shared code goes in the crate it belongs to by topic. If it fits nowhere, it gets a small crate named after what it does, once a second crate needs it.

## Compatibility

- **Worlds may stop opening until 1.0,** so don't write code to convert old ones. Refuse them with a clear message.
- **The client and server are always the same version.** Don't add code for mixing them.

## Pull requests

- **Before committing,** run the format, Clippy and test commands in [AGENTS.md](AGENTS.md#development).
- **Every pull request is reviewed by the maintainer, then squashed and merged.** Its title becomes the commit message, so it says what changes, in plain words.
- **Ideas for later become GitHub issues,** not `TODO` comments.
