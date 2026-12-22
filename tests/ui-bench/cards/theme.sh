#!/usr/bin/env bash
# Compile with the same version of Edje that loads the theme.
set -euo pipefail
if [[ ${1:-} != --locked ]]; then exec tizenforge lock -- bash "$0" --locked "$@"; fi
out=$(realpath "${2:?expected output .edj path}")
cd "$(dirname "$0")"
dir=$(tizenforge exec 'mktemp -d /tmp/cardtheme.XXXXXXXX')
[[ $dir =~ ^/tmp/cardtheme\.[a-zA-Z0-9]+$ ]]
trap 'tizenforge exec "rm -f $dir/card.edc $dir/card.edj; rmdir $dir"' EXIT
tizenforge push card.edc "$dir"
tizenforge exec "cd $dir && edje_cc card.edc card.edj && ls -l card.edj"
tizenforge pull "$dir/card.edj" "$out"
