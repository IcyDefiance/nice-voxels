//! Copies the game's terrain source, so that `src/lib.rs` can include it.

use std::path::PathBuf;
use std::{env, fs};

const SOURCE: &str = "../../../crates/base/src/terrain.rs";

fn main() {
    println!("cargo::rerun-if-changed={SOURCE}");

    let source = fs::read_to_string(SOURCE).expect("the game's terrain should be there");
    // Included files can't have docs for the module they end up in. The tests need the game's crate.
    let lines = source
        .lines()
        .filter(|line| !line.starts_with("//!"))
        .take_while(|&line| line != "#[cfg(test)]");
    let source = lines.collect::<Vec<_>>().join("\n");

    let folder = PathBuf::from(env::var("OUT_DIR").expect("Cargo sets it"));
    fs::write(folder.join("terrain.rs"), source).expect("Cargo's folder should be writable");
}
