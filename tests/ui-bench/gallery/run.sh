#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")/.."
if (( $# == 0 )); then set -- efl dali slint slint dali elementary efl elementary slint elementary efl dali; fi
out=$(mktemp -d /tmp/ui-gallery.XXXXXXXX)
echo "$out"
n=0
for backend in "$@"; do
    example=$backend
    case "$backend" in
        efl|dali) feature=gallery-$backend ;;
        elementary) feature=gallery-elementary; example=efl ;;
        slint) feature=slint ;;
        *) exit 2 ;;
    esac
    if [[ ! -f $out/$backend.so ]]; then
        cargo build --locked --release --example "gallery_$example" --features "$feature"
        cp "target/armv5te-unknown-linux-gnueabi/release/examples/libgallery_$example.so" "$out/$backend.so"
    fi
    n=$((n+1))
    echo "$n $backend"
    cards/run.sh gallery "$out/$backend.so" | tee "$out/$n-$backend.log"
done
python3 gallery/summary.py "$out"
