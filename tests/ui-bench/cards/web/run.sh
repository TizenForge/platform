#!/usr/bin/env bash
set -euo pipefail
if [[ ${1:-} != --locked ]]; then exec tizenforge lock -- bash "$0" --locked "$@"; fi
shift
here=$(realpath "$(dirname "$0")/..")
mode=${1:?expected js, wasm, gl-js or gl-wasm}
[[ $mode =~ ^(gl-)?(js|wasm)$ ]]
out=$(mktemp -d "/tmp/cards-$mode.XXXXXXXX")
echo "$out"
bash "$here/web/build.sh" "$out"
cd "$out"
remote() { tizenforge exec --root "$1" </dev/null; }
. "$here/keys.sh"
pkg=TfCardTest
log=/opt/usr/home/owner/apps_rw/$pkg/data/cards.json
remote "test ! -d /opt/usr/apps/$pkg && echo absent" | grep -qx absent
tizenforge install "$mode.wgt"
trap 'tizenforge uninstall "$pkg"' EXIT
launch="app_launcher -s $pkg.Cards"
stop="app_launcher -t $pkg.Cards >/dev/null 2>&1; sleep 1"
for state in cold1 warm1 cold2 warm2; do
    remote "$launch >/dev/null; sleep 5; cat $log; $stop" > "$state.log"
    grep -F "\"mode\":\"$mode\"" "$state.log"
done
remote "$launch; sleep 5" > launch.log
pid=$(sed -n 's/.*successfully launched pid = \([0-9]*\).*/\1/p' launch.log)
remote "tr '\\000' ' ' </proc/$pid/cmdline" | grep -Fq "$pkg.Cards"
measure_keys
preview
python3 "$here/summary.py" "$out"
