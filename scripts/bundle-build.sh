#!/usr/bin/env bash
# Keep packaging flags separate from development.
set -euo pipefail
cd "$(dirname "$0")/.."
test -f team-web/index.html && test -f site/index.html || { echo 'Missing console or website assets.' >&2; exit 1; }
export CARGO_TARGET_DIR="$PWD/target/bundle"
export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-3}"
export CARGO_PROFILE_RELEASE_OPT_LEVEL=s
export CARGO_PROFILE_RELEASE_LTO=thin
export CFLAGS="${CFLAGS:-} -Os"
export CARGO_ENCODED_RUSTFLAGS="--remap-path-prefix=$PWD=/src/lyot"$'\x1f'"--remap-path-prefix=$HOME=/build"
cargo build --locked --release --bins
"$CARGO_TARGET_DIR/release/lyot" doctor
"$CARGO_TARGET_DIR/release/lyot-server" doctor
