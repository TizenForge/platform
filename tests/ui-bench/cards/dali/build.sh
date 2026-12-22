#!/usr/bin/env bash
set -euo pipefail
mode=${1:?core or toolkit}
out=$(realpath "$2")
cd "$(dirname "$0")"
: "${DALI_SRC:?directory containing dali-core, dali-adaptor and dali-toolkit}"
TV_USR=${TV_USR:?set TV_USR to the usr folder of a copy of the TV system files, for example ~/.cache/tizenforge/system/<TV ID>/usr}
libs=(-ldali2-adaptor -ldali2-core)
if [[ ${CADENCE:-0} == 1 ]]; then libs+=(-DCADENCE); fi
case $mode in
    toolkit) libs+=(-DTOOLKIT -ldali2-toolkit);;
    core) libs+=(-I/usr/include/cairo -l:libcairo.so.2);;
    *) exit 2;;
esac
"${CXX:-armv7l-unknown-linux-gnueabi-g++}" -std=c++17 -Os -fPIC -shared -s \
    -I"$DALI_SRC/dali-core" -I"$DALI_SRC/dali-adaptor" -I"$DALI_SRC/dali-toolkit" \
    -Wl,-z,defs -Wl,--allow-shlib-undefined -nostdlib -L"$TV_USR/lib" cards.cpp \
    "${libs[@]}" -l:libstdc++.so.6 -lgcc -lgcc_s -lc -o "$out"
