//! Builds the base game's wasm modules, so that the crate can include them.
//!
//! A second Cargo does it, as the first one can only build for one kind of computer at a time. (It has
//! a way to, "artifact dependencies", but that needs an unstable setting on every computer.) It uses
//! the same workspace, so the module gets the versions in `Cargo.lock`.
//!
//! Three things differ from the game's own build:
//!
//! - The target folder is another one, as the first Cargo keeps its own locked.
//! - It's always optimised, as terrain would take far too long otherwise.
//! - The first Cargo's flags and wrappers don't apply, such as Clippy, or warnings being errors in CI.

use std::{env, path::PathBuf, process::Command};

const TARGET: &str = "wasm32-unknown-unknown";
/// Everything the modules are made of, from the root of the workspace.
const SOURCES: [&str; 5] = [
    "Cargo.lock",
    "Cargo.toml",
    "crates/wasm-guest",
    "crates/world",
    "mods/hills",
];

fn main() {
    let root = PathBuf::from(variable("CARGO_MANIFEST_DIR")).join("../..");
    for source in SOURCES {
        println!("cargo::rerun-if-changed=../../{source}");
    }

    let target_folder = PathBuf::from(variable("OUT_DIR")).join("wasm");
    let status = Command::new(variable("CARGO"))
        .current_dir(&root)
        .args(["build", "--locked", "--release", "--target", TARGET])
        .args(["--package", "nice-voxels-hills", "--target-dir"])
        .arg(&target_folder)
        // Or both would wait for each other, if someone set this to a folder for everything.
        .env("CARGO_BUILD_BUILD_DIR", &target_folder)
        .env("CARGO_ENCODED_RUSTFLAGS", "-Ctarget-feature=+simd128")
        .env_remove("RUSTC_WORKSPACE_WRAPPER")
        .status()
        .expect("Cargo is running already, so it can be started");
    assert!(
        status.success(),
        "The terrain couldn't be built as a wasm module; the reason is above. If the target \
         {TARGET} is missing, install it with `rustup target add {TARGET}`."
    );

    let module = target_folder
        .join(TARGET)
        .join("release/nice_voxels_hills.wasm");
    println!("cargo::rustc-env=HILLS_MODULE={}", module.display());
}

fn variable(name: &str) -> String {
    env::var(name).unwrap_or_else(|_| panic!("Cargo sets {name} for build scripts"))
}
