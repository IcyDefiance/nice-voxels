# AGENTS.md

Nice Voxels is a voxel-based automation game written in Rust with Bevy.

## Read the knowledge folder first

[`knowledge/`](knowledge/index.md) holds the project's design intent, decisions and technical notes. Start at [`knowledge/index.md`](knowledge/index.md), and read the pages relevant to your task before changing the game's direction, its platforms or its tooling.

When you make a decision, or learn something a future contributor would need, record it there:

- The folder is an [Open Knowledge Format](https://github.com/open-knowledge-format/open-knowledge-format) 0.3 bundle. Each page is a Markdown file with YAML frontmatter, and the frontmatter needs at least a non-empty `type`.
- Set `generated: { by: <tool>/<model>, at: "<RFC 3339 UTC time>" }` on pages you write. Never add a `verified` entry for a human; only that person can.
- Link pages with bundle-relative paths such as `/decisions/native-only.md`. Point to files outside the bundle with full GitHub URLs, never `../`.
- `index.md` and `log.md` are reserved names. When you add a page, list it in the root `index.md` and its folder's `index.md`. Add a dated entry (`## YYYY-MM-DD`, newest first) to `log.md`.
- Mark speculative design as `status: draft`. Don't write game design the maintainer hasn't decided; list it as an open question instead.

## Development

- Work inside the Nix dev shell: direnv loads it automatically, or run `nix develop`. It provides the pinned Rust toolchain, Bevy's runtime libraries and `gh`.
- The Rust version is set only in `rust-toolchain.toml`. Don't change it on its own; see [`knowledge/decisions/pinned-toolchain.md`](knowledge/decisions/pinned-toolchain.md).
- The game is native desktop only. Don't add wasm or web support; see [`knowledge/decisions/native-only.md`](knowledge/decisions/native-only.md).
- Before committing, run:

  ```sh
  cargo fmt --all
  cargo clippy --locked --workspace --all-targets --all-features
  cargo test --locked --workspace
  ```

- Put each type's `impl` blocks directly after the type. Types that only support another one come before it.
- Doc comments say what an item does, not where it's used, as that's hard to keep up to date.
- Run the game with `bevy run` or `cargo run`.
