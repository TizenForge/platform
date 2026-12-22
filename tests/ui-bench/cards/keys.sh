# Shared by the native and widget runners.
# The S90C remote emits Linux KEY_RIGHT and KEY_LEFT. Send the original 100 ms presses.
remote "grep -B4 'Handlers=.*event1 ' /proc/bus/input/devices" | grep -q 'wt61p807 rc device'
keys=$(python3 - <<'PY'
import struct
def key(code):
    for value in (1, 0):
        data = struct.pack("<IIHHi", 0, 0, 1, code, value) + bytes(16)
        yield "printf '" + "".join("\\%03o" % b for b in data) + "' > /dev/input/event1"
        if value:
            yield "sleep 0.1"
print("; sleep 0.6; ".join("; ".join(key(code)) for code in (106, 106, 106, 105, 105, 105)))
PY
)
measure_keys() {
    [[ $pid =~ ^[0-9]+$ ]]
    remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -topvwins" > windows.log
    awk -v pid="$pid" '$4 == pid && $5 == 1920 && $6 == 1080 && $10 == "O" {found=1} END {exit !found}' windows.log
    remote "set -e; $keys; sleep ${GROUP_PAUSE:-0}; $keys; sleep 1; grep -E 'VmRSS|VmHWM' /proc/$pid/status; sleep 3; cat $log" > keys.log
}

# Capture after sampling so the dump cannot affect memory or key timing.
preview() {
    [[ ${PREVIEW:-0} == 1 ]] || return 0
    local name=${out##*/}.png
    sleep "${PREVIEW_DELAY:-0}"
    remote "XDG_RUNTIME_DIR=/run WAYLAND_DISPLAY=wayland-0 enlightenment_info -dump_screen -p /tmp/ -n $name; sleep 2"
    tizenforge pull --root "/tmp/$name" "$out/shot.png"
    remote "rm -f /tmp/$name"
}
