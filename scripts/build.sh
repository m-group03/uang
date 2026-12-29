#!/usr/bin/env bash
# Bangun rilis dengan versi dependensi terkunci.
set -euo pipefail
cd "$(dirname "$0")/.."
# Hapus path lokal dari biner agar hasil tidak bergantung pada letak folder.
export RUSTFLAGS="${RUSTFLAGS:-} --remap-path-prefix=$PWD=/uang --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=/cargo"
export SOURCE_DATE_EPOCH=0
cargo build --release --locked
sha256sum target/release/uang-miner target/release/uang-node target/release/uang-explorer target/release/uang-wallet target/release/uang-app
