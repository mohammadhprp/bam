#!/bin/sh
# Build the public artifact without leaking the build machine's absolute paths.
set -eu
cd "$(dirname "$0")/.."
# Unit separator preserves spaces in project and home paths.
export CARGO_ENCODED_RUSTFLAGS="$(printf '%s\037%s\037%s\037%s' --remap-path-prefix "$(pwd -P)=/src/bam" --remap-path-prefix "$HOME=/build/home")"
cargo build --locked --release
sh scripts/bundle.sh
sh scripts/package.sh
