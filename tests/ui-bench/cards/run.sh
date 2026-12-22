#!/usr/bin/env bash
# Take the lock before changing the installed development app.
if [[ ${1:-} != --locked ]]; then exec tizenforge lock -- "$0" --locked "$@"; fi
shift
summary=$(realpath "$(dirname "$0")/summary.py")
set -euo pipefail
backend=${1:?expected backend}
binary=$(realpath "${2:?expected app library}")
case "$backend" in
    slint|gles) pkg=org.example.gles; so=libgles_cards.so ;;
    nui) pkg=org.example.checks; so=Checks.dll ;;
    media|decode|gallery|efl|dali|dali-abi|dali-scene|efl-scene) pkg=org.example.checks; so=libchecks.so ;;
    *) exit 2 ;;
esac
if [[ -n ${CARD_THEME:-} ]]; then
    CARD_THEME=$(realpath "$CARD_THEME")
    [[ ( $backend == efl || $backend == efl-scene ) && -f $CARD_THEME ]]
fi
out=$(mktemp -d /tmp/cards-$backend.XXXXXXXX)
echo "$out"
cd "$out"
p=/opt/usr/apps/$pkg/res/app/$so
if [[ $backend == nui ]]; then p=/opt/usr/apps/$pkg/bin/TizenForge.Loader.dll; fi
a=/opt/usr/home/owner/apps_rw/$pkg
cache=$a/cache/gl-programs
backup=$a/${out##*/}
log=$a/data/$backend.log
if [[ $backend == efl ]]; then log=$a/data/$pkg.log; fi
remote() { tizenforge exec --root "$1" </dev/null; }
stop="app_launcher -t $pkg >/dev/null 2>&1; sleep 1"
# A killed runner can leave a test library installed. Preserve its backup
# and refuse to take a new baseline until the previous run is recovered.
pending=$(remote "for file in $a/cards-*/$so; do if test -f \$file; then echo \$file; fi; done")
if [[ -n $pending ]]; then
    echo "Unrestored benchmark backup at $pending" >&2
    exit 1
fi
original=$(remote "sha256sum $p")
printf '%s\n' "$original" >original.sha256
remote "$stop; mkdir $backup && cp -p $p $backup/$so"
[[ $(remote "sha256sum $backup/$so" | cut -d' ' -f1) == "${original%% *}" ]]
theme=
probe_log=
media_dir=
trace=
cache_saved=0
restore(){
    trap "" HUP INT TERM
    # The connection can reset after the move but before its reply.
    # Retry only the idempotent binary restore while still holding the lock.
    local attempt restored=''
    for attempt in 1 2 3 4 5; do
        if restored=$(remote "$stop; if test -f $backup/$so; then mv -f $backup/$so $p; fi; sha256sum $p") &&
            [[ $restored == "$original" ]]; then
            break
        fi
        if [[ $attempt == 5 ]]; then
            echo "Could not verify $p after restoration from $backup/$so" >&2
            exit 1
        fi
        sleep "$attempt"
    done
    if [[ $cache_saved == 1 ]]; then
        remote "set -e; if test -d $cache; then mv $cache $backup/used; fi; if test -d $backup/cache; then mv $backup/cache $cache; fi"
    fi
    if [[ -n $trace ]]; then remote "echo 0 >$trace/events/enable; rmdir $trace"; fi
    if [[ -n $media_dir ]]; then remote "rm -rf $media_dir"; fi
    if [[ -n $probe_log ]]; then remote "rm -f $probe_log"; fi
    if [[ -n ${theme:-} ]]; then remote "rm -f $theme/card.edj; rmdir $theme"; fi
    echo "Restored $original"
    remote "rm -rf $backup/used $backup/first; rmdir $backup"
}
trap restore EXIT
trap "exit 143" TERM HUP INT
if [[ -n ${CARD_THEME:-} ]]; then
    [[ $backend == efl || $backend == efl-scene ]]
    remote "mkdir $a/data/bench-theme && echo created" | grep -qx created
    theme=$a/data/bench-theme
    cp "$CARD_THEME" card.edj
    tizenforge push --root card.edj "$theme"
fi
if [[ $backend == media || $backend == decode ]]; then
    remote "mkdir $a/data/media && echo created" | grep -qx created
    media_dir=$a/data/media
    cp "${MEDIA_TAR:?}" media.tar
    tizenforge push --root media.tar "$media_dir"
    remote "cd $media_dir && tar xf media.tar && ls *.jpg | wc -l" | grep -qx 240
fi
cp "$binary" "$so"
push=$so
if [[ $backend == nui ]]; then push=TizenForge.Loader.dll; cp "$so" "$push"; fi
tizenforge push --root "$push" "${p%/*}"
[[ $(remote "sha256sum $p"|cut -d' ' -f1) == "$(sha256sum "$so"|cut -d' ' -f1)" ]]
launch="app_launcher -s $pkg >/dev/null"
if [[ $backend == *-scene || $backend == media || $backend == gallery || $backend == decode ]]; then
    remote "test ! -e $log && echo clean" | grep -qx clean
    probe_log=$log
    . "$(dirname "$summary")/keys.sh"
    first=${keys%%'; sleep 0.6;'*}
    if remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -topvwins" |
        awk '$10=="O" && /ScreenSaverContent[.]dll/{found=1} END{exit !found}'; then
        remote "$first; sleep 2"
    fi
    if [[ $backend == media ]]; then
        instance=/sys/kernel/debug/tracing/instances/${out##*/}
        remote "mkdir $instance && echo created" | grep -qx created
        trace=$instance
        remote "cd $trace && echo mono >trace_clock && echo 4096 >buffer_size_kb && echo 1 >events/drm/drm_vblank_event_delivered/enable && echo 1 >events/drm/drm_vblank_event_queued/enable && echo launch >trace_marker && echo ready" | grep -qx ready
    fi
    remote "$launch; sleep 2; grep -l '$p' /proc/[0-9]*/maps 2>/dev/null || :" > maps
    pid=$(sed -n 's|/proc/\([0-9]*\)/maps|\1|p' maps)
    [[ $pid =~ ^[0-9]+$ ]]
    remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -topvwins" > windows.log
    # The idle screensaver can start between the check above and the launch.
    if awk '$10=="O" && /ScreenSaverContent[.]dll/{found=1} END{exit !found}' windows.log; then
        remote "$first; sleep 2"
        remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -topvwins" > windows.log
    fi
    awk -v pid="$pid" '$4 == pid && $5 == 1920 && $6 == 1080 && $10 == "O" {found=1} END {exit !found}' windows.log
    if [[ $backend == media ]]; then
        if [[ ${PREVIEW:-0} == 1 ]]; then preview; exit; fi
        remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -hwc_wins" >hwc.log
        # One cpufreq policy covers all four cores. The S90C has no thermal zone in /sys/class/thermal.
        thermal=/sys/devices/platform/soc/f60000.thermal
        cpufreq=/sys/devices/system/cpu/cpu0/cpufreq
        remote "for i in \$(seq 1 360); do
            if test -s $log; then cat $log; break; fi
            test -d /proc/$pid || break
            awk '\$2==$pid {s+=\$3;n++} END {if(n)print \"gpu_kib=\" s}' /sys/kernel/debug/mali0/gpu_memory >$trace/trace_marker
            echo \"sys temp=\$(cat $thermal/temperature) tmu=\$(cat $thermal/tmu_state) max_khz=\$(cat $cpufreq/scaling_max_freq) cur_khz=\$(cat $cpufreq/scaling_cur_freq) tis=\$(awk '{printf \"%s:%s,\", \$1, \$2}' $cpufreq/stats/time_in_state)\" >$trace/trace_marker
            sleep 1
        done" | tee media.log
        remote "echo 0 >$trace/tracing_on; cat $trace/trace >$media_dir/display.trace"
        tizenforge pull --root "$media_dir/display.trace" "$out/display.trace"
        grep -q '^phase=5 ' media.log
        exit
    fi
    if [[ $backend == decode ]]; then
        remote "for i in \$(seq 1 600); do
            if grep -qx done $log 2>/dev/null; then cat $log; break; fi
            test -d /proc/$pid || break
            sleep 1
        done" | tee decode.log
        grep -qx done decode.log
        exit
    fi
    if [[ $backend == gallery ]]; then
        remote "for i in \$(seq 1 20); do if test -s $log; then cat $log; exit; fi; sleep 1; done" | tee gallery.log
        grep -q '^steps=240 ' gallery.log
        exit
    fi
    remote "set -e; $first; sleep 3; cat $log" | tee scene.log
    grep -qx 'key=Right' scene.log
    grep -qx ok scene.log
    exit
fi
if [[ $backend == dali-abi ]]; then
    remote "test ! -e $log && echo clean" | grep -qx clean
    probe_log=$log
    remote "$launch; sleep 6; cat $log" | tee probe.log
    grep -qx 'result=0' probe.log
    exit
fi
if [[ $backend == slint ]]; then
    remote "if test -d $cache; then mv $cache $backup/cache; fi"
    cache_saved=1
fi
if [[ ${STARTS:-1} == 1 ]]; then
    for i in 1 2; do
        for state in cold warm; do
            if [[ $backend == slint && $state == cold && $i == 2 ]]; then remote "mv $cache $backup/first"; fi
            remote "$launch; sleep 5; $stop; tail -100 $log" > "$state$i.log"
            grep -E 'first frame|first_ms|rendered id=0' "$state$i.log" | tail -1
        done
    done
fi
. "$(dirname "$summary")/keys.sh"
remote "$launch; sleep 5; tail -10 $log"
remote "grep -l '$p' /proc/[0-9]*/maps 2>/dev/null || :" > maps
pid=$(sed -n 's|/proc/\([0-9]*\)/maps|\1|p' maps)
measure_keys
preview
python3 "$summary" "$out"
