#!/usr/bin/env bash
set -euo pipefail
cd "$(dirname "$0")"
if (( $# == 0 )); then set -- efl slint gles gles slint efl; fi
out=$(mktemp -d /tmp/ui-bench.XXXXXXXX)
echo "Results in $out"
for backend in "$@"; do
    case "$backend" in efl|gles|slint) ;; *) echo "Unknown backend $backend" >&2; exit 1 ;; esac
    if [[ -f "$out/$backend.so" ]]; then continue; fi
    cargo build --locked --release --features "$backend"
    cp target/armv5te-unknown-linux-gnueabi/release/libui_bench.so "$out/$backend.so"
done
summary=$PWD/summary.py
cd "$out"
tizenforge lock -- bash -eu -c '
p=/opt/usr/apps/org.example.checks/res/app/libchecks.so
b=$p.${PWD##*/}
original=$(tizenforge exec --root "sha256sum $p")
tizenforge exec --root "cp -p $p $b"
restore() {
    tizenforge exec --root "mv -f $b $p"
    if [[ "$original" != "$(tizenforge exec --root "sha256sum $p")" ]]; then exit 1; fi
    echo "Restored $original"
}
trap restore EXIT
i=0
for backend in "$@"; do
    i=$((i+1))
    cp "$backend.so" libchecks.so
    tizenforge push --root libchecks.so "${p%/*}"
    tizenforge run --root --installed org.example.checks --seconds 10 --out "$PWD/$i-$backend" > "$i-$backend.json"
    grep "bench frames=" "$i-$backend/org.example.checks.log"
done
' bash "$@"
python3 "$summary" "$out"
