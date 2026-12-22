#!/usr/bin/env bash
# Use the same development app as the card and JPEG probes. Only the transport differs.
set -euo pipefail
if [[ ${1:-} != --locked ]]; then exec tizenforge lock -- "$0" --locked "$@"; fi
shift
cd "$(dirname "$0")"
if (( $# == 0 )); then set -- gles femto slint-gl slint-tbm direct direct slint-tbm slint-gl femto gles; fi
for backend in "$@"; do
    case "$backend" in gles|femto|slint-gl|slint-tbm|direct) ;; *) exit 2 ;; esac
    test -s "target/layers/$backend.so"
done
out=$(mktemp -d "$PWD/target/run.XXXXXXXX")
echo "$out"
socket=$(mktemp -d /tmp/layers-ssh.XXXXXXXX)/control
remote() { ssh -S "$socket" -o ControlMaster=auto -o ControlPersist=15 -o ConnectTimeout=5 -o BatchMode=yes -o ServerAliveInterval=5 -o ServerAliveCountMax=3 "root@${TV_HOST:?}" "$@"; }
pkg=org.example.checks
p=/opt/usr/apps/$pkg/res/app/libchecks.so
a=/opt/usr/home/owner/apps_rw/$pkg
log=$a/data/$pkg.log
saved=$a/layers-original
stop="app_launcher -t $pkg >/dev/null 2>&1 || :; sleep 1"
original=$(remote "set -e; test ! -e $saved; for f in $a/cards-*/libchecks.so; do test ! -e \$f; done; sha256sum $p")
echo "$original" | tee "$out/original.sha256"
remote "$stop; set -e; mkdir $saved; cp -p $p $saved/libchecks.so"
restore(){
    trap '' HUP TERM INT
    for wait in 1 2 3; do
        if [[ $(remote "$stop; if test -f $saved/libchecks.so; then mv -f $saved/libchecks.so $p; fi; sha256sum $p") == "$original" ]]; then
            remote "rmdir $saved"
            echo "Restored $original"
            ssh -S "$socket" -O exit "root@$TV_HOST" 2>/dev/null || true
            rmdir "$(dirname "$socket")" || true
            return
        fi
        sleep "$wait"
    done
    echo "Check $p and $saved immediately" >&2
    exit 1
}
trap restore EXIT
trap 'exit 143' HUP TERM INT
[[ $(remote "sha256sum $saved/libchecks.so"|cut -d' ' -f1) == "${original%% *}" ]]
freq=/sys/devices/system/cpu/cpu0/cpufreq/stats/time_in_state
i=0
for backend in "$@"; do
    i=$((i+1))
    path="$out/$i-$backend"
    so="target/layers/$backend.so"
    echo "$i $backend"
    remote "$stop; cat >$p" <"$so"
    [[ $(remote "sha256sum $p"|cut -d' ' -f1) == "$(sha256sum "$so"|cut -d' ' -f1)" ]]
    remote "app_launcher -s $pkg; sleep 1
        for i in \$(seq 1 12); do
            grep -q 'layers first_us=' $log && break
            sleep 1
        done
        cat $freq
        XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -topvwins" >"$path.windows"
    grep -q 'successfully launched pid' "$path.windows"
    # A capture disturbs the timing, so do not use the numbers of a preview run.
    if [[ ${PREVIEW:-0} == 1 ]]; then
        shot=layers-$i.png
        remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -dump_screen -p /tmp/ -n $shot >/dev/null 2>&1
            for i in \$(seq 20); do [ -s /tmp/$shot ] && break; sleep 0.25; done; sleep 0.5; cat /tmp/$shot; rm -f /tmp/$shot" >"$path.png" || :
    fi
    remote "for i in \$(seq 1 45); do grep -q 'app: exit code' $log && break; grep -q 'ERROR app:' $log && break; sleep 1; done; cat $freq; cat $log" >"$path.log"
    grep 'layers ' "$path.log" || tail -8 "$path.log"
    grep -q 'layers phase=scroll' "$path.log" && grep -q 'app: exit code 0' "$path.log" || { tail -10 "$path.log"; exit 1; }
    pid=$(sed -n 's/.*pid=\([0-9]*\).*layers phase=scroll.*/\1/p' "$path.log")
    grep -q "successfully launched pid = $pid " "$path.windows"
    awk -v pid="$pid" '$4 == pid && $5 == 1920 && $6 == 1080 && $10 == "O" {found=1} END {exit !found}' "$path.windows" || {
        echo "No focused 1080p window for $pid" >&2; exit 1;
    }
done
