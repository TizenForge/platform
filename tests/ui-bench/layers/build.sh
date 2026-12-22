#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
export CARGO_PROFILE_RELEASE_LTO=fat CARGO_PROFILE_RELEASE_CODEGEN_UNITS=1 CARGO_PROFILE_RELEASE_INCREMENTAL=false
if (( $# == 0 )); then set -- gles femto slint-gl slint-tbm direct; fi
mkdir -p target/layers
for backend in "$@"; do
    cargo build --locked --release --features "$backend"
    cp target/armv5te-unknown-linux-gnueabi/release/libhome_layers.so "target/layers/$backend.so"
done
