#!/usr/bin/env bash
set -eu
cd "$(dirname "$0")"
sdk=${DOTNET_ROOT:-$HOME/.dotnet}
fw=${TV_USR:?set TV_USR to the usr folder of a copy of the TV system files, for example ~/.cache/tizenforge/system/<TV ID>/usr}/share/dotnet.tizen/framework
flags=()
if [[ ${CADENCE:-0} == 1 ]]; then flags+=(-define:CADENCE); fi
"$sdk/dotnet" "$sdk/sdk/8.0.401/Roslyn/bincore/csc.dll" "${flags[@]}" -nologo -nostdlib -optimize+ -target:exe -out:"${1:-/tmp/Checks.dll}" \
 -r:"$sdk/packs/NETStandard.Library.Ref/2.1.0/ref/netstandard2.1/netstandard.dll" \
 -r:"$fw"/Tizen.{NUI,Applications.Common,Applications.ComponentBased,Applications.ThemeManager,System.Information,System.SystemSettings,Log,Tracer}.dll Cards.cs
