#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
out=${1:?output directory}
mkdir -p "$out"
for backend in efl elementary dali slint gles; do
    example=$backend
    feature=media-$backend
    if [[ $backend == elementary ]]; then example=efl; feature=media-efl,gallery-elementary; fi
    cargo build --locked --release --example "media_$example" --features "$feature"
    cp "target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_$example.so" "$out/$backend.so"
done
# Controlled variants. Each build selects one variant feature.
for backend in gles-static gles-predecoded gles-resident gles-resident-trim slint-static slint-predecoded slint-split slint-rows slint-resident; do
    toolkit=${backend%%-*}
    feature=media-$toolkit
    if [[ $toolkit == slint ]]; then feature=media-slint-variant; fi
    variant=variant-${backend#*-}
    cargo build --locked --release --example "media_${toolkit}_variant" --features "$feature,${variant/-trim/,variant-trim}"
    cp "target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_${toolkit}_variant.so" "$out/$backend.so"
done
# DALi and Evas variants that count late art. The static builds keep the art of step 0.
for backend in dali-ready dali-static efl-preload efl-static; do
    toolkit=${backend%%-*}
    example=media_dali_ready
    if [[ $toolkit == efl ]]; then example=media_efl_preload; fi
    features=media-$toolkit
    if [[ $backend == *-static ]]; then features+=,variant-static; fi
    cargo build --locked --release --example "$example" --features "$features"
    cp "target/armv5te-unknown-linux-gnueabi/release/examples/lib$example.so" "$out/$backend.so"
done
# Asynchronous Slint variants: CPU images or GL textures, with or without a prefetch.
for backend in slint-async slint-async-demand slint-async-gl slint-async-gl-demand slint-async-gl-turbo; do
    features=media-slint-variant,variant-${backend#slint-}
    features=${features/-demand/,variant-demand}
    features=${features/-turbo/,variant-turbo}
    cargo build --locked --release --example media_slint_async --features "$features"
    cp target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_slint_async.so "$out/$backend.so"
done
# The asynchronous Slint variant on tizenforge-image, with uploads on the UI thread or on an upload thread.
for backend in slint-image slint-image-upload slint-image-sdp slint-image-sdp-wide; do
    features=media-slint-image
    if [[ $backend == *-upload ]]; then features+=,variant-upload; fi
    if [[ $backend == *-sdp ]]; then features+=,variant-sdp; fi
    if [[ $backend == *-wide ]]; then features+=,variant-wide; fi
    cargo build --locked --release --example media_slint_image --features "$features"
    cp target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_slint_image.so "$out/$backend.so"
done
# RGBA is the default, so it has no variant feature.
for mode in rgba nv12 mixed; do
    features=media-gles-image
    if [[ $mode != rgba ]]; then features+=,variant-$mode; fi
    cargo build --locked --release --example media_gles_image --features "$features"
    cp target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_gles_image.so "$out/gles-sdp-$mode.so"
done
for limit in 16 12; do
    DIRECT_POSTERS=$limit cargo build --locked --release --example media_gles_image --features media-gles-image,variant-posters
    cp target/armv5te-unknown-linux-gnueabi/release/examples/libmedia_gles_image.so "$out/gles-sdp-posters$limit.so"
done
