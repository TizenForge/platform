#!/usr/bin/env bash
set -euo pipefail
MEDIA_TAR=$(realpath "${1:?fixture archive}")
# Only allow the flat archive written by assets.sh before extracting on the TV.
python3 - "$MEDIA_TAR" <<'PYTHON'
import sys
import tarfile

expected = {f"./{kind}{i}.jpg" for kind in "pb" for i in range(120)}
optional = {f"./{kind}{i}.png" for kind in "arli" for i in range(10)}
with tarfile.open(sys.argv[1], "r:") as archive:
    for member in archive:
        if member.isfile() and member.name in optional:
            optional.remove(member.name)
            continue
        if not member.isfile() or member.name not in expected:
            sys.exit(f"Unexpected fixture {member.name}")
        expected.remove(member.name)
if expected:
    sys.exit("Incomplete media fixture set")
PYTHON
export MEDIA_TAR
build=$(realpath "${2:?build directory}")
shift 2
cd "$(dirname "$0")/.."
if (( $# == 0 )); then set -- efl elementary dali slint gles; fi
out=$(mktemp -d /tmp/ui-media.XXXXXXXX)
echo "$out"
for backend in "$@"; do
    echo "$backend"
    cards/run.sh media "$build/$backend.so" | tee "$out/$backend.log"
    ln -s "$(head -1 "$out/$backend.log")" "$out/$backend"
done
