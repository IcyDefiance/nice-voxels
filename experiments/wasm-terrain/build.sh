#!/bin/sh
# Builds the wasm modules into `target/modules`. Run it inside `nix develop`, before the host.
set -e
cd "$(dirname "$0")"
mkdir -p target/modules

build() { # package, name of the result, extra compiler flags
    RUSTFLAGS="$3" cargo build --release --package "$1" --target wasm32-unknown-unknown \
        --target-dir "target/$2"
    cp "target/$2/wasm32-unknown-unknown/release/$(echo "$1" | tr - _).wasm" "target/modules/$2.wasm"
}

build hills-guest plain ""
build hills-guest simd "-C target-feature=+simd128"
build hills-guest-component component ""
ls -l target/modules
